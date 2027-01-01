//! A round between co-leads: one message to both, two answers neither saw coming from the other,
//! shown at the same moment; then, if the user wants, one shot each with both answers known, and
//! the one whose lines they kept runs it while the other checks.
//!
//! The daemon tells its messages apart by a mark in front (`[round k3f9ab]`): a turn is the
//! answer to whatever its newest message was, however late it ends.

use std::collections::BTreeMap;
use std::time::Duration;

use femme_proto::rpc::{Attachment, PromptHow};
use femme_proto::{OpId, Sid};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::outbox::{self, What};
use super::people::open;
use super::solo::{self, FIGHT, NEWEST};
use super::turns::{turns, Asked, Turn};
use super::{at, bad, new_id, Said, State, ROUNDS_KEPT};
use crate::core::{CoreError, PaneRef};
use crate::daemon::Daemon;
use crate::session::MAIN;

/// Said with every round, on the mark's line: a model that is good at its job reads the whole
/// codebase before it has an opinion.
const QUICK: &str = "Your first take, within a minute, five lookups at most, nothing built. \
    Answer only with `## Counterpoint` (bullets, or none if the idea holds) and `## Pitch` \
    (two to four bullets), 120 words in all, no code.";
/// How long a chat that is still starting is asked again.
const START_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Stage {
    Blind,
    Open,
    Fight,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Doing {
    Thinking,
    Ready,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Side {
    pub state: Doing,
    pub roast: Vec<String>,
    pub pitch: Vec<String>,
    pub shot: Vec<String>,
}

impl Side {
    fn thinking() -> Side {
        Side {
            state: Doing::Thinking,
            roast: Vec::new(),
            pitch: Vec::new(),
            shot: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub seat: String,
    pub text: String,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Round {
    pub id: String,
    pub person: String,
    pub text: String,
    pub at: i64,
    pub stage: Stage,
    pub sides: BTreeMap<String, Side>,
    pub same: Vec<[String; 2]>,
    pub kept: Vec<String>,
    pub winner: Option<String>,
    pub notes: Vec<Note>,
    /// The messages already taken as notes.
    #[serde(default)]
    pub seen: Vec<String>,
    /// What the checker said that went to the one who ran it.
    #[serde(default)]
    pub told: Vec<String>,
}

impl Round {
    fn new(person: &str, text: &str, seats: &[String]) -> Round {
        Round {
            id: new_id(),
            person: person.to_owned(),
            text: text.to_owned(),
            at: at(),
            stage: Stage::Blind,
            sides: seats
                .iter()
                .map(|s| (s.clone(), Side::thinking()))
                .collect(),
            same: Vec::new(),
            kept: Vec::new(),
            winner: None,
            notes: Vec::new(),
            seen: Vec::new(),
            told: Vec::new(),
        }
    }

    /// The end of its id, which its messages carry.
    pub(super) fn tag(&self) -> String {
        let tail = self.id.len().saturating_sub(6);
        self.id[tail..].to_lowercase()
    }

    /// What the messages of this round are marked with: `[round k3f9ab]`.
    pub(super) fn mark(&self, what: &str) -> String {
        format!("[{what} {}]", self.tag())
    }

    /// A lead has yet to give its first answer: no other may read one.
    pub(super) fn is_blind(&self) -> bool {
        match self.stage {
            Stage::Blind => true,
            Stage::Open => self.anyone_thinking(),
            Stage::Fight | Stage::Running => false,
        }
    }

    /// The fight is on and a shot is still to come.
    pub(super) fn shots_out(&self) -> bool {
        self.stage == Stage::Fight && self.anyone_thinking()
    }

    /// The fight's message gave `seat` the other one's answer.
    pub(super) fn has_read_other(&self, seat: &str) -> bool {
        self.sides.get(seat).is_some_and(|s| {
            !s.shot.is_empty() || (self.stage == Stage::Fight && s.state != Doing::Failed)
        })
    }

    fn anyone_thinking(&self) -> bool {
        self.sides.values().any(|s| s.state == Doing::Thinking)
    }

    /// The round as an app may see it: nothing of an answer before both are in.
    pub(super) fn shown(&self) -> Value {
        let mut r = self.clone();
        for s in r.sides.values_mut() {
            if self.stage == Stage::Blind {
                s.roast.clear();
                s.pitch.clear();
            }
            if self.stage == Stage::Fight && self.anyone_thinking() {
                s.shot.clear();
            }
        }
        let mut v = json!(r);
        if let Some(o) = v.as_object_mut() {
            o.remove("seen");
            o.remove("told");
        }
        v
    }

    /// Both first answers are in: the round is open, if a peek had not opened it already.
    pub(super) fn all_in(&mut self) -> bool {
        if !matches!(self.stage, Stage::Blind | Stage::Open) || self.anyone_thinking() {
            return false;
        }
        self.stage = Stage::Open;
        true
    }

    /// `seat` gives no answer: why stands where it would be.
    pub(super) fn no_answer(&mut self, seat: &str, why: &str) {
        if let Some(s) = self.sides.get_mut(seat) {
            s.state = Doing::Failed;
            if s.pitch.is_empty() {
                s.pitch = vec![format!("No answer: {why}")];
            }
        }
    }

    /// The seats it still waits for, and the mark of the message they are to answer.
    pub(super) fn waits_for(&self) -> (Vec<String>, String) {
        let waits = |s: &&String| self.sides[*s].state == Doing::Thinking;
        let seats = self.sides.keys().filter(waits).cloned().collect();
        let what = match self.stage {
            Stage::Fight => "fight",
            _ => "round",
        };
        (seats, self.mark(what))
    }

    /// Whether the user has done nothing with it yet.
    pub(super) fn untouched(&self) -> bool {
        self.kept.is_empty() && matches!(self.stage, Stage::Blind | Stage::Open)
    }

    /// The line an id (`opus:pitch:0`) names.
    fn line(&self, id: &str) -> Option<&str> {
        let mut parts = id.split(':');
        let (seat, kind, n) = (parts.next()?, parts.next()?, parts.next()?);
        let side = self.sides.get(seat)?;
        let of = match kind {
            "roast" => &side.roast,
            "pitch" => &side.pitch,
            "shot" => &side.shot,
            _ => return None,
        };
        of.get(n.parse::<usize>().ok()?).map(String::as_str)
    }

    /// The side with more kept lines; `None` on a tie, which nobody but the user breaks.
    fn ahead(&self) -> Option<String> {
        let count = |seat: &str| {
            let mine = |k: &&String| k.split(':').next() == Some(seat);
            self.kept.iter().filter(mine).count()
        };
        let mut by: Vec<(usize, &String)> = self.sides.keys().map(|k| (count(k), k)).collect();
        by.sort_by_key(|a| std::cmp::Reverse(a.0));
        match by.as_slice() {
            [(a, k), (b, _), ..] if a > b => Some((*k).clone()),
            [(a, k)] if *a > 0 => Some((*k).clone()),
            _ => None,
        }
    }
}

impl State {
    pub(super) fn round_by(&self, tag: &str) -> Option<&Round> {
        self.rounds.values().flatten().find(|r| r.tag() == tag)
    }

    /// The chat of each seat of a person: its key, its name and the chat.
    fn chats(&self, person: &str) -> Vec<(String, String, Sid)> {
        let seats = self.person(person).into_iter().flat_map(|p| &p.seats);
        seats
            .filter_map(|s| Some((s.key.clone(), s.name.clone(), s.sid?)))
            .collect()
    }

    /// What `checker` found goes to the one who ran the round, who tells the user.
    pub(super) fn tell_runner(&mut self, r: &Round, checker: &str, found: String) -> Option<Sid> {
        let all = self.chats(&r.person);
        let name = all.iter().find(|(k, ..)| k == checker);
        let name = name.map_or(checker, |(_, n, _)| n);
        let sid = all
            .iter()
            .find(|(k, ..)| r.winner.as_ref() == Some(k))
            .map(|(.., sid)| *sid)?;
        let text = format!(
            "{}\n{name}, the other lead, looked at what you ran. The user does not see this; what \
             {name} found:\n\n{found}\n\nIf something is wrong, have a worker put it right. Then \
             tell the user in a sentence or two what of it matters to them.",
            r.mark("checked"),
        );
        let (round, checker) = (r.id.clone(), checker.to_owned());
        let what = What::Found {
            round,
            checker,
            found,
        };
        self.owe(sid, text, Vec::new(), what);
        Some(sid)
    }

    /// What was found stands under the round: the one who ran it cannot be told.
    pub(super) fn note_found(&mut self, round: &str, checker: &str, found: &str) {
        if let Some(r) = self.round_mut(round) {
            r.notes.push(Note {
                seat: checker.to_owned(),
                text: found.to_owned(),
                at: at(),
            });
        }
    }

    /// The run did not start: back to where the user can press it again.
    pub(super) fn not_run(&mut self, round: &str) {
        if let Some(r) = self.round_mut(round) {
            r.stage = Stage::Open;
            r.winner = None;
        }
    }

    /// The run has started: whoever runs it is who the user goes on with, until they move the
    /// switch.
    pub(super) fn runs(&mut self, round: &str) {
        let r = self.round_mut(round);
        if let Some((person, who)) = r.and_then(|r| Some((r.person.clone(), r.winner.clone()?))) {
            self.to.insert(person, who);
        }
    }
}

/// The seats of `person`, and which of them the user's next message goes to ([`FIGHT`]: all).
fn whom(d: &Daemon, person: &str) -> (Vec<String>, String) {
    d.org.read(|st| {
        let p = st.person(person).into_iter();
        let keys = p.flat_map(|p| p.seats.iter().map(|s| s.key.clone()));
        let stands = st.alone(person).unwrap_or(FIGHT).to_owned();
        (keys.collect(), stands)
    })
}

/// Makes sure that `person` has the chats a message of the user's goes to now.
pub(super) async fn ready(d: &Daemon, person: &str) -> Result<(), (u16, String)> {
    let (keys, stands) = whom(d, person);
    let to = Some(&*stands).filter(|to| keys.len() > 1 && *to != FIGHT);
    open(d, person, to).await.map(|_| ())
}

/// Sends the user's words: to both leads as a round, to one of them alone or to a single manager
/// as they are. `to` is what the switch showed when they were sent, else it is where it stands.
/// `note` is FEMME's own, for the agents alone: a round shows what the user said and nothing else.
/// `id` is the app's name for the message, which is taken once under it.
pub(super) async fn say(
    d: &Daemon,
    (person, to): (&str, Option<&str>),
    text: &str,
    blobs: Vec<Attachment>,
    paths: &[String],
    note: &str,
    id: Option<&str>,
) -> Said {
    if let Some(answer) = d.org.read(|st| st.taken(id)) {
        return Ok(answer);
    }
    let (keys, stands) = whom(d, person);
    let to = Some(to.unwrap_or(&stands)).filter(|to| keys.len() > 1 && *to != FIGHT);
    if let Some(to) = to.filter(|to| !keys.iter().any(|k| k == to)) {
        return bad(format!("{to}: nobody on that side"));
    }
    // the other lead is not needed for a message to one alone, and may not be able to start
    let sids = open(d, person, to).await?;
    let mut text = text.to_owned();
    for p in paths {
        text.push_str(&format!("\n\nAttached: {p}"));
    }
    if let (Some(to), [sid]) = (to, &sids[..]) {
        look_over(d, *sid, &text);
        return solo::say(d, person, (to, *sid), text, blobs, note, id);
    }
    if let [sid] = sids[..] {
        // the same one again waits here until it is known how the first went
        let lane = d.org.lane(sid);
        let _alone = lane.lock().await;
        if let Some(answer) = d.org.read(|st| st.taken(id)) {
            return Ok(answer);
        }
        let op = id.and_then(|id| id.parse::<OpId>().ok());
        let here = op.is_some_and(|op| outbox::came(d, sid, &op.to_string()));
        if !here {
            send(d, sid, &format!("{text}{note}"), &blobs, op, None)
                .await
                .map_err(oops)?;
        }
        let answer = json!({ "sid": sid.to_string() });
        d.org.change(|st| st.take(id, &answer));
        return Ok(answer);
    }
    let round = Round::new(person, &text, &keys);
    let (round_id, mark) = (round.id.clone(), round.mark("round"));
    let answer = json!({ "round": round_id });
    // it may have been taken while its chats were opened
    let twice = d.org.change(|st| {
        if let Some(answer) = st.taken(id) {
            return Some(answer);
        }
        st.take(id, &answer);
        let all = st.rounds.entry(person.to_owned()).or_default();
        all.push(round);
        let over = all.len().saturating_sub(ROUNDS_KEPT);
        all.drain(..over);
        for (seat, sid) in keys.into_iter().zip(&sids) {
            let text = format!("{mark} {QUICK}\n{text}{note}");
            let round = round_id.clone();
            st.owe(*sid, text, blobs.clone(), What::Side { round, seat });
        }
        None
    });
    if let Some(answer) = twice {
        return Ok(answer);
    }
    look_over(d, sids[0], &text);
    for sid in sids {
        outbox::post(d, sid);
    }
    Ok(answer)
}

/// Whose the message is, on a task of its own: an offer to move may come of it.
fn look_over(d: &Daemon, from: Sid, text: &str) {
    super::word::wrote(d, from, text);
    let (me, said) = (d.me.clone(), text.to_owned());
    tokio::spawn(async move {
        let Some(d) = me.upgrade() else { return };
        super::filing::look(&d, from, &said).await;
    });
}

fn fail(d: &Daemon, round: &str, seat: &str, why: &str) {
    d.org.change(|st| {
        if let Some(r) = st.round_mut(round) {
            r.no_answer(seat, why);
        }
    });
    settle(d, round);
}

/// Hands a chat a message as the user's, `before` in front of it for the agent alone.
pub(super) async fn send(
    d: &Daemon,
    sid: Sid,
    text: &str,
    blobs: &[Attachment],
    op: Option<OpId>,
    before: Option<String>,
) -> Result<(), CoreError> {
    let s = d.session(sid)?;
    let pane = PaneRef {
        machine: s.name.is_some().then(|| "instinct".to_string()),
        handle: s.handle,
        no: MAIN,
    };
    let until = tokio::time::Instant::now() + START_WAIT;
    let is_owed = || {
        let op = op.map(|op| op.to_string());
        d.org.read(|st| outbox::is_owed(st, op.as_deref()))
    };
    let owed = is_owed();
    loop {
        let how = PromptHow::Queue;
        match d
            .prompt_attached_after(&pane, text, blobs, how, op, before.clone())
            .await
        {
            Err(CoreError::Busy)
                if tokio::time::Instant::now() < until && !solo::gave_up(d, sid) =>
            {
                tokio::time::sleep(Duration::from_secs(1)).await;
                // the user went elsewhere with it meanwhile
                if owed && !is_owed() {
                    return Err(CoreError::NotFound);
                }
            }
            other => return other,
        }
    }
}

pub(super) fn oops(e: CoreError) -> (u16, String) {
    (502, e.to_string())
}

/// Once nobody is thinking: a blind round opens, and the two are looked over for counterpoints
/// that say the same.
pub(super) fn settle(d: &Daemon, round: &str) {
    let opened = d.org.change(|st| {
        let r = st.round_mut(round)?;
        r.all_in().then(|| r.clone())
    });
    let Some(r) = opened else { return };
    let me = d.me.clone();
    tokio::spawn(async move {
        let Some(d) = me.upgrade() else { return };
        let same = super::filing::same(&d, &r).await;
        if !same.is_empty() {
            d.org.change(|st| {
                if let Some(x) = st.round_mut(&r.id) {
                    x.same = same;
                }
            });
        }
    });
}

fn with<T>(
    d: &Daemon,
    round: &str,
    f: impl FnOnce(&mut Round) -> Result<T, (u16, String)>,
) -> Result<T, (u16, String)> {
    d.org.change(|st| match st.round_mut(round) {
        Some(r) => f(r),
        None => Err(gone()),
    })
}

pub(super) fn keep(d: &Daemon, round: &str, line: &str, on: bool) -> Said {
    with(d, round, |r| {
        if r.stage == Stage::Blind || r.line(line).is_none() {
            return bad(format!("{line}: no such line"));
        }
        r.kept.retain(|k| k != line);
        if on {
            r.kept.push(line.to_owned());
        }
        Ok(json!({ "kept": r.kept }))
    })
}

pub(super) fn peek(d: &Daemon, round: &str) -> Said {
    with(d, round, |r| {
        if r.stage == Stage::Blind {
            r.stage = Stage::Open;
        }
        Ok(json!({}))
    })
}

/// A list of lines as markdown bullets.
fn bullets<'a>(lines: impl IntoIterator<Item = &'a String>) -> String {
    let all: Vec<String> = lines.into_iter().map(|l| format!("- {l}")).collect();
    match all.is_empty() {
        true => "- none".to_owned(),
        false => all.join("\n"),
    }
}

fn gone() -> (u16, String) {
    (404, "that round is gone".to_owned())
}

pub(super) async fn fight(d: &Daemon, round: &str) -> Said {
    let sids = d.org.change(|st| {
        let r = st.round_mut(round).ok_or_else(gone)?;
        if r.stage != Stage::Open || r.anyone_thinking() {
            return bad("both have to have answered first");
        }
        if r.sides.values().any(|s| s.state == Doing::Failed) {
            return bad("one of them gave no answer to look at");
        }
        r.stage = Stage::Fight;
        for s in r.sides.values_mut() {
            s.state = Doing::Thinking;
            s.shot.clear();
        }
        let r = r.clone();
        let seats = st.chats(&r.person);
        let mut sids = Vec::new();
        for (key, _, sid) in &seats {
            let Some((other, name, _)) = seats.iter().find(|(k, ..)| k != key) else {
                continue;
            };
            let Some(o) = r.sides.get(other) else {
                continue;
            };
            let text = format!(
                "{}\nThe other lead ({name}) answered the same message without seeing yours:\n\n\
                 ## Counterpoint\n{}\n\n## Pitch\n{}",
                r.mark("fight"),
                bullets(&o.roast),
                bullets(&o.pitch),
            );
            let (round, seat) = (r.id.clone(), key.clone());
            st.owe(*sid, text, Vec::new(), What::Side { round, seat });
            sids.push(*sid);
        }
        Ok(sids)
    })?;
    for sid in sids {
        outbox::post(d, sid);
    }
    Ok(json!({}))
}

pub(super) async fn run(d: &Daemon, round: &str, winner: Option<&str>) -> Said {
    let (who, sid, sent) = d.org.change(|st| {
        let r = st.round_mut(round).ok_or_else(gone)?;
        if r.stage == Stage::Blind || r.anyone_thinking() {
            return bad("wait until both have answered");
        }
        if r.stage == Stage::Running {
            return bad("it is running already");
        }
        let who = match winner {
            Some(w) if r.sides.contains_key(w) => w.to_owned(),
            Some(w) => return bad(format!("{w}: nobody in this round")),
            None => match r.ahead() {
                Some(w) => w,
                None => return Err((409, "it is a tie: pick who runs it".to_owned())),
            },
        };
        let r = r.clone();
        let Some((.., sid)) = st.chats(&r.person).into_iter().find(|(k, ..)| *k == who) else {
            return bad("the one who won has no chat");
        };
        let text = format!(
            "{}\nThe user picked you to run this. What they said:\n\n{}\n\nThe lines they kept, as \
             the plan:\n{}\n\nBrief a worker (`femmed send` to a chat that \
             knows the subject, or `femmed spawn`; not a subagent) and end your turn: its report wakes \
             you. Check what it made yourself. Once it is right, start your message with `DONE:` and \
             say what came out and where to see it.",
            r.mark("run"),
            r.text,
            plan_of(&r, &who),
        );
        if let Some(r) = st.round_mut(round) {
            r.stage = Stage::Running;
            r.winner = Some(who.clone());
        }
        let op = st.owe(sid, text, Vec::new(), What::Run { round: r.id });
        // from here on: a message for that chat may be going out already, and this one after it
        Ok((who, sid, outbox::outcome(d, &op)))
    })?;
    outbox::post(d, sid);
    match sent.await {
        Ok(Ok(())) => Ok(json!({ "winner": who })),
        Ok(Err(why)) => Err((502, why)),
        Err(_) => Err((502, "FEMME is stopping".to_owned())),
    }
}

/// The lines the user kept, as `reader` reads them.
pub(super) fn plan_of(r: &Round, reader: &str) -> String {
    let line = |id: &String| {
        let whose = match id.split(':').next() == Some(reader) {
            true => "yours",
            false => "the other lead's",
        };
        Some(format!("({whose}) {}", r.line(id)?))
    };
    let plan: Vec<String> = r.kept.iter().filter_map(line).collect();
    match plan.is_empty() {
        true => "- none: the pitch of the one who runs it is the plan".to_owned(),
        false => bullets(&plan),
    }
}

/// Where the last answer in the form of a round begins.
fn heading(answer: &str) -> Option<usize> {
    let all = ["## Counterpoint", "## Roast"];
    all.iter().filter_map(|h| answer.rfind(h)).max()
}

/// The lines under each heading of an answer: (counterpoints, pitch). A line goes on over the
/// indented ones after it; an answer with no headings is all pitch.
pub(super) fn parse(answer: &str) -> (Vec<String>, Vec<String>) {
    // a model that wrote a draft first, then the answer: the last one counts, even when it starts
    // at the end of the draft's line
    let answer = &answer[heading(answer).unwrap_or(0)..];
    let (mut roast, mut pitch) = (Vec::new(), Vec::new());
    let (mut in_roast, mut open) = (false, false);
    for raw in answer.lines() {
        let line = raw.trim();
        let bare = line
            .trim_matches(|c: char| "#*_: ".contains(c))
            .to_lowercase();
        let heading = line.starts_with('#') || line.starts_with("**") && line.len() < 40;
        if heading && ["counterpoint", "counterpoints", "roast"].contains(&bare.as_str()) {
            (in_roast, open) = (true, false);
            continue;
        }
        if heading && bare == "pitch" {
            (in_roast, open) = (false, false);
            continue;
        }
        if line.is_empty() || line.starts_with("```") {
            open = false;
            continue;
        }
        let into: &mut Vec<String> = if in_roast { &mut roast } else { &mut pitch };
        let item = ["- ", "* ", "• "].iter().find_map(|b| line.strip_prefix(b));
        match (item, into.last_mut()) {
            (None, Some(last)) if open => {
                last.push(' ');
                last.push_str(line);
            }
            (item, _) => into.push(item.unwrap_or(line).trim().to_owned()),
        }
        open = true;
    }
    let none = |l: &String| {
        let l = l
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        l == "none" || l == "no counterpoint"
    };
    roast.retain(|l| !none(l));
    (roast, pitch)
}

/// A seat's turn ended: its answers go to the rounds that wait for them, what the one who runs a
/// round says about it goes to that round's notes, and the rest to the talks.
pub(super) fn turn_ended(d: &Daemon, sid: Sid) {
    let Some((person, seat)) = d.org.read(|st| {
        let (p, s) = st.seat_of(sid)?;
        Some((p.id.clone(), s.key.clone()))
    }) else {
        return;
    };
    let turns = turns(d, sid, NEWEST, u64::MAX);
    for t in turns.iter().filter(|t| t.over) {
        answered(d, &seat, t);
    }
    // what was there before this chat was first heard is history
    let mut since = 0;
    d.org.change_if(|st| {
        let known = st.heard.contains_key(&sid);
        since = st.since(sid, &turns);
        !known
    });
    for t in turns.iter().filter(|t| t.over && t.at >= since) {
        reported(d, &person, &seat, t);
    }
    solo::hear(d, sid);
}

/// The answer to a round, or the shot in a fight.
fn answered(d: &Daemon, seat: &str, t: &Turn) {
    let (tag, shot) = match &t.kind {
        Asked::Round(tag) => (tag, false),
        Asked::Fight(tag) => (tag, true),
        _ => return,
    };
    if t.failed && d.org.read(|st| outbox::is_owed(st, t.op.as_deref())) {
        return;
    }
    let waits = |r: &&Round| {
        let on = match r.stage {
            Stage::Fight => shot,
            Stage::Blind | Stage::Open => !shot,
            Stage::Running => false,
        };
        on && r.sides.get(seat).map(|s| s.state) == Some(Doing::Thinking)
    };
    let id = d
        .org
        .read(|st| st.round_by(tag).filter(waits).map(|r| r.id.clone()));
    let Some(id) = id else { return };
    // one that was read together with later messages has its answer under them, and it is one to
    // this round when it has the form asked for
    let shared = t.with.as_ref().and_then(|w| w.said.last());
    let shared = shared.filter(|l| heading(&l.text).is_some());
    let Some(answer) = t.answer().filter(|_| !is_error(t)).or(shared) else {
        return fail(d, &id, seat, &t.why());
    };
    let (roast, pitch) = parse(&answer.text);
    d.org.change(|st| {
        let Some(s) = st.round_mut(&id).and_then(|r| r.sides.get_mut(seat)) else {
            return;
        };
        s.state = Doing::Ready;
        if shot {
            s.shot = roast.into_iter().chain(pitch).collect();
        } else {
            (s.roast, s.pitch) = (roast, pitch);
        }
    });
    settle(d, &id);
}

/// It ended in an error and said nothing else: "you've hit your limit" is no answer.
fn is_error(t: &Turn) -> bool {
    match (&t.end, t.answer()) {
        (Some(super::turns::End::Error(e)), Some(l)) => l.text.trim() == e.trim(),
        _ => false,
    }
}

/// What the one who runs a round says of it, and what the checker found.
fn reported(d: &Daemon, person: &str, seat: &str, t: &Turn) {
    let note = |id: &str, item: &str, text: &str| {
        d.org.change_if(|st| {
            let Some(r) = st
                .round_mut(id)
                .filter(|r| !r.seen.iter().any(|s| s == item))
            else {
                return false;
            };
            r.seen.push(item.to_owned());
            r.notes.push(Note {
                seat: seat.to_owned(),
                text: text.to_owned(),
                at: at(),
            });
            true
        });
    };
    let by = |tag: &str| d.org.read(|st| st.round_by(tag).cloned());
    match &t.kind {
        Asked::Run(tag) => {
            if let (Some(r), Some(l)) = (by(tag), t.answer()) {
                note(&r.id, &l.item, &l.text);
            }
        }
        Asked::Report => {
            let r = d.org.read(|st| st.under_round(person, seat).cloned());
            if let (Some(r), Some(l)) = (r, t.answer()) {
                note(&r.id, &l.item, &l.text);
            }
        }
        Asked::Check(tag) => {
            let Some(r) = by(tag) else { return };
            // the message stands for a check that came to nothing
            let (item, found) = match t.answer().filter(|_| !is_error(t)) {
                Some(l) => (l.item.clone(), l.text.clone()),
                None => (t.item.clone(), format!("It was not checked: {}.", t.why())),
            };
            if r.seen.contains(&item) {
                return;
            }
            let runner = r.winner.clone().unwrap_or_default();
            let alone = d
                .org
                .read(|st| st.alone(person).is_some_and(|to| to == runner));
            if !alone {
                return note(&r.id, &item, &found);
            }
            // the user talks with the one who ran it: that one hears it, and tells them
            let sid = d.org.change(|st| {
                if let Some(x) = st.round_mut(&r.id) {
                    x.seen.push(item.clone());
                    x.told.push(item.clone());
                }
                st.tell_runner(&r, seat, found)
            });
            if let Some(sid) = sid {
                outbox::post(d, sid);
            }
            return;
        }
        _ => {}
    }
    done(d, person, seat, t);
}

/// The one who runs a round calls something done: the other lead looks at it, once.
fn done(d: &Daemon, person: &str, seat: &str, t: &Turn) {
    if matches!(
        t.kind,
        Asked::Round(_) | Asked::Fight(_) | Asked::Checked(_)
    ) {
        return;
    }
    let says = |l: &&super::turns::Line| super::waiting::closes(&l.text);
    let Some(l) = t.said.iter().rev().find(says) else {
        return;
    };
    let key = format!("done:{}", l.item);
    let mut checker = None;
    d.org.change_if(|st| {
        let all = st.rounds.get_mut(person);
        let r = all.and_then(|all| all.iter_mut().rfind(|r| r.stage == Stage::Running));
        let Some(r) = r.filter(|r| r.winner.as_deref() == Some(seat) && !r.seen.contains(&key))
        else {
            return false;
        };
        r.seen.push(key);
        let r = r.clone();
        let other = st.chats(person).into_iter().find(|(k, ..)| k != seat);
        let Some((key, _, sid)) = other else {
            return true;
        };
        let text = format!(
            "{}\nThe other lead ran this and says it is done. What the user asked:\n\n{}\n\nThe \
             result as reported:\n\n{}",
            r.mark("check"),
            r.text,
            l.text,
        );
        let (round, checker_key) = (r.id, key);
        let what = What::Check {
            round,
            checker: checker_key,
        };
        st.owe(sid, text, Vec::new(), what);
        checker = Some(sid);
        true
    });
    if let Some(sid) = checker {
        outbox::post(d, sid);
    }
}
