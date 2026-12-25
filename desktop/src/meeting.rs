//! The meeting recorder (`docs/meetings.md`). One click in the top bar records the microphone and
//! the computer's sound as two tracks on this computer, one click ends it; the speech is transcribed
//! in pieces through the daemon (which has the OpenAI key) while the meeting goes on, and at the end
//! the daemon opens a chat about it, with a report. Nothing records without the click, and nothing
//! leaves this computer before the user agreed: to every meeting ([`consent`]), or to this one when
//! it is asked at its end.
//!
//! When the user is in a call and nothing records, a popup asks whether to ([`ask`]).
//!
//! Everything that matters is in the meeting's folder ([`store`]), so FEMME may end at any moment:
//! at the next start a stopped meeting goes on being transcribed, and one that was cut off asks
//! whether to go on recording or to finish.

mod ask;
mod consent;
mod cut;
mod names;
mod rec;
mod store;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyWindowHandle, App, AppContext as _, Context, Entity, EventEmitter, FutureExt as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Task, Window,
};
use gpui_component::tooltip::Tooltip;
use serde_json::{json, Value};

use crate::accounts::clock;
use crate::net::{notify, BoxId, Net};
use crate::theme::{self, bad, FONT_MONO, META_SIZE};
use crate::ui;
use store::Meta;

/// How often the recording is looked at for finished speech.
const LOOK: Duration = Duration::from_secs(3);
/// How often a meeting that needs the user's word looks for it.
const ASKED: Duration = Duration::from_millis(500);
/// How long one answer may take: a piece is at most half a minute of speech.
const ANSWER: Duration = Duration::from_secs(100);
/// The wait after a failure that may pass: no connection, OpenAI in trouble.
const AGAIN: Duration = Duration::from_secs(20);
/// Refusals of one piece before it is left out (and said so in the transcript).
const REFUSALS: u32 = 3;
/// A `sid` of a meeting that got no chat because nothing was said.
const NO_CHAT: &str = "none";

/// The chat of a finished meeting is there.
pub struct Opened(pub Sid);

enum Now {
    Idle,
    Recording {
        dir: PathBuf,
        meta: Meta,
        rec: rec::Recorder,
        /// Listens for names while it lives; `None` when the port is taken.
        names: Option<names::Listener>,
    },
    /// FEMME ended while this was recorded; its last sound was at `at`.
    CutOff {
        dir: PathBuf,
        meta: Meta,
        at: i64,
    },
}

/// A meeting being transcribed.
struct Job {
    id: String,
    dir: PathBuf,
    done: usize,
    total: usize,
    /// Why it stands still.
    wait: Option<String>,
    /// Its title, while it waits for the user's word on sending its sound.
    asks: Option<String>,
    _run: Task<()>,
}

/// The recorder, and the meetings being written up.
pub struct Meeting {
    net: Option<Entity<Net>>,
    now: Now,
    jobs: Vec<Job>,
    /// What went wrong with the last click, or with the recording.
    trouble: Option<String>,
    /// What the recording will miss if it goes on like this ([`notice`]).
    notice: Option<&'static str>,
    tick: Option<Task<()>>,
    /// The sound of every meeting may be sent ([`consent`]).
    always: bool,
    /// Where the add-on finds FEMME; `None` without a daemon (benchmarks, tests).
    door: Option<names::Door>,
    calls: ask::Calls,
    /// The window of the question on screen, which `calls` knows by its number.
    popup: Option<AnyWindowHandle>,
}

impl EventEmitter<Opened> for Meeting {}

/// What the daemon said to one call.
enum Answer {
    Ok(String),
    /// OpenAI's limit: again in this many seconds.
    Limit(f64),
    /// This request will never work.
    Refused(String),
    /// It may work later.
    Later(String),
}

fn read(answer: Result<Resp, String>) -> Answer {
    let (status, body) = match answer {
        Ok(Resp::BoardApi { status, body }) => (status, body),
        Ok(_) => return Answer::Later("the daemon answered something else".into()),
        Err(e) => return Answer::Later(e),
    };
    let v: Value = serde_json::from_str(&body).unwrap_or_default();
    let why = || v["error"].as_str().unwrap_or("no reason given").to_owned();
    match status {
        200 => Answer::Ok(body),
        429 => Answer::Limit(v["retry_after"].as_f64().unwrap_or(10.).clamp(1., 3600.)),
        400 | 413 => Answer::Refused(why()),
        // OpenAI's own refusal of this sound, as the daemon passes it on; a bad key is not one
        502 if [400, 413, 422]
            .iter()
            .any(|c| why().starts_with(&format!("OpenAI answered {c}"))) =>
        {
            Answer::Refused(why())
        }
        _ => Answer::Later(why()),
    }
}

/// What the user should know during the meeting, the worst first. `(mic, others, played)`: whether
/// the microphone gives no signal, how long the others have been silent and how much sound came from the
/// others, ms; `(message, speaker, blind)`: what the names add-on has said.
fn notice(
    (mic, others, played): (bool, i64, i64),
    (message, speaker, blind): (bool, bool, bool),
) -> Option<&'static str> {
    if mic {
        return Some("Your microphone is silent");
    }
    if others > 60_000 {
        return Some("No sound from the others");
    }
    match (played > 8_000, message, speaker) {
        (true, false, _) => {
            Some("No names: they need Google Meet, or (new) Teams in the browser, and the add-on")
        }
        (true, true, false) if blind => {
            Some("Teams is open but its call cannot be read: speakers will be unknown")
        }
        (true, true, false) => Some("Nobody is named yet: speakers will be unknown"),
        _ => None,
    }
}

/// What the transcriber's limit means for the user.
fn limit(secs: f64) -> String {
    if secs < 90. {
        return "OpenAI's limit for a minute".to_owned();
    }
    format!(
        "OpenAI's limit is used up, the next piece in {:.0} min",
        secs / 60.
    )
}

/// Tells the user on their desktop: during a call they look at the call, not at FEMME.
fn tell(title: &str, more: &str) {
    notify(title, more, "normal");
}

/// The same for what they should act on now: it stays until it is dismissed.
fn warn(title: &str, more: &str) {
    notify(title, more, "critical");
}

fn close(popup: Option<AnyWindowHandle>, cx: &mut App) {
    if let Some(w) = popup {
        w.update(cx, |_, window, _| window.remove_window()).ok();
    }
}

impl Meeting {
    /// Takes up what the last run left: see the module.
    pub fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        // the children die with their parent anyway; this ends them in order
        cx.on_app_quit(|t: &mut Meeting, _| {
            t.now = Now::Idle;
            async {}
        })
        .detach();
        // the popup is a window of its own: it must not outlive FEMME's
        cx.on_release(|t: &mut Meeting, cx| close(t.popup.take(), cx))
            .detach();
        let mut this = Meeting {
            net,
            now: Now::Idle,
            jobs: Vec::new(),
            trouble: None,
            notice: None,
            tick: None,
            always: consent::load(),
            door: None,
            calls: ask::Calls::load(),
            popup: None,
        };
        if this.net.is_some() {
            this.mind_calls(cx);
        }
        let mut left = store::root().map_or_else(Vec::new, |r| store::unfinished(&r));
        // the newest one without an end was cut off: the user says what becomes of it
        if let Some(i) = left.iter().rposition(|(_, m)| m.ended.is_none()) {
            let (dir, meta) = left.remove(i);
            let at = store::last_sound(&dir).unwrap_or(meta.started);
            this.now = Now::CutOff { dir, meta, at };
        }
        for (dir, mut meta) in left {
            if meta.ended.is_none() {
                meta.ended = store::last_sound(&dir).or(Some(meta.started));
                store::save(&dir, &meta).ok();
            }
            this.work(dir, meta, cx);
        }
        this
    }

    /// Hears of calls that begin and end, and asks about them ([`ask`]).
    fn mind_calls(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        // another port is for tests beside the user's own FEMME
        let port = std::env::var("FEMME_MEET_PORT").ok();
        let port = port.and_then(|p| p.parse().ok()).unwrap_or(names::PORT);
        self.door = Some(names::Door::open(port, tx));
        cx.spawn(async move |this, cx| loop {
            let Ok(any) = this.read_with(cx, |t, _| t.calls.any()) else {
                return;
            };
            // the clock matters only while a call is on: one whose tab is gone says nothing
            let said = if any {
                let all = cx.background_executor().clone();
                rx.recv().with_timeout(LOOK, &all).await.ok()
            } else {
                Some(rx.recv().await)
            };
            let heard = this.update(cx, |t, cx| {
                match said {
                    Some(Some(c)) => t.calls.say(c.id, c.on, c.shares, Instant::now()),
                    Some(None) => return false,
                    None => {}
                }
                t.ask(cx);
                true
            });
            if !matches!(heard, Ok(true)) {
                return;
            }
        })
        .detach();
    }

    /// Puts up the popup for a call to be asked about, or takes it away.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let recording = matches!(self.now, Now::Recording { .. });
        let turn = self.calls.turn(recording, Instant::now());
        if turn == ask::Turn::Keep {
            return;
        }
        close(self.popup.take(), cx);
        if let ask::Turn::Show(nr) = turn {
            self.popup = ask::open(nr, cx.weak_entity(), cx);
            if self.popup.is_none() {
                self.calls.unshown();
            }
        }
    }

    /// Popup `nr` was answered; its window is gone already.
    fn asked(&mut self, nr: u64, yes: bool, cx: &mut Context<Self>) {
        let recording = matches!(self.now, Now::Recording { .. });
        match self.calls.answer(nr, yes, recording, Instant::now()) {
            ask::Answer::Record => {
                // one that was cut off before is another meeting: its report is written from what there is
                self.settle(false, cx);
                self.click(cx);
                if let Some(why) = self.trouble.as_deref() {
                    warn("Not recording this meeting", why);
                }
            }
            ask::Answer::No => {}
            ask::Answer::CallOver => {
                notify("Not recording", "That call is already over.", "normal");
            }
            ask::Answer::TooLate => {
                let why = "That question had run out. To record, click Record in FEMME.";
                notify("Not recording", why, "normal");
            }
        }
        self.ask(cx);
    }

    fn click(&mut self, cx: &mut Context<Self>) {
        match &self.now {
            Now::Recording { .. } => self.stop(cx),
            Now::Idle => {
                crate::usage::used("meeting recorder", cx);
                let started = rec::now();
                let secs = started / 1000;
                let zone = clock::local_offset(secs);
                let meta = Meta {
                    id: format!("m{started}"),
                    title: clock::short_when(secs, zone),
                    started,
                    zone,
                    ..Meta::default()
                };
                let made = store::root()
                    .ok_or_else(|| "no home directory".to_owned())
                    .and_then(|r| store::create(&r, &meta).map_err(|e| e.to_string()));
                match made {
                    Ok(dir) => self.record(dir, meta, cx),
                    Err(e) => self.trouble = Some(format!("Not recording: {e}")),
                }
            }
            Now::CutOff { .. } => {}
        }
        cx.notify();
    }

    fn record(&mut self, dir: PathBuf, meta: Meta, cx: &mut Context<Self>) {
        self.trouble = None;
        self.now = Now::Recording {
            rec: rec::Recorder::start(&dir),
            names: self.door.as_ref().map(|d| d.listen(&dir)),
            dir: dir.clone(),
            meta: meta.clone(),
        };
        self.work(dir, meta, cx);
        self.ask(cx);
        tell(
            "Recording this meeting",
            "Your microphone and the computer's sound. Stop it in FEMME's top bar.",
        );
        self.tick = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let on = this.update(cx, |t, cx| {
                cx.notify();
                match &t.now {
                    Now::Recording { rec, names, .. } => {
                        let before = (t.trouble.clone(), t.notice);
                        t.trouble = rec.trouble();
                        let heard = names
                            .as_ref()
                            .map_or((false, false, false), names::Listener::heard);
                        t.notice = notice(rec.heard(), heard);
                        // each trouble is told once, when it starts
                        if t.trouble.is_some() && t.trouble != before.0 {
                            warn(
                                "Meeting recording: trouble",
                                t.trouble.as_deref().unwrap_or(""),
                            );
                        } else if t.notice.is_some() && t.notice != before.1 {
                            tell("Meeting recording", t.notice.unwrap_or(""));
                        }
                        true
                    }
                    _ => false,
                }
            });
            if !matches!(on, Ok(true)) {
                return;
            }
        }));
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Now::Recording {
            dir,
            mut meta,
            rec,
            names,
            ..
        } = std::mem::replace(&mut self.now, Now::Idle)
        else {
            return;
        };
        drop((rec, names));
        meta.ended = Some(rec::now());
        self.trouble = store::save(&dir, &meta).err().map(|e| e.to_string());
        self.notice = None;
        self.tick = None;
        tell(
            "Recording stopped",
            if self.always {
                "Writing the report: its chat opens in FEMME when it is ready."
            } else {
                "FEMME asks whether to send it to OpenAI for the transcript. Nothing is sent before you answer."
            },
        );
        cx.notify();
    }

    /// Whether the sound of every meeting is sent without asking.
    pub fn always(&self) -> bool {
        self.always
    }

    /// The user's word on every meeting, kept for the next start; one that cannot be kept is a no.
    pub fn set_always(&mut self, always: bool, cx: &mut Context<Self>) {
        match consent::save(always) {
            Ok(()) => self.always = always,
            // what is not kept is not a yes, and a no holds for this run at least
            Err(e) => {
                self.always = false;
                self.trouble = Some(format!("Your answer could not be kept: {e}"));
            }
        }
        cx.notify();
    }

    /// The user's word on sending one meeting's sound.
    fn send(&mut self, id: &str, yes: bool, cx: &mut Context<Self>) {
        let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) else {
            return;
        };
        let kept = store::meta(&j.dir)
            .ok_or_else(|| "its folder cannot be read".to_owned())
            .and_then(|m| {
                let m = Meta {
                    send: Some(yes),
                    ..m
                };
                store::save(&j.dir, &m).map_err(|e| e.to_string())
            });
        match kept {
            Ok(()) => j.asks = None,
            Err(e) => self.trouble = Some(format!("Your answer could not be kept: {e}")),
        }
        cx.notify();
    }

    /// What becomes of a meeting that was cut off: on with it, or its report from what there is.
    fn settle(&mut self, go_on: bool, cx: &mut Context<Self>) {
        let Now::CutOff { dir, mut meta, at } = std::mem::replace(&mut self.now, Now::Idle) else {
            return;
        };
        if go_on {
            self.record(dir, meta, cx);
        } else {
            meta.ended = Some(at);
            self.trouble = store::save(&dir, &meta).err().map(|e| e.to_string());
            self.work(dir, meta, cx);
        }
        cx.notify();
    }

    fn call(&mut self, path: &str, body: Value, cx: &mut Context<Self>) -> Task<Answer> {
        let Some(net) = self.net.clone() else {
            return Task::ready(Answer::Later("no daemon connection".into()));
        };
        let req = Req::BoardApi {
            method: "POST".into(),
            path: path.into(),
            body: body.to_string(),
        };
        let sent = net.update(cx, |n, cx| n.try_run_for(BoxId::Remote, req, ANSWER, cx));
        cx.background_spawn(async move { read(sent.await) })
    }

    /// Transcribes a meeting, from wherever it stands, until its chat is there.
    fn work(&mut self, dir: PathBuf, meta: Meta, cx: &mut Context<Self>) {
        let id = meta.id.clone();
        let kept = dir.clone();
        let run = cx.spawn({
            let id = id.clone();
            async move |this, cx| {
                let mut st = {
                    let dir = dir.clone();
                    cx.background_spawn(async move { store::load(&dir) }).await
                };
                let mut refused = (0, 0);
                loop {
                    let d = dir.clone();
                    let (back, meta, next, err) = cx
                        .background_spawn(async move {
                            // the end is read before the cut: what is recorded until then is all
                            let meta = store::meta(&d).unwrap_or_default();
                            let err = store::cut(&d, &mut st, meta.ended.is_some()).err();
                            let next = st
                                .next()
                                .map(|(n, p)| (n, store::wav(&d, &p), store::hint(&d)));
                            (st, meta, next, err)
                        })
                        .await;
                    st = back;
                    let (done, total) = (st.done(), st.pieces.len());
                    let say = |wait: Option<String>| {
                        let id = id.clone();
                        move |t: &mut Meeting, cx: &mut Context<Meeting>| {
                            if let Some(j) = t.jobs.iter_mut().find(|j| j.id == id) {
                                (j.done, j.total, j.wait, j.asks) = (done, total, wait, None);
                                cx.notify();
                            }
                        }
                    };
                    let Ok(always) = this.update(cx, |t, _| t.always) else {
                        return;
                    };
                    if err.is_none() && total > 0 && !(always || meta.send == Some(true)) {
                        // nothing leaves this computer without the user's word
                        let on = this.update(cx, |t, cx| {
                            if meta.send == Some(false) {
                                t.jobs.retain(|j| j.id != id);
                                cx.notify();
                                return false;
                            }
                            if let Some(j) = t.jobs.iter_mut().find(|j| j.id == id) {
                                let asks = meta.ended.is_some().then(|| meta.title.clone());
                                if j.asks != asks {
                                    j.asks = asks;
                                    cx.notify();
                                }
                            }
                            true
                        });
                        if !matches!(on, Ok(true)) {
                            return;
                        }
                        cx.background_executor().timer(ASKED).await;
                        continue;
                    }
                    let mut pause = Duration::ZERO;
                    let mut wait = None;
                    if let Some(e) = err {
                        (wait, pause) = (Some(format!("the recording cannot be read: {e}")), AGAIN);
                    } else if let Some((n, wav, hint)) = next {
                        let answer = match wav {
                            Ok(wav) => {
                                let audio = base64::engine::general_purpose::STANDARD.encode(wav);
                                let body = json!({"audio": audio, "ext": "wav", "prompt": hint});
                                let Ok(sent) =
                                    this.update(cx, |t, cx| t.call("/api/meetings/stt", body, cx))
                                else {
                                    return;
                                };
                                sent.await
                            }
                            Err(e) => Answer::Later(format!("the recording cannot be read: {e}")),
                        };
                        let kept = match answer {
                            Answer::Ok(body) => store::answered(&dir, &mut st, n, &body, &hint),
                            Answer::Limit(secs) => {
                                wait = Some(limit(secs));
                                // asked again each minute: a better plan bought meanwhile counts at once
                                pause = Duration::from_secs_f64((secs + 0.5).min(60.));
                                Ok(())
                            }
                            Answer::Refused(why) => {
                                refused = (n, if refused.0 == n { refused.1 + 1 } else { 1 });
                                if refused.1 >= REFUSALS {
                                    store::failed(&dir, &mut st, n, &why).map_err(|e| e.to_string())
                                } else {
                                    Err(why)
                                }
                            }
                            Answer::Later(why) => Err(why),
                        };
                        if let Err(why) = kept {
                            (wait, pause) = (Some(why), AGAIN);
                        }
                    } else if meta.ended.is_some() {
                        match finish(&this, &dir, &st, meta, cx).await {
                            None => return,
                            Some(why) => (wait, pause) = (Some(why), AGAIN),
                        }
                    } else {
                        pause = LOOK;
                    }
                    if this.update(cx, say(wait)).is_err() {
                        return;
                    }
                    if !pause.is_zero() {
                        cx.background_executor().timer(pause).await;
                    }
                }
            }
        });
        self.jobs.push(Job {
            id,
            dir: kept,
            done: 0,
            total: 0,
            wait: None,
            asks: None,
            _run: run,
        });
    }

    fn status(&self) -> Option<(String, String)> {
        let recording = match &self.now {
            Now::Recording { meta, .. } => Some(meta.id.as_str()),
            _ => None,
        };
        let j = self
            .jobs
            .iter()
            .find(|j| Some(j.id.as_str()) != recording && j.asks.is_none())?;
        let short = format!("meeting report: {}/{} heard", j.done, j.total);
        Some(match &j.wait {
            Some(w) => (
                format!(
                    "{short}, waiting: {}",
                    w.chars().take(70).collect::<String>()
                ),
                format!(
                    "Waiting: {w}. It goes on by itself; the recording is safe on this computer."
                ),
            ),
            None => (
                short,
                "The speech is being transcribed. The meeting's chat opens when it is done.".into(),
            ),
        })
    }
}

/// Hands the finished transcript to the daemon, which opens the chat. Why not, when it did not.
async fn finish(
    this: &gpui::WeakEntity<Meeting>,
    dir: &Path,
    st: &store::State,
    mut meta: Meta,
    cx: &mut gpui::AsyncApp,
) -> Option<String> {
    let (text, people, notes) = store::transcript(dir, st, &meta);
    let sid = if text.is_empty() {
        NO_CHAT.to_owned()
    } else {
        let body = json!({
            "id": meta.id, "title": meta.title, "started": meta.started, "ended": meta.ended, "when": meta.when(),
            "people": people, "audio": dir, "transcript": text, "notes": notes,
        });
        let sent = this
            .update(cx, |t, cx| t.call("/api/meetings", body, cx))
            .ok()?;
        match sent.await {
            Answer::Ok(body) => {
                let v: Value = serde_json::from_str(&body).unwrap_or_default();
                match v["sid"].as_str() {
                    Some(s) => s.to_owned(),
                    None => return Some("the daemon named no chat".into()),
                }
            }
            Answer::Limit(_) => return Some("the daemon is busy".into()),
            Answer::Refused(why) | Answer::Later(why) => return Some(why),
        }
    };
    std::fs::write(dir.join("transcript.md"), &text).ok();
    meta.sid = Some(sid.clone());
    if let Err(e) = store::save(dir, &meta) {
        return Some(e.to_string());
    }
    this.update(cx, |t, cx| {
        t.jobs.retain(|j| j.id != meta.id);
        match sid.parse() {
            Ok(sid) => {
                tell("The meeting's chat is ready", &meta.title);
                cx.emit(Opened(sid))
            }
            Err(_) => {
                t.trouble = Some("Nobody spoke in that recording, so there is no report.".into())
            }
        }
        cx.notify();
    })
    .ok();
    None
}

impl Render for Meeting {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let small = |text: String| {
            div()
                .flex_none()
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
                .child(text)
        };
        let bar = div().flex().flex_none().items_center().gap(px(8.));
        let bar = bar.when_some(self.status(), |b, (text, tip)| {
            b.child(
                small(text)
                    .id("meeting-status")
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            )
        });
        let bar = bar.when_some(self.trouble.clone(), |b, why| {
            b.child(small(why).text_color(bad()))
        });
        let bar = bar.when_some(self.notice, |b, what| {
            b.child(small(format!("! {what}")).text_color(bad()))
        });
        let asks = self
            .jobs
            .iter()
            .find_map(|j| Some((j.id.clone(), j.asks.clone()?)));
        let bar = bar.when_some(asks, |b, (id, title)| {
            let answer = |button: &'static str, words: &'static str, tip: &'static str| {
                ui::button(button, words)
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            };
            let (once, never) = (id.clone(), id);
            b.child(small(format!(
                "{title}: send the audio to OpenAI for the transcript?"
            )))
            .child(
                answer(
                    "meeting-always",
                    "Always",
                    "This meeting and every later one. The femme menu turns it off again.",
                )
                .on_click(cx.listener(|t, _, _, cx| t.set_always(true, cx))),
            )
            .child(
                answer(
                    "meeting-once",
                    "Only this one",
                    "Transcribes this meeting and writes its report; the next one asks again.",
                )
                .on_click(cx.listener(move |t, _, _, cx| t.send(&once, true, cx))),
            )
            .child(
                answer(
                    "meeting-never",
                    "Not this one",
                    "The recording stays on this computer: no transcript and no report.",
                )
                .on_click(cx.listener(move |t, _, _, cx| t.send(&never, false, cx))),
            )
        });
        match &self.now {
            Now::Idle => bar.child(
                ui::button_box("meeting-record")
                    .child(div().text_color(bad()).child("●"))
                    .child("Record")
                    .tooltip(|window, cx| {
                        Tooltip::new(
                            "Record this meeting: your microphone and the computer's sound",
                        )
                        .build(window, cx)
                    })
                    .on_click(cx.listener(|t, _, _, cx| t.click(cx))),
            ),
            Now::Recording { meta, .. } => {
                let on = theme::text_on(bad());
                bar.child(
                    ui::button_live("meeting-stop")
                        .child(format!(
                            "● Recording {}",
                            cut::clock(rec::now() - meta.started)
                        ))
                        .child(div().w(px(1.)).h(px(12.)).bg(on))
                        .child("■ Stop")
                        .tooltip(|window, cx| {
                            Tooltip::new("Stop recording and write the report").build(window, cx)
                        })
                        .on_click(cx.listener(|t, _, _, cx| t.click(cx))),
                )
            }
            Now::CutOff { at, .. } => {
                let secs = at / 1000;
                let when = clock::long_when(secs, clock::local_offset(secs));
                bar.child(small(format!("The recording stopped with FEMME, {when}")))
                    .child(
                        ui::button("meeting-go-on", "Go on recording")
                            .on_click(cx.listener(|t, _, _, cx| t.settle(true, cx))),
                    )
                    .child(
                        ui::button("meeting-finish", "Write the report")
                            .on_click(cx.listener(|t, _, _, cx| t.settle(false, cx))),
                    )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_recording_misses_is_said_while_it_can_be_helped() {
        let fine = (false, 0, 60_000);
        assert_eq!(notice(fine, (true, true, false)), None);
        assert_eq!(
            notice((false, 5_000, 2_000), (false, false, false)),
            None,
            "too early to say"
        );
        assert!(notice((true, 0, 0), (true, true, false))
            .unwrap()
            .contains("microphone"));
        assert!(notice((false, 61_000, 0), (true, true, false))
            .unwrap()
            .contains("others"));
        assert!(notice(fine, (false, false, false))
            .unwrap()
            .contains("Google Meet"));
        let blind = notice(fine, (true, false, true)).unwrap();
        assert!(blind.contains("Teams"), "{blind}");
        // a name came after all: the page can be read
        assert_eq!(notice(fine, (true, true, true)), None);
        assert!(notice(fine, (true, false, false))
            .unwrap()
            .contains("Nobody"));
    }

    #[test]
    fn a_limit_waits_a_refusal_counts_and_the_rest_comes_again() {
        let api = |status, body: &str| {
            read(Ok(Resp::BoardApi {
                status,
                body: body.into(),
            }))
        };
        assert!(matches!(api(200, "{}"), Answer::Ok(_)));
        assert!(matches!(api(429, r#"{"retry_after": 6.5}"#), Answer::Limit(s) if s == 6.5));
        assert!(matches!(api(429, "?"), Answer::Limit(s) if s == 10.));
        assert!(matches!(api(400, r#"{"error":"bad"}"#), Answer::Refused(w) if w == "bad"));
        let openai = |c| api(502, &format!(r#"{{"error":"OpenAI answered {c}: no"}}"#));
        assert!(matches!(openai(400), Answer::Refused(_)));
        assert!(
            matches!(openai(401), Answer::Later(_)),
            "a bad key loses no sound"
        );
        assert!(matches!(openai(503), Answer::Later(_)));
        assert!(limit(864.).contains("14 min") && !limit(6.).contains("min."));
        // no key yet, OpenAI down, a daemon too old, no connection: the sound waits
        for a in [
            api(412, "{}"),
            api(502, "{}"),
            api(404, ""),
            read(Err("off".into())),
        ] {
            assert!(matches!(a, Answer::Later(_)));
        }
    }
}
