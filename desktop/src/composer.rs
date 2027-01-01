//! The input box under the transcript: what the user types goes to the session as a prompt
//! (`Req::Prompt`), attached images and files are uploaded first (`Req::BlobPut`) and shown as
//! hoverable thumbnails. Owned by the composer agent (docs/desktop-ui.md §composer).
//!
//! The pure parts (what a blob is, the draft and its chip state machine, reading a file under the
//! upload cap) live in the submodules and are unit-tested; this file is the gpui view around them.
#![warn(missing_docs)]

#[cfg(test)]
mod again_tests;
mod chips;
pub(crate) mod disk;
mod draft;
mod esc;
mod files;
#[cfg(test)]
mod heard_tests;
mod history;
pub(crate) mod limits;
#[cfg(test)]
mod limits_tests;
mod model_pick;
mod permission;
pub(crate) mod say;
mod slash;
mod sniff;
mod suggest;
mod takeback;
pub mod watches;
mod xp;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use femme_client::Event;
use femme_proto::rpc::{PromptHow, Req, Resp, Scope};
use femme_proto::state::{Agent, Context as Xp, ItemKind, Row, SessionStatus};
use femme_proto::{OpId, Sid};
use gpui::{
    deferred, div, prelude::FluentBuilder as _, px, relative, App, AppContext as _, ClipboardEntry,
    ClipboardItem, Context, Div, Entity, EntityInputHandler as _, ExternalPaths, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, Keystroke, KeystrokeEvent,
    ModifiersChangedEvent, ParentElement as _, PathPromptOptions, Render, Rgba, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
};
use gpui_component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_component::tooltip::Tooltip;

use self::chips::Previews;
use self::draft::{
    join_notices, picker_notice, Chip, ChipId, Drafts, Outgoing, Target, UPLOAD_GONE,
};
use crate::net::{ClientEvent, Link, Net};
use crate::org::unsure::{self, UNANSWERED};
use crate::theme::{
    self, accent, accent_text, bad, muted, neon, panel, paper, BODY_SIZE, BTN_SIZE, FONT_MONO,
    FONT_PIXEL, META_SIZE,
};
use crate::ui::{button, button_dark, menu, menu_item, meta, row, ruled};

/// Ctrl+Alt held for less than this was not meant as dictation: nothing is written.
const TAP: std::time::Duration = std::time::Duration::from_millis(300);
/// The input is this many lines tall when empty...
const MIN_ROWS: usize = 2;
/// ...grows with the text up to this many, then scrolls.
const MAX_ROWS: usize = 8;
/// An empty or failed `Req::Commands` is asked again at most this often, so that a daemon deployed
/// later fills the `/` menu.
const COMMANDS_RETRY: Duration = Duration::from_secs(30);

/// The composer: the attachment chips, a multi-line input and the send button, for the session
/// the shell last gave it with [`Composer::set_session`]. What was typed and attached is kept per
/// session, so switching away and back loses nothing.
pub struct Composer {
    net: Option<Entity<Net>>,
    session: Option<Sid>,
    /// The element focus lands on before the input exists, and the one the shell may focus.
    focus: FocusHandle,
    /// Made on the first render: a `TextareaState` needs a `Window`, which `new` does not have.
    input: Option<Entity<TextareaState>>,
    drafts: Drafts,
    /// Where drafts are kept between runs (see [`disk`]); `None` when the environment names no home.
    disk: Option<std::path::PathBuf>,
    /// The session changed: the next render puts its draft text into the input.
    reload: bool,
    /// The placeholder the input shows now.
    placeholder: String,
    /// What it says instead when the message goes to somebody of the org ([`say`]).
    say_hint: Option<String>,
    /// Whether the input holds no text, kept so the send button follows without re-reading it.
    input_empty: bool,
    /// Images pasted so far: names the next `paste-<n>.png`.
    pastes: u32,
    /// What the last render drew, to re-render only when the session's kind changes.
    last_target: Target,
    /// The permission mode the last render's pill showed, to re-render when it changes.
    last_permission: Option<String>,
    /// The context the XP bar last showed; the model is observed for a change of it.
    last_xp: Option<Xp>,
    /// The boxes' accounts, for the limits left of `send`.
    accounts: Option<Entity<limits::Accounts>>,
    /// The chats this one keeps an eye on.
    watches: watches::Chips,
    /// When the bar last levelled up.
    level_up: xp::LevelUp,
    previews: Previews,
    /// The right-click menu of the chips, and the preview its `open` keeps on screen.
    ctx: Entity<crate::ui::ctx::Menu>,
    /// The btw card of the right strip: picking `/btw`, or Enter on it alone, opens it.
    btw: Option<Entity<crate::app::btw::Btw>>,
    /// The transcript above: `/mcp` opens its panel of the chat's MCP servers.
    transcript: Option<Entity<crate::transcript::Transcript>>,
    /// Where the message goes instead of to a session, when this is the versus screen's composer.
    say: Option<say::Say>,
    /// The dictation switch: while it is on, F8 here records and writes what was said.
    dictation: Option<Entity<crate::dictation::Dictation>>,
    /// The session being dictated into, since when, and whether the recording has ended and its
    /// text is being written: the strip over the input ([`dictation_strip`]).
    dictating: Option<(Sid, Instant, bool)>,
    /// Done when the take before the next one is written: they keep the order they were spoken in.
    take_before: Option<tokio::sync::oneshot::Receiver<()>>,
    /// Ctrl+Alt were held, with nothing else, at the last change of the modifiers.
    chord: bool,
    /// The daemon's slash commands (`Req::Commands`), names without the `/`; empty until it answers.
    commands: Vec<String>,
    /// When `Req::Commands` was last sent on this connection (`None`: not yet).
    asked: Option<Instant>,
    /// Whether the link was up at the last look, to ask again on each new connection.
    link_up: bool,
    /// The `/` menu's selected row.
    pick: usize,
    /// The query the menu was drawn for: another one selects the first row again.
    query: String,
    /// Esc closed the menu; the next edit opens it again.
    menu_off: bool,
    /// Whether the last render drew the menu, so that an edit that closes it re-renders.
    menu_shown: bool,
    /// The `/model` picker, while it is open ([`model_pick`]).
    model_picker: Option<model_pick::Picker>,
    /// What the user sent in each session, for Up and Down ([`history`]).
    history: HashMap<Sid, history::History>,
    /// Where Up and Down have got to in the selected session's history.
    browse: history::Browse,
    /// The last Esc in the window, to tell a held Esc from a press ([`esc`]).
    esc_repeats: esc::Repeats,
    /// The Esc going down now ended something in the message box ([`Composer::esc_key`]): its
    /// `Escape` action must not interrupt. Set again on every Esc.
    esc_quiet: bool,
    /// A stop that ends background work waits for a second Esc ([`esc::Arm`]); its line shows.
    stop_arm: esc::Arm,
    /// Takes the stop's line away once its time is up.
    stop_timer: Option<Task<()>>,
    /// Per session, whether its newest row is still the user's prompt: Esc then takes it back.
    fresh: HashMap<Sid, takeback::Fresh>,
    /// The last prompt sent in each session, kept so that a take-back restores it as it was.
    last_sent: HashMap<Sid, LastSent>,
    /// What went out to chats, as it went.
    #[cfg(test)]
    went: Vec<Pending>,
    /// The router's suggestion for the draft on show ([`suggest`]): the line under the input.
    suggestion: Option<Suggestion>,
    /// The rest after the last edit, then the router asked about the draft: replaced (dropped,
    /// so cancelled) on each edit.
    pause: Option<Task<()>>,
    /// Per chat, whether it follows the router without asking: a suggestion arrives already
    /// taken. Read from [`disk`] when the chat is first shown; off by default.
    auto: HashMap<Sid, bool>,
    _subs: Vec<Subscription>,
}

/// A draft the router was asked about: the session, the text, the answer to come.
type Asked = (Sid, String, Task<Result<Resp, String>>);

/// What the router suggested for a draft, and whether Tab took it.
struct Suggestion {
    /// The session it was asked for.
    sid: Sid,
    /// The draft it was asked about: shown only while the input still holds exactly this.
    text: String,
    hint: suggest::Hint,
    /// Tab took it: the message runs at its effort.
    accepted: bool,
}

/// A prompt the daemon has: what Esc puts back when it is taken back.
struct LastSent {
    /// What went out ([`Outgoing::text`]).
    body: String,
    /// The text as typed.
    text: String,
    /// Its attachment chips, uploaded.
    chips: Vec<Chip>,
}

/// A prompt on its way: what to clear once the daemon has it.
#[derive(Clone)]
struct Pending {
    sid: Sid,
    /// What goes out, trimmed ([`Outgoing::text`]).
    body: String,
    /// The text as typed (not trimmed), to tell whether the input still holds it.
    text: String,
    ids: Vec<ChipId>,
    /// The op id it went under, which names its faded bubble in the transcript
    /// ([`crate::net::Model::outbox`]) until its stored message comes, and is dropped if refused.
    shown: OpId,
    /// The request, to a chat; `None` to somebody of the org, whose messages
    /// [`crate::org::unsure`] knows again.
    req: Option<Req>,
    /// It went out as a second try ([`draft::Lost`]): its stored message may be there already. When
    /// the first try got no answer: the daemon may know its id from then on.
    again: Option<std::time::SystemTime>,
    /// Whether the session was working when the prompt went out: a `/` command sent then waits for
    /// that turn. Read at the send, not when the daemon answers, because by then the daemon has
    /// marked the session working for the command's own turn, and there is nothing to wait for.
    working: bool,
}

impl Composer {
    /// A composer with no session yet; `net` is the daemon link (`None`: nothing can be sent).
    pub fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let this = cx.weak_entity();
        subs.push(cx.intercept_keystrokes(move |ev, window, cx| {
            this.update(cx, |this, cx| this.intercept(ev, window, cx))
                .ok();
        }));
        let accounts = net.as_ref().map(|net| limits::Accounts::of(net, cx));
        if let Some(accounts) = &accounts {
            subs.push(cx.observe(accounts, |_, _, cx| cx.notify()));
        }
        if let Some(net) = &net {
            // The model changes on every event; only a change of the session's kind matters here.
            subs.push(cx.observe(net, |this, net, cx| {
                let up = matches!(net.read(cx).model.link, Link::Up(_));
                if up && !this.link_up {
                    this.asked = None;
                    this.ask_commands(cx);
                    this.ask_models(cx);
                }
                this.link_up = up;
                if this.target(cx) != this.last_target
                    || this.permission(cx) != this.last_permission
                    || this.xp(cx) != this.last_xp
                    || this.hint(cx) != this.placeholder
                {
                    cx.notify();
                }
            }));
            // The session's own `UserMessage` rows, which the transcript's subscription brings in.
            subs.push(
                cx.subscribe(net, |this, _, ev: &ClientEvent, cx| match &ev.0 {
                    Event::Changes {
                        scope: Scope::Session(sid),
                        rows,
                        ..
                    } => {
                        let h = this.history.entry(*sid).or_default();
                        let fresh = this.fresh.entry(*sid).or_default();
                        let mut changed = false;
                        for row in rows {
                            match row {
                                Row::Item(item) => {
                                    // A subagent's row, or a `/btw` side question: neither is a
                                    // prompt of this conversation.
                                    if item.parent.is_some() {
                                        continue;
                                    }
                                    h.item(item);
                                    changed |= fresh.item(item);
                                    let ours = item.kind == ItemKind::UserMessage;
                                    let draft = this.drafts.get_mut(*sid).filter(|_| ours);
                                    if let Some(draft) = draft {
                                        draft.came(item);
                                    }
                                }
                                Row::Tombstone { .. } => changed |= fresh.forget(),
                                _ => {}
                            }
                        }
                        // the placeholder says whether Esc takes the prompt back
                        if changed && this.session == Some(*sid) {
                            cx.notify();
                        }
                    }
                    Event::Reset {
                        scope: Scope::Session(sid),
                    } => {
                        if let Some(h) = this.history.get_mut(sid) {
                            h.reset();
                        }
                        this.fresh.remove(sid);
                    }
                    _ => {}
                }),
            );
        }
        Composer {
            net,
            session: None,
            focus: cx.focus_handle(),
            input: None,
            drafts: Drafts::default(),
            disk: disk::default_dir(),
            reload: true,
            placeholder: String::new(),
            say_hint: None,
            input_empty: true,
            pastes: 0,
            last_target: Target::NoSession,
            last_permission: None,
            last_xp: None,
            accounts,
            level_up: xp::LevelUp::default(),
            previews: Rc::default(),
            ctx: cx.new(crate::ui::ctx::Menu::new),
            btw: None,
            transcript: None,
            say: None,
            dictation: None,
            dictating: None,
            take_before: None,
            chord: false,
            commands: Vec::new(),
            asked: None,
            link_up: false,
            pick: 0,
            query: String::new(),
            menu_off: false,
            menu_shown: false,
            model_picker: None,
            history: HashMap::new(),
            browse: history::Browse::default(),
            esc_repeats: esc::Repeats::default(),
            esc_quiet: false,
            stop_arm: esc::Arm::default(),
            stop_timer: None,
            fresh: HashMap::new(),
            last_sent: HashMap::new(),
            #[cfg(test)]
            went: Vec::new(),
            suggestion: None,
            watches: Default::default(),
            pause: None,
            auto: HashMap::new(),
            _subs: subs,
        }
    }

    /// Points the composer at `sid` (`None`: no session). The text typed for the session it
    /// leaves is parked, and the new session's is put back.
    pub fn set_session(&mut self, sid: Option<Sid>, cx: &mut Context<Self>) {
        if self.session == sid {
            return;
        }
        self.disarm(cx);
        // While `reload` is pending the input still holds the text of a session already parked.
        if let (Some(old), Some(input), false) = (self.session, &self.input, self.reload) {
            let text = input.read(cx).value().to_string();
            self.keep(old, &text);
            self.drafts.park(old, text);
        }
        self.session = sid;
        self.suggestion = None;
        self.pause = None;
        if let Some(sid) = sid {
            let dir = self.disk.clone();
            self.auto
                .entry(sid)
                .or_insert_with(|| dir.is_some_and(|d| disk::auto(&d, sid)));
        }
        self.browse.end();
        self.reload = true;
        self.menu_off = false;
        cx.notify();
    }

    /// Attaches `data` as `name` to the selected session's draft, as if it had been pasted or
    /// dropped: a chip with a thumbnail when the bytes are a picture, uploaded at once with
    /// `Req::BlobPut`, then through the same states (uploading, ready, failed with a retry) until
    /// the prompt goes out. For a caller elsewhere in the app that made a file, such as a drawing
    /// board handing over a PNG:
    /// `composer.update(cx, |c, cx| c.add_attachment("diagram-1.png".into(), png, cx))`.
    ///
    /// Nothing happens while no session that takes prompts is selected (none, or a shell). A file
    /// the composer refuses (empty, over `femme_proto::rpc::MAX_BLOB_PUT`, a seventeenth) leaves its
    /// reason under the input, as a drop does. The name is kept unless the draft already holds it
    /// (`diagram-1 (2).png`). Focus does not move: focus the composer afterwards so that the user
    /// can type the message.
    pub fn add_attachment(&mut self, name: String, data: Vec<u8>, cx: &mut Context<Self>) {
        let Some(sid) = self.session.filter(|_| self.target(cx).takes_prompts()) else {
            return;
        };
        let refusal = self.attach(sid, name, data, cx);
        self.settle_notice(sid, refusal.into_iter().collect(), cx);
    }

    /// What the selected session is, as far as typing into it goes.
    fn target(&self, cx: &App) -> Target {
        if self.say.is_some() {
            return Target::Pair;
        }
        let agent = self
            .net
            .as_ref()
            .zip(self.session)
            .and_then(|(net, sid)| net.read(cx).model.sessions.get(&sid).map(|s| s.agent));
        Target::of(self.net.is_some(), agent)
    }

    /// The selected session's permission mode, when it is a Claude session whose mode is known.
    fn permission(&self, cx: &App) -> Option<String> {
        let (net, sid) = self.net.as_ref().zip(self.session)?;
        let session = net.read(cx).model.sessions.get(&sid)?;
        (session.agent == Agent::Claude)
            .then(|| session.permission.clone())
            .flatten()
    }

    /// What Esc sends now: `TakeBack` while the selected Claude session works and has shown
    /// nothing of a reply, `Interrupt` later in the turn, nothing when it does not work.
    fn esc_req(&self, cx: &App) -> Option<Req> {
        let sid = self.session?;
        let fresh = self.fresh.get(&sid).is_some_and(takeback::Fresh::is);
        let claude = self.target(cx) == Target::Agent(Agent::Claude);
        takeback::esc(sid, self.working(cx), claude, fresh)
    }

    /// The placeholder for the selected session: `message opus 5.5 · high` for a Claude one, and
    /// while Esc would take the prompt just sent back, that.
    fn hint(&self, cx: &App) -> String {
        if matches!(self.esc_req(cx), Some(Req::TakeBack { .. })) {
            return takeback::HINT.to_owned();
        }
        if let Some(hint) = self.say_hint.as_ref().filter(|_| self.say.is_some()) {
            return hint.clone();
        }
        let session = self
            .net
            .as_ref()
            .zip(self.session)
            .and_then(|(net, sid)| net.read(cx).model.sessions.get(&sid));
        self.target(cx).placeholder_with(
            session.and_then(|s| s.model.as_deref()),
            session.and_then(|s| s.effort.as_deref()),
        )
    }

    /// The limits of the accounts behind the selected chat; `None` for an engine that has none.
    fn limits(&self, cx: &App) -> Option<crate::accounts::limits::Limits> {
        let (net, sid) = self.net.as_ref().zip(self.session)?;
        let model = &net.read(cx).model;
        let s = model.sessions.get(&sid)?;
        let now = crate::accounts::clock::now();
        let accounts = self.accounts.as_ref()?.read(cx);
        accounts.limits(model.box_of(sid), s.agent, s.model.as_deref(), now)
    }

    /// The selected session's context window, when its agent reported one (Claude, Codex, and the
    /// ACP engines' `usage_update`).
    fn xp(&self, cx: &App) -> Option<Xp> {
        let (net, sid) = self.net.as_ref().zip(self.session)?;
        net.read(cx).model.sessions.get(&sid)?.context
    }

    /// Shift+Tab or a click on the pill: `Req::CyclePermission`, which steps the session to the next
    /// mode as Shift+Tab does in Claude. The new mode comes back on the session's row; a refusal is
    /// shown under the input. Nothing is sent unless the selected session is a Claude one.
    fn cycle_permission(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(net), Some(sid)) = (self.net.clone(), self.session) else {
            return false;
        };
        if self.target(cx) != Target::Agent(Agent::Claude) {
            return false;
        }
        let answer = request(&net, Req::CyclePermission { sid }, cx);
        cx.spawn(async move |this, cx| {
            if let Err(why) = answer.await {
                this.update(cx, |this, cx| {
                    this.notice(sid, format!("permission mode: {why}"), cx)
                })
                .ok();
            }
        })
        .detach();
        true
    }

    /// Shift+Tab with the keyboard in the input steps a Claude session's permission mode, menu open
    /// or not. It is caught before key bindings resolve: the input binds it to outdent and the root
    /// to the previous focus stop, and both would run before a key-down listener.
    /// The `/` menu's keys go the same way, for the same reason (the input binds Tab, Up, Down,
    /// Enter and Esc).
    fn intercept(&mut self, ev: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        let bare_esc = ev.keystroke.key == "escape" && !ev.keystroke.modifiers.modified();
        // Wherever the keyboard is: the press that closed a card elsewhere counts.
        let repeat = self.esc_repeats.key(bare_esc, Instant::now());
        if !bare_esc && self.stop_arm.armed(Instant::now()) {
            self.disarm(cx);
        }
        let here = self
            .input
            .as_ref()
            .is_some_and(|i| i.read(cx).focus_handle(cx).contains_focused(window, cx));
        if !here {
            return;
        }
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if self.dictation_key(k, cx) {
            cx.stop_propagation();
            return;
        }
        if k.key == "tab" && m.shift && !(m.control || m.alt || m.platform || m.function) {
            if self.cycle_permission(cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.model_picker.is_some() {
            self.picker_key(k, window, cx);
            return;
        }
        if !self.menu_key(k, window, cx) {
            if k.key == "tab" && !m.modified() && self.toggle_suggestion(cx) {
                cx.stop_propagation();
                return;
            }
            if bare_esc {
                self.esc_key(repeat, window, cx);
                return;
            }
            self.history_key(k, window, cx);
        }
    }

    /// The suggestion the line under the input shows now: the selected session's, while the input
    /// holds the very text it was asked about.
    fn shown_suggestion(&self, cx: &App) -> Option<&Suggestion> {
        let text = self.input.as_ref()?.read(cx).value();
        self.suggestion
            .as_ref()
            .filter(|s| Some(s.sid) == self.session && s.text == text.as_ref())
    }

    /// Tab with a suggestion on show (and the `/` menu closed): takes it for the next message, or
    /// gives it back when it was taken. False when none is shown: Tab goes on to the input.
    fn toggle_suggestion(&mut self, cx: &mut Context<Self>) -> bool {
        if self.shown_suggestion(cx).is_none() {
            return false;
        }
        if let Some(s) = &mut self.suggestion {
            s.accepted = !s.accepted;
        }
        cx.notify();
        true
    }

    /// Whether `sid` follows the router without asking.
    fn is_auto(&self, sid: Sid) -> bool {
        self.auto.get(&sid).copied().unwrap_or(false)
    }

    /// The suggestion line's `auto` control: the chat shown follows the router without asking, or
    /// stops. Kept on disk with the drafts; the suggestion on show is left as it is.
    fn toggle_auto(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.session else { return };
        let on = !self.is_auto(sid);
        self.auto.insert(sid, on);
        if let Some(dir) = &self.disk {
            if let Err(e) = disk::set_auto(dir, sid, on) {
                eprintln!("femme-desktop: router auto of {sid} not saved: {e}");
            }
        }
        crate::usage::switched(on, "router auto: on", "router auto: off", cx);
        cx.notify();
    }

    /// The line under the input with the router's suggestion: offered, a `tab` key and the
    /// daemon's words in the muted meta style; taken, a `✓` and what the message runs at, in the
    /// accent colour. At its right end the chat's `auto` switch, the line's only control.
    fn suggestion_line(&self, accepted: bool, hint: &suggest::Hint, cx: &mut Context<Self>) -> Div {
        let auto = self.session.is_some_and(|sid| self.is_auto(sid));
        let line = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .font_family(FONT_MONO)
            .text_size(META_SIZE);
        let line = if accepted {
            line.text_color(accent_text())
                .child(div().flex_none().child("✓"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(suggest::accepted_line(hint)),
                )
        } else {
            line.text_color(muted())
                .child(div().flex_none().px(px(4.)).bg(panel()).child("tab"))
                .child(div().flex_1().min_w_0().truncate().child(hint.line.clone()))
        };
        line.child(
            div()
                .id("c-router-auto")
                .flex_none()
                .px(px(4.))
                .cursor_pointer()
                .text_color(if auto { accent_text() } else { muted() })
                .hover(|s| s.text_color(neon()))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_auto(cx);
                }))
                .child(if auto { "auto on" } else { "auto off" }),
        )
    }

    /// Once typing has rested ([`suggest::PAUSE`]): asks the router about the draft, when it is a
    /// message worth asking about in a Claude chat. Gives the session and text asked about, and the
    /// answer to come.
    fn ask_hint(&mut self, cx: &mut Context<Self>) -> Option<Asked> {
        let (net, sid, input) = (self.net.clone()?, self.session?, self.input.clone()?);
        if self.target(cx) != Target::Agent(Agent::Claude) {
            return None;
        }
        let text = input.read(cx).value().to_string();
        if !suggest::worth_asking(&text) {
            return None;
        }
        let body = suggest::hint_body(sid, &text);
        let answer = board(&net, sid, "/api/router/hint", body, cx);
        Some((sid, text, answer))
    }

    /// The draft changed: the suggestion on show goes, and the router is asked again once typing
    /// rests. An empty draft asks nothing.
    fn suggest_later(&mut self, empty: bool, cx: &mut Context<Self>) {
        if self.suggestion.take().is_some() {
            cx.notify();
        }
        if empty {
            self.pause = None;
            return;
        }
        self.pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(suggest::PAUSE).await;
            let Ok(Some((sid, text, answer))) = this.update(cx, |this, cx| this.ask_hint(cx))
            else {
                return;
            };
            let hint = match answer.await {
                Ok(Resp::BoardApi { status, body }) => suggest::parse(status, &body),
                _ => None,
            };
            let Some(hint) = hint else { return };
            this.update(cx, |this, cx| {
                let still = this.session == Some(sid)
                    && this
                        .input
                        .as_ref()
                        .is_some_and(|i| i.read(cx).value() == text.as_str());
                if still {
                    this.suggestion = Some(Suggestion {
                        sid,
                        text,
                        hint,
                        accepted: suggest::arrives_taken(this.is_auto(sid)),
                    });
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// A key went down while the message box is dictated into: the recording is dropped. Esc is
    /// the way to say so; any other key means Ctrl+Alt was the start of a shortcut, not speech.
    /// Whether the key was Esc (taken).
    fn dictation_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        if !matches!(self.dictating, Some((_, _, false))) {
            return false;
        }
        if let Some(d) = self.dictation.clone() {
            d.update(cx, |d, cx| d.cancel(cx));
        }
        self.dictating = None;
        cx.notify();
        k.key == "escape" && !k.modifiers.modified()
    }

    /// Ctrl+Alt, held with nothing else, while dictation is on: the microphone is recorded for as
    /// long as they are held, and what was said is written at the caret when they are let go.
    fn on_modifiers(
        &mut self,
        ev: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::dictation::State;
        let m = ev.modifiers;
        let held = m.control && m.alt && !(m.shift || m.platform || m.function);
        if held == std::mem::replace(&mut self.chord, held) {
            return;
        }
        if !held {
            return self.let_go(window, cx);
        }
        if let (Some(d), Some(sid)) = (self.dictation.clone(), self.session) {
            match d.read(cx).state() {
                State::Off | State::Recording => {}
                State::Loading => {
                    let line = d.read(cx).not_yet();
                    self.notice(sid, line, cx);
                }
                State::Ready => match d.update(cx, |d, cx| d.record(cx)) {
                    Ok(()) => {
                        self.dictating = Some((sid, Instant::now(), false));
                        self.drafts.entry(sid).notice = None;
                        self.watch_hold(d, window, cx);
                        cx.notify();
                    }
                    Err(why) => self.notice(sid, format!("dictation: {why}"), cx),
                },
            }
        }
    }

    /// Ends the recording when Ctrl+Alt are up, or the window is left, and nobody said so: the
    /// change of the modifiers goes to what has the focus, and to no one in another window. The
    /// microphone must not stay on.
    fn watch_hold(
        &mut self,
        d: Entity<crate::dictation::Dictation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (take, active) = (self.dictating, window.is_window_active());
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let on = this.update_in(cx, |t, window, cx| {
                if t.dictating != take {
                    return false;
                }
                let m = window.modifiers();
                if m.control && m.alt && window.is_window_active() == active {
                    return true;
                }
                t.chord = false;
                t.let_go(window, cx);
                false
            });
            match on {
                Ok(true) => {}
                Ok(false) => return,
                // the message box itself is gone
                Err(_) => return d.update(cx, |d, cx| d.cancel(cx)),
            }
        })
        .detach();
    }

    /// Ctrl+Alt are let go: what was said is written, in the session the recording began in.
    fn let_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(d), Some((sid, since, false))) = (self.dictation.clone(), self.dictating) else {
            return;
        };
        if since.elapsed() < TAP {
            d.update(cx, |d, cx| d.cancel(cx));
            self.dictating = None;
            cx.notify();
            return;
        }
        let said = d.update(cx, |d, cx| d.finish(cx));
        let take = Some((sid, Instant::now(), true));
        self.dictating = take;
        let (written, next) = tokio::sync::oneshot::channel::<()>();
        let before = self.take_before.replace(next);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let said = said.await;
            if let Some(before) = before {
                before.await.ok();
            }
            this.update_in(cx, |this, window, cx| {
                // only this take is over: the next may be recorded or written by now
                if this.dictating == take {
                    this.dictating = None;
                }
                this.heard(sid, said, window, cx)
            })
            .ok();
            drop(written);
        })
        .detach();
    }

    /// What the speech model heard goes in at the caret of the session it was said in, or at the
    /// end of that session's draft when another one is on show by now.
    fn heard(
        &mut self,
        sid: Sid,
        said: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = match said {
            Ok(text) => text,
            Err(why) => return self.notice(sid, format!("dictation: {why}"), cx),
        };
        let here = self.session == Some(sid) && !self.reload;
        match self.input.clone().filter(|_| here) {
            _ if text.is_empty() => {}
            Some(input) => {
                input.update(cx, |i, cx| i.insert(format!("{text} "), window, cx));
                self.input_empty = false;
            }
            None => {
                let before = self.drafts.text(sid);
                let gap = match before.chars().last() {
                    Some(c) if !c.is_whitespace() => " ",
                    _ => "",
                };
                let whole = format!("{before}{gap}{text} ");
                self.keep(sid, &whole);
                self.drafts.park(sid, whole);
            }
        }
        cx.notify();
    }

    /// A bare Esc in the message box, ahead of its `Escape` action (the dictation, the picker and
    /// the `/` menu have had theirs): it ends history browsing, hides the suggestion line or lets
    /// the input method drop what it composes, and then does not interrupt; a held Esc does
    /// nothing ([`esc::owner`]).
    fn esc_key(&mut self, repeat: bool, window: &mut Window, cx: &mut Context<Self>) {
        let composing = self.input.clone().is_some_and(|input| {
            input.update(cx, |i, cx| i.marked_text_range(window, cx).is_some())
        });
        let open = esc::Open {
            browsing: self.browse.active(),
            suggestion: self.shown_suggestion(cx).is_some(),
            composing,
            ..esc::Open::default()
        };
        let owner = esc::owner(open, repeat);
        self.esc_quiet = owner != esc::Esc::Interrupt;
        match owner {
            esc::Esc::Browse => self.browse.end(),
            esc::Esc::Suggestion => {
                self.suggestion = None;
                cx.notify();
            }
            _ => {}
        }
    }

    /// Up on the input's first row brings back the previous prompt sent in the session, again for
    /// older ones; Down on its last row goes forward, and past the newest gives back the draft
    /// typed before. Elsewhere in a multi-line text the keys move the caret as usual. Esc ends it.
    fn history_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(input), Some(sid)) = (self.input.clone(), self.session) else {
            return;
        };
        if k.modifiers.modified() || !matches!(k.key.as_str(), "up" | "down") {
            return;
        }
        if !self.target(cx).takes_prompts() {
            return;
        }
        let (first, last) = caret_edges(input.read(cx));
        let list = self.history.get(&sid).map(|h| h.list()).unwrap_or_default();
        let text = match k.key.as_str() {
            "up" if first => {
                let current = input.read(cx).value().to_string();
                self.browse.up(&list, &current)
            }
            "down" if last && self.browse.active() => self.browse.down(&list),
            _ => None,
        };
        let Some(text) = text else { return };
        if let Some(sid) = self.session {
            self.touched(sid);
        }
        input.update(cx, |input, cx| {
            input.set_value(text.clone(), window, cx);
            let end = input.text().len();
            input.set_selected_range(end..end, cx);
        });
        // `set_value` sends no `Change`; a recalled `/command` does not open the menu.
        self.input_empty = text.is_empty();
        self.menu_off = true;
        cx.stop_propagation();
        cx.notify();
    }

    fn ensure_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        if let Some(input) = &self.input {
            return input.clone();
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(MIN_ROWS, MAX_ROWS)
                .submit_on_enter(true)
        });
        self._subs
            .push(cx.subscribe_in(&input, window, Self::on_input));
        // Focusing the composer (as the shell's focus cycle does) lands on its input.
        self._subs
            .push(cx.on_focus(&self.focus, window, |this, window, cx| {
                if let Some(input) = &this.input {
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
            }));
        // The shell may have focused the placeholder handle before there was an input.
        if self.focus.is_focused(window) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.input = Some(input.clone());
        input
    }

    /// Puts the session's draft text into the input after a switch, and the placeholder that says
    /// what the session is.
    fn sync_input(
        &mut self,
        input: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reload {
            self.reload = false;
            let mut text = self
                .session
                .map_or("", |sid| self.drafts.text(sid))
                .to_owned();
            // A fresh run: what was typed for the session before the app last closed.
            if text.is_empty() {
                if let (Some(sid), Some(dir)) = (self.session, &self.disk) {
                    text = disk::load(dir, sid).unwrap_or_default();
                }
            }
            // And what was attached: the files are on disk exactly while the draft has them, so
            // a draft with none here and some there is one from before the app closed. They go
            // up again as if pasted.
            if let (Some(sid), Some(dir)) = (self.session, self.disk.clone()) {
                if self.drafts.get(sid).is_none_or(|d| d.chips.is_empty()) {
                    for (name, data) in disk::load_files(&dir, sid) {
                        self.attach(sid, name, data, cx);
                    }
                }
            }
            self.input_empty = text.is_empty();
            input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                // Typing carries on after what was there, not before it.
                let end = input.text().len();
                input.set_selected_range(end..end, cx);
            });
        }
        let hint = self.hint(cx);
        if hint != self.placeholder {
            self.placeholder = hint.clone();
            input.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
    }

    fn on_input(
        &mut self,
        input: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // Shift-Enter has inserted its newline already.
            InputEvent::PressEnter {
                secondary,
                shift: false,
            } => {
                let text = input.read(cx).value().to_string();
                // `/btw` alone asks nothing: it opens the card, which has its own input.
                if text.trim() == "/btw" && self.open_btw(window, cx) {
                    return;
                }
                // `/mcp` is the terminal's panel, which `claude -p` does not have: FEMME's own.
                if text.trim() == "/mcp" && self.open_mcp(window, cx) {
                    return;
                }
                let how = slash::how_for(self.working(cx), *secondary, &text);
                self.send(how, window, cx);
                // `/btw <question>` typed here is asked as it is, and the card opens on it: its
                // answer lands there, not in the chat.
                if slash::runs_now(&text) {
                    if let Some(btw) = self.btw.clone() {
                        btw.update(cx, |btw, cx| btw.open(window, cx));
                    }
                }
            }
            InputEvent::Change => {
                self.menu_off = false;
                let typing = input.read(cx).value().starts_with('/');
                if typing || self.menu_shown {
                    cx.notify();
                }
                let empty = input.read(cx).text().len() == 0;
                if let Some(sid) = self.session {
                    self.keep(sid, &input.read(cx).value());
                    self.touched(sid);
                }
                self.suggest_later(empty, cx);
                let stale = self
                    .session
                    .and_then(|sid| self.drafts.get_mut(sid))
                    .is_some_and(|d| d.edited(empty));
                if stale || empty != self.input_empty {
                    self.input_empty = empty;
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// Gives the composer the btw card the shell mounts (in the right strip): `/btw` opens it.
    pub(crate) fn set_btw(&mut self, btw: Entity<crate::app::btw::Btw>, _: &mut Context<Self>) {
        self.btw = Some(btw);
    }

    /// Opens the btw card instead of sending: the input is cleared (a `/bt` being typed is not a
    /// question) and the card takes the keyboard. False when the shell mounted no card.
    fn open_btw(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(btw) = self.btw.clone() else {
            return false;
        };
        if let Some(input) = &self.input {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.input_empty = true;
        self.menu_off = true;
        if let Some(sid) = self.session {
            self.keep(sid, "");
        }
        btw.update(cx, |btw, cx| btw.open(window, cx));
        cx.notify();
        true
    }

    /// Gives the composer the transcript the shell mounts above it: `/mcp` opens its panel.
    pub(crate) fn set_dictation(&mut self, dictation: Entity<crate::dictation::Dictation>) {
        self.dictation = Some(dictation);
    }

    pub(crate) fn set_transcript(&mut self, transcript: Entity<crate::transcript::Transcript>) {
        self.transcript = Some(transcript);
    }

    /// Shows the chat's MCP servers instead of sending `/mcp` (Claude would only answer with one
    /// line): the input is cleared. False when the shell mounted no transcript, or the session is
    /// not a Claude chat.
    fn open_mcp(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(transcript) = self.transcript.clone() else {
            return false;
        };
        let claude = self
            .net
            .as_ref()
            .zip(self.session)
            .and_then(|(net, sid)| net.read(cx).model.sessions.get(&sid))
            .is_some_and(|s| s.agent == Agent::Claude);
        if !claude {
            return false;
        }
        if let Some(input) = &self.input {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.input_empty = true;
        self.menu_off = true;
        if let Some(sid) = self.session {
            self.keep(sid, "");
        }
        transcript.update(cx, |t, cx| t.mcp_toggle(cx));
        cx.notify();
        true
    }

    /// `Req::Commands` for the `/` menu, once per connection; when the list came back empty or
    /// failed, again on a later call, at most every [`COMMANDS_RETRY`]. A daemon that does not know
    /// the request leaves the list empty, and the menu never shows.
    fn ask_commands(&mut self, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else { return };
        if !matches!(net.read(cx).model.link, Link::Up(_)) {
            return;
        }
        let due = self
            .asked
            .is_none_or(|t| self.commands.is_empty() && t.elapsed() >= COMMANDS_RETRY);
        if !due {
            return;
        }
        self.asked = Some(Instant::now());
        let answer = request(&net, Req::Commands, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(Resp::Commands { names }) = answer.await {
                this.update(cx, |this, cx| {
                    this.commands = names;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// `GET /api/models` for the versions the `/model` rows name ([`slash::set_latest`]): asked
    /// on every connection and each time the picker opens. A daemon that does not know the path
    /// answers with an error, and the rows keep the built-in versions.
    fn ask_models(&mut self, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else { return };
        let req = Req::BoardApi {
            method: "GET".into(),
            path: "/api/models".into(),
            body: String::new(),
        };
        let answer = request(&net, req, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(Resp::BoardApi { status: 200, body }) = answer.await {
                if slash::set_latest(&body) {
                    this.update(cx, |_, cx| cx.notify()).ok();
                }
            }
        })
        .detach();
    }

    /// The `/` menu's rows for the input's text: none while it is closed, the session takes no
    /// prompts, or the text is not a command word being typed.
    fn menu(&self, cx: &App) -> Vec<String> {
        let Some(input) = self.input.as_ref().filter(|_| !self.menu_off) else {
            return Vec::new();
        };
        if !matches!(self.target(cx), Target::Agent(_)) {
            return Vec::new();
        }
        let text = input.read(cx).value();
        slash::matches(&text, &self.commands)
    }

    /// The agent of the chat on show (Claude when none).
    fn target_agent(&self, cx: &App) -> Agent {
        self.net
            .as_ref()
            .zip(self.session)
            .and_then(|(net, sid)| net.read(cx).model.sessions.get(&sid).map(|s| s.agent))
            .unwrap_or(Agent::Claude)
    }

    /// `/model` picked a model on another engine. A chat that ran a turn moves to it with its
    /// history (the daemon's `/model`: same chat, same folder, a line in the transcript says so);
    /// one that never ran (no prompt sent) is closed and a new one on that model opens in its
    /// folder, on its box.
    fn new_chat_for(&mut self, row: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(net), Some(sid)) = (self.net.clone(), self.session) else {
            return;
        };
        if let Some(input) = self.input.clone() {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.input_empty = true;
        self.keep(sid, "");
        // a chat ran when it has a prompt of its own: a fresh Claude chat reports its context
        // (the system prompt, ~60k) before any turn, so the context says nothing
        let prompted = self.history.get(&sid).is_some_and(|h| !h.list().is_empty());
        let (ran, cwd, on) = {
            let n = net.read(cx);
            let s = n.model.sessions.get(&sid);
            (
                s.is_none() || prompted,
                s.map(|s| s.cwd.clone()).unwrap_or_default(),
                n.model.box_of(sid),
            )
        };
        let shown = slash::label(row);
        let shown = shown.trim_start_matches("model ").to_owned();
        let local = on == crate::net::BoxId::Local;
        let req = match slash::engine_pick(row, ran, local, &cwd) {
            Some(slash::Pick::Fresh(req)) => req,
            Some(slash::Pick::Move(text)) => {
                let req = Req::Prompt {
                    sid,
                    text,
                    attachments: Vec::new(),
                    how: PromptHow::Queue,
                };
                let answer = request(&net, req, cx);
                cx.spawn_in(window, async move |this, cx| {
                    // mid-turn the daemon says to wait for the turn or interrupt it
                    if let Err(why) = answer.await {
                        this.update_in(cx, |this, _, cx| {
                            this.notice(sid, format!("{shown} did not take the chat: {why}"), cx)
                        })
                        .ok();
                    }
                })
                .detach();
                return;
            }
            Some(slash::Pick::LaptopOnly) => {
                let line = format!(
                    "{shown} runs on this laptop only: start a chat for it here (+) and pick it \
                     with /model."
                );
                self.notice(sid, line, cx);
                return;
            }
            None => return,
        };
        // inkling is served on the laptop only (the Local models switch): its chat opens there,
        // whichever box this one was on; with the laptop away the request fails and this one stays
        let on = if row == "model inkling" {
            crate::net::BoxId::Local
        } else {
            on
        };
        let made = net.update(cx, |n, cx| n.run_on(on, req, cx));
        // a Codex model: the new Codex chat is told which (`/model astra high`)
        let first = slash::after_fresh(row);
        cx.spawn(async move |_, cx| {
            if let Some(Resp::Session(new)) = made.await {
                net.update(cx, |n, cx| {
                    if let Some(text) = first {
                        let how = PromptHow::Queue;
                        let attachments = Vec::new();
                        let req = Req::Prompt {
                            sid: new,
                            text,
                            attachments,
                            how,
                        };
                        n.run_on(on, req, cx).detach();
                    }
                    n.set_current(Some(new), cx);
                    n.run(Req::SessionClose { sid }, cx).detach();
                });
            }
        })
        .detach();
    }

    /// Puts the picked command into the input, with a space for its arguments.
    fn complete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        // `/btw` takes its question in the card, not in the composer.
        if name == "btw" && self.open_btw(window, cx) {
            return;
        }
        if name == "mcp" && self.open_mcp(window, cx) {
            return;
        }
        if name == "model" {
            self.open_model_picker(window, cx);
            return;
        }
        let Some(input) = self.input.clone() else {
            return;
        };
        input.update(cx, |input, cx| {
            input.set_value(slash::complete(name), window, cx);
            let end = input.text().len();
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
        // `set_value` sends no `Change`: what an edit would do is done here.
        self.input_empty = false;
        if let Some(sid) = self.session {
            self.keep(sid, &slash::complete(name));
        }
        self.menu_off = false;
        if let Some(draft) = self.session.and_then(|sid| self.drafts.get_mut(sid)) {
            draft.notice = None;
        }
        // A model of another engine (or any model in a non-Claude chat): a chat that has not
        // run yet is swapped for a new one on it, one that has moves there with its history.
        if slash::is_whole(name) && slash::needs_new_chat(self.target_agent(cx), name) {
            self.new_chat_for(name, window, cx);
            cx.notify();
            return;
        }
        // `/model`'s list: a Claude model asks for its effort next, then both are sent; DeepSeek
        // (no effort) switches at once
        // a Codex model in a Codex chat, or a Gemini one in an Antigravity chat: one prompt,
        // `/model astra high`, switches both
        let whole = |row: &str| slash::is_codex(row) || slash::is_gemini(row);
        let send = match slash::model_and_effort(name) {
            Some(_) if whole(name) => Some((format!("/{name}"), None)),
            Some((model, effort)) => Some((model, Some(effort))),
            None => (name == "model deepseek" || whole(name)).then(|| (format!("/{name}"), None)),
        };
        if let Some((model, effort)) = send {
            input.update(cx, |input, cx| input.set_value(model, window, cx));
            self.send(PromptHow::Queue, window, cx);
            // ponytail: sent alongside, not after the model's answer; fine while both are
            // instant CLI commands, a switch off DeepSeek restarts claude and may miss it
            if let (Some(effort), Some(net), Some(sid)) = (effort, self.net.clone(), self.session) {
                let req = Req::Prompt {
                    sid,
                    text: effort,
                    attachments: Vec::new(),
                    how: PromptHow::Queue,
                };
                request(&net, req, cx).detach();
            }
        }
        cx.notify();
    }

    /// The `/` menu's keys, ahead of the input's bindings: Up/Down pick, Tab and Enter complete
    /// (Enter on a whole command name sends it as usual), Esc closes. With the menu closed every
    /// key goes on. Whether the key was the menu's.
    fn menu_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let rows = self.menu(cx);
        if rows.is_empty() {
            return false;
        }
        let pick = self.pick.min(rows.len() - 1);
        match k.key.as_str() {
            "down" => self.pick = (pick + 1).min(rows.len() - 1),
            "up" => self.pick = pick.saturating_sub(1),
            "escape" => self.menu_off = true,
            "tab" if !k.modifiers.modified() => self.complete(&rows[pick], window, cx),
            "enter" if !k.modifiers.shift => {
                let text = self.input.as_ref().map(|i| i.read(cx).value());
                if text.is_some_and(|t| slash::exact(&t, &self.commands)) {
                    return true;
                }
                self.complete(&rows[pick], window, cx);
            }
            _ => return false,
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    /// `/model` opens its picker over the input, on the chat's own model; the input is emptied.
    fn open_model_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.input.clone() {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.input_empty = true;
        if let Some(sid) = self.session {
            self.keep(sid, "");
        }
        // the daemon's nightly check may have moved a family since the app connected
        self.ask_models(cx);
        let on = self.chat_model(cx);
        self.model_picker = Some(model_pick::Picker::open(on));
        cx.notify();
    }

    /// The `/model` name the chat on show runs on, for the picker to mark.
    fn chat_model(&self, cx: &App) -> Option<&'static str> {
        let (net, sid) = self.net.as_ref().zip(self.session)?;
        let s = net.read(cx).model.sessions.get(&sid)?;
        model_pick::current(s.agent, s.model.as_deref())
    }

    /// The picker's keys while it is open: it takes them all, as a dialog does.
    fn picker_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.model_picker.as_mut() else {
            return;
        };
        let key = if k.modifiers.modified() {
            ""
        } else {
            k.key.as_str()
        };
        let done = p.key(key);
        self.picker_did(done, window, cx);
        cx.stop_propagation();
    }

    /// What a key or click on the picker comes to: a whole row is sent as the `/` menu's row was
    /// ([`Composer::complete`]: a switch, a move or a new chat).
    fn picker_did(&mut self, done: model_pick::Key, window: &mut Window, cx: &mut Context<Self>) {
        match done {
            model_pick::Key::Pick(row) => {
                self.model_picker = None;
                self.complete(&row, window, cx);
            }
            model_pick::Key::Close => self.model_picker = None,
            model_pick::Key::Moved | model_pick::Key::No => {}
        }
        cx.notify();
    }

    /// The `/model` picker above the input: the engines' models under their names, the chat's
    /// own marked, or the picked model's efforts.
    fn picker_view(
        &self,
        p: &model_pick::Picker,
        on: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // a row: the model or level, then what is said of it (`now`, a level's description)
        let item = |ix: usize, text: String, note: &str, cx: &mut Context<Self>| {
            let wide = p.model.is_some();
            menu_item(SharedString::from(format!("c-model-{ix}")))
                .when(ix == p.lit, |r| r.bg(accent()))
                .child(div().when(wide, |d| d.w(px(84.))).child(text))
                .when(!wide && !note.is_empty(), |r| r.child(div().flex_1()))
                .when(!note.is_empty(), |r| r.child(meta(note.to_owned())))
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.model_picker.as_mut().filter(|p| p.lit != ix) {
                        p.lit = ix;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let done = this
                        .model_picker
                        .as_mut()
                        .map_or(model_pick::Key::No, |p| p.choose(ix));
                    this.picker_did(done, window, cx);
                }))
                .into_any_element()
        };
        let head = |text: String| {
            div()
                .pt(px(6.))
                .pb(px(2.))
                .px(px(4.))
                .text_size(px(13.))
                .text_color(accent_text())
                .child(text)
                .into_any_element()
        };
        let mut rows = Vec::new();
        match p.model {
            Some(m) => {
                rows.push(head(format!(
                    "{} · how hard it thinks",
                    model_pick::shown(m)
                )));
                for (ix, e) in model_pick::efforts(m).iter().enumerate() {
                    let note = slash::effort_note(m, e);
                    rows.push(item(ix, (*e).to_owned(), note, cx));
                }
            }
            None => {
                let mut ix = 0;
                for (group, names) in model_pick::GROUPS {
                    rows.push(head((*group).to_owned()));
                    for n in *names {
                        let note = if on == Some(*n) { "now" } else { "" };
                        rows.push(item(ix, model_pick::shown(n), note, cx));
                        ix += 1;
                    }
                }
            }
        }
        let hint = if p.model.is_some() {
            "enter picks · left goes back · esc closes"
        } else {
            "enter picks · esc closes"
        };
        rows.push(
            div()
                .pt(px(4.))
                .px(px(4.))
                .child(meta(hint))
                .into_any_element(),
        );
        menu()
            .id("c-model-picker")
            .occlude()
            .w(px(if p.model.is_some() { 680. } else { 320. }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.model_picker = None;
                cx.notify();
            }))
            .children(rows)
    }

    /// The `/` menu above the input: one ruled list of `/name` rows, the picked one lit.
    fn menu_list(&self, rows: Vec<String>, cx: &mut Context<Self>) -> Div {
        ruled(div().flex().flex_col().bg(paper())).children(rows.into_iter().enumerate().map(
            |(ix, name)| {
                row(SharedString::from(format!("c-slash-{ix}")), ix == self.pick)
                    .min_h(px(26.))
                    .font_family(FONT_MONO)
                    .text_size(BODY_SIZE)
                    .child(div().truncate().child(format!("/{}", slash::label(&name))))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.complete(&name, window, cx)),
                    )
            },
        ))
    }

    /// Esc interrupts a working session, or takes the prompt back when nothing of a reply has
    /// shown yet; otherwise it is left for whoever else binds it.
    /// An Esc that ended something here ([`Composer::esc_key`]) goes no further than that.
    /// With background work running, the first Esc that would stop the turn only says what a stop
    /// ends ([`esc::Arm`]); a second within [`esc::CONFIRM`] stops.
    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.esc_quiet) {
            return cx.propagate();
        }
        if self.esc_req(cx).is_some() && !self.stop_arm.esc(&self.bg_tasks(cx), Instant::now()) {
            self.stop_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(esc::CONFIRM).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            }));
            return cx.notify();
        }
        self.stop_timer = None;
        if !self.interrupt(window, cx) {
            cx.propagate();
        }
    }

    /// The selected session's background tasks, as the daemon last listed them.
    fn bg_tasks(&self, cx: &App) -> Vec<femme_proto::state::BgTask> {
        self.net
            .as_ref()
            .zip(self.session)
            .and_then(|(net, sid)| net.read(cx).model.sessions.get(&sid))
            .map(|s| s.bg_tasks.clone())
            .unwrap_or_default()
    }

    /// The stop waiting for a second Esc is off, and its line goes.
    fn disarm(&mut self, cx: &mut Context<Self>) {
        self.stop_arm.clear();
        self.stop_timer = None;
        cx.notify();
    }

    /// The line under the input while a stop waits for its second Esc (and the turn still runs).
    fn stop_line(&self, cx: &App) -> Option<String> {
        if !self.stop_arm.armed(Instant::now()) || self.esc_req(cx).is_none() {
            return None;
        }
        esc::stops_too(&self.bg_tasks(cx)).map(|what| esc::arm_line(&what))
    }

    /// Whether the session on show is in a turn.
    fn working(&self, cx: &App) -> bool {
        self.net
            .as_ref()
            .zip(self.session)
            .and_then(|(net, sid)| net.read(cx).model.sessions.get(&sid))
            .is_some_and(|s| s.status == SessionStatus::Working)
    }

    /// Sends what Esc means now ([`Composer::esc_req`]); false when that is nothing. The daemon
    /// answers a `TakeBack` with the prompt's text, which goes back into the input, or with a
    /// plain `Ok` when it could only interrupt.
    fn interrupt(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (Some(net), Some(sid)) = (self.net.clone(), self.session) else {
            return false;
        };
        let Some(req) = self.esc_req(cx) else {
            return false;
        };
        let answer = request(&net, req, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| match answer {
                Ok(Resp::TakenBack { text }) => this.take_back(sid, &text, window, cx),
                Ok(_) => {}
                Err(why) => this.notice(sid, format!("interrupt failed: {why}"), cx),
            })
            .ok();
        })
        .detach();
        true
    }

    /// The daemon took `sid`'s prompt back (`taken`: its text): it returns to the input, caret at
    /// its end, with the chips it went out with when this composer sent it.
    fn take_back(&mut self, sid: Sid, taken: &str, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.last_sent.remove(&sid);
        let here = self.session == Some(sid) && !self.reload;
        let current = match (&self.input, here) {
            (Some(input), true) => input.read(cx).value().to_string(),
            _ => self.drafts.text(sid).to_owned(),
        };
        let sent = last.as_ref().map(|l| (l.body.as_str(), l.text.as_str()));
        let (text, mine) = takeback::restored(taken, sent, &current);
        let draft = self.drafts.entry(sid);
        draft.notice = None;
        match (last, mine) {
            (Some(last), true) => drop(draft.chips.splice(0..0, last.chips)),
            (Some(last), false) => {
                for chip in &last.chips {
                    self.previews.borrow_mut().forget(chip.id);
                }
            }
            (None, _) => {}
        }
        self.keep(sid, &text);
        self.keep_files(sid);
        match (&self.input, here) {
            (Some(input), true) => {
                input.update(cx, |input, cx| {
                    input.set_value(text.clone(), window, cx);
                    let end = input.text().len();
                    input.set_selected_range(end..end, cx);
                });
                // `set_value` sends no `Change`; a `/command` taken back does not open the menu.
                self.input_empty = text.is_empty();
                self.menu_off = true;
            }
            _ => self.drafts.park(sid, text),
        }
        cx.notify();
    }

    /// Puts `text` under what is in `sid`'s box, caret at its end: the user reads it and sends it.
    pub(crate) fn add_text(
        &mut self,
        sid: Sid,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.ensure_input(window, cx);
        if self.reload && self.session == Some(sid) {
            self.sync_input(&input, window, cx);
        }
        let here = self.session == Some(sid);
        let current = match here {
            true => input.read(cx).value().to_string(),
            false => self.drafts.text(sid).to_owned(),
        };
        let text = match current.trim_end() {
            "" => text.to_owned(),
            before => format!("{before}\n\n{text}"),
        };
        self.keep(sid, &text);
        if here {
            input.update(cx, |input, cx| {
                input.set_value(text.clone(), window, cx);
                let end = input.text().len();
                input.set_selected_range(end..end, cx);
            });
            // `set_value` sends no `Change`.
            self.input_empty = text.is_empty();
            self.menu_off = true;
        } else {
            self.drafts.park(sid, text);
        }
        cx.notify();
    }

    /// Sends the input's text and the ready chips as a prompt, `how` per [`slash::how_for`]: in a
    /// working session Enter steers, ctrl-Enter interrupts first, a `/command` queues. Nothing is
    /// cleared until the daemon has answered.
    fn send(&mut self, how: PromptHow, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(net), Some(input), Some(sid)) =
            (self.net.clone(), self.input.clone(), self.session)
        else {
            return;
        };
        let text = input.read(cx).value().to_string();
        // `/model` alone opens its picker, whether or not the `/` menu was up
        if text.trim() == "/model"
            && self.say.is_none()
            && self.drafts.get(sid).is_none_or(|d| d.chips.is_empty())
        {
            self.open_model_picker(window, cx);
            return;
        }
        let target = self.target(cx);
        let working = self.working(cx);
        let gate = match self.drafts.get(sid) {
            Some(draft) => draft.gate(&text, target),
            None => draft::Draft::default().gate(&text, target),
        };
        let Outgoing {
            text: body,
            attachments,
            ids,
        } = match gate {
            Ok(out) if self.say.is_some() => return self.send_said(sid, text, out, window, cx),
            Ok(out) => out,
            Err(block) => {
                if let Some(line) = block.notice() {
                    self.notice(sid, line, cx);
                }
                return;
            }
        };
        self.browse.end();
        self.history.entry(sid).or_default().sent(&text);
        // A suggestion taken with Tab sets the effort for this message only. A message that joins
        // a running turn cannot change its effort: the suggestion just goes.
        let took = self
            .suggestion
            .take()
            .filter(|s| s.sid == sid && s.text == text && s.accepted && !working)
            .map(|s| s.hint);
        self.pause = None;
        // A typed `/compact` sends no status the CLI would report; mark it so the transcript can
        // show the bar (the first non-working session row clears it).
        if body.trim() == "/compact" {
            if let Some(net) = &self.net {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                net.update(cx, |net, cx| {
                    net.model.mark_compacting(sid, now);
                    cx.notify();
                });
            }
        }
        let draft = self.drafts.entry(sid);
        let again = draft.goes(&text, &ids);
        let lost = draft.found(again, &attachments);
        // The transcript shows the prompt now, faded, until the daemon's stored copy arrives.
        let files = attachments.iter().map(|a| a.name.clone()).collect();
        let new = Req::Prompt {
            sid,
            text: body.clone(),
            attachments,
            how,
        };
        let took = took.filter(|_| lost.is_none());
        let again = lost.as_ref().map(|l| l.at);
        let (shown, req) = lost.map_or_else(|| (OpId::new(), new), |l| (l.op, l.req));
        net.update(cx, |net, cx| {
            cx.notify();
            net.model
                .outbox
                .push(sid, shown, body.clone(), files, Instant::now())
        });
        let answer = match took {
            Some(hint) => self.send_suggested(&net, sid, shown, req.clone(), hint, cx),
            None => request_as(&net, shown, req.clone(), cx),
        };
        let pending = Pending {
            sid,
            body,
            text,
            ids,
            shown,
            req: Some(req),
            again,
            working,
        };
        #[cfg(test)]
        self.went.push(pending.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = answer.await;
            this.update_in(cx, |this, window, cx| {
                this.prompt_answered(pending, result, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Sends `req` (the prompt under `shown`) with the suggestion `hint` taken: `/effort` to its
    /// effort first, then the prompt, then `/effort` back to the chat's own (all queued), one
    /// after the other's answer so they reach the agent in that order. The router hears that its
    /// suggestion was used once the prompt is in. The answer is the prompt's own.
    fn send_suggested(
        &mut self,
        net: &Entity<Net>,
        sid: Sid,
        shown: OpId,
        req: Req,
        hint: suggest::Hint,
        cx: &mut Context<Self>,
    ) -> Task<Result<Resp, String>> {
        let current = net
            .read(cx)
            .model
            .sessions
            .get(&sid)
            .and_then(|s| s.effort.clone());
        let plan = suggest::plan(hint.effort.as_deref(), current.as_deref());
        let queued = move |text: String| Req::Prompt {
            sid,
            text,
            attachments: Vec::new(),
            how: PromptHow::Queue,
        };
        let first = plan.before.map(|cmd| request(net, queued(cmd), cx));
        let net = net.clone();
        cx.spawn(async move |this, cx| {
            let switched = match first {
                Some(first) => first.await.is_ok(),
                None => false,
            };
            let sent = this
                .update(cx, |_, cx| request_as(&net, shown, req, cx))
                .map_err(|e| e.to_string())?
                .await;
            this.update(cx, |_, cx| {
                if let (true, Some(back)) = (switched, plan.after) {
                    request(&net, queued(back), cx).detach();
                }
                if sent.is_ok() {
                    let body = suggest::took_body(&hint.id);
                    board(&net, sid, "/api/router/took", body, cx).detach();
                }
            })
            .ok();
            sent
        })
    }

    fn prompt_answered(
        &mut self,
        pending: Pending,
        result: Result<Resp, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut result = result.map_err(unsure::plain);
        let unanswered = matches!(&result, Err(why) if why == UNANSWERED);
        // A `/` command is the agent's business: the daemon stores no message for it.
        let slash = pending.text.trim_start().starts_with('/');
        if result.is_err() || slash || pending.again.is_some() {
            if let Some(net) = &self.net {
                let held = net.update(cx, |net, cx| {
                    let held = net.model.outbox.forget(pending.sid, pending.shown);
                    if held {
                        cx.notify();
                    }
                    held
                });
                // its stored message is there: only the answer got lost
                if unanswered && !held && pending.req.is_some() {
                    result = Ok(Resp::Ok);
                }
            }
        }
        if let (Err(_), true, Some(req)) = (&result, unanswered, pending.req.clone()) {
            self.look_for(pending.clone(), req, window, cx);
        }
        let Pending {
            sid,
            body,
            text,
            ids,
            shown: _,
            req: _,
            again: _,
            working,
        } = pending;
        let Some(draft) = self.drafts.get_mut(sid) else {
            return;
        };
        draft.sending = false;
        match result {
            // The text stays, and what went wrong is shown under it. An upload the daemon has
            // dropped since goes up again, so the next send has it.
            Err(why) => {
                let dropped = why.contains(UPLOAD_GONE);
                draft.notice = Some(why);
                let again: Vec<ChipId> = if dropped {
                    ids.into_iter().filter(|id| draft.expire(*id)).collect()
                } else {
                    Vec::new()
                };
                for id in again {
                    self.upload(sid, id, cx);
                }
            }
            Ok(_) => {
                (draft.tried, draft.same) = (None, None);
                draft.notice = slash::queued_notice(working, &text);
                let gone = draft.sent(&ids);
                let parked = draft.text == text;
                if parked {
                    draft.text.clear();
                }
                // Kept until the next prompt goes: Esc may take this one back, chips and all.
                let last = LastSent {
                    body,
                    text: text.clone(),
                    chips: gone,
                };
                if let Some(old) = self.last_sent.insert(sid, last) {
                    for chip in &old.chips {
                        self.previews.borrow_mut().forget(chip.id);
                    }
                }
                // Not on show: the copy on disk goes here, or it is back in the input on return.
                if parked && (self.session != Some(sid) || self.reload) {
                    self.keep(sid, "");
                }
                // Only what was sent goes: text typed while the prompt was on its way stays.
                if let (true, Some(input)) = (self.session == Some(sid), &self.input) {
                    if input.read(cx).value() == text {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                        self.input_empty = true;
                        self.keep(sid, "");
                    }
                }
                self.drafts.prune(sid);
            }
        }
        // sent, or not: the files on disk are those the draft still has
        self.keep_files(sid);
        cx.notify();
    }

    /// No answer came to `pending`, which went out as `req`: it is kept for a second try, and its
    /// box is cleared if its stored message still comes.
    fn look_for(
        &mut self,
        pending: Pending,
        req: Req,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.drafts.get_mut(pending.sid) else {
            return;
        };
        let (came, comes) = tokio::sync::oneshot::channel();
        let op = pending.shown;
        let at = pending.again.unwrap_or_else(std::time::SystemTime::now);
        draft.lost = Some(draft::Lost { op, req, at, came });
        cx.spawn_in(window, async move |this, cx| {
            if comes.await.is_ok() {
                this.update_in(cx, |this, window, cx| {
                    this.prompt_answered(pending, Ok(Resp::Ok), window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// The words in `sid`'s input were changed: they are a message of their own now, also when they
    /// end up as they were.
    fn touched(&mut self, sid: Sid) {
        if let Some(draft) = self.drafts.get_mut(sid) {
            (draft.tried, draft.same) = (None, None);
        }
    }

    /// Keeps `text` for `sid` on disk (see [`disk`]), so it is back after a quit. A draft that
    /// cannot be written is only lost on quit: not worth a notice under the input.
    fn keep(&self, sid: Sid, text: &str) {
        if let Some(dir) = &self.disk {
            if let Err(e) = disk::save(dir, sid, text) {
                eprintln!("femme-desktop: draft of {sid} not saved: {e}");
            }
        }
    }

    /// Keeps the files attached to `sid`'s draft on disk, and only those (see [`disk`]): called
    /// whenever the draft's chips change, so they are back after a quit and gone once sent.
    fn keep_files(&self, sid: Sid) {
        let Some(dir) = &self.disk else { return };
        let chips = self.drafts.get(sid).map_or(&[][..], |d| &d.chips[..]);
        let files: Vec<(&str, &[u8])> = chips
            .iter()
            .map(|c| (c.name.as_str(), c.data.as_slice()))
            .collect();
        if let Err(e) = disk::save_files(dir, sid, &files) {
            eprintln!("femme-desktop: attachments of {sid}'s draft not saved: {e}");
        }
    }

    /// Shows `line` under the input of `sid`'s draft.
    fn notice(&mut self, sid: Sid, line: String, cx: &mut Context<Self>) {
        self.drafts.entry(sid).notice = Some(line);
        cx.notify();
    }

    /// A pasted clipboard: pictures and copied files become chips; plain text is left to the
    /// input (the answer says whether the paste was taken).
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let Some(sid) = self.session.filter(|_| self.target(cx).takes_prompts()) else {
            return false;
        };
        let mut refusals = Vec::new();
        let mut taken = false;
        for entry in &item.entries {
            match entry {
                ClipboardEntry::Image(image) => {
                    self.pastes += 1;
                    let name = sniff::paste_name(self.pastes, image.format);
                    refusals.extend(self.attach(sid, name, image.bytes.clone(), cx));
                    taken = true;
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    self.add_paths(sid, paths.paths().to_vec(), cx);
                    taken = true;
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if taken {
            self.settle_notice(sid, refusals, cx);
        }
        taken
    }

    /// Reads `paths` off the UI thread and attaches each to `sid`'s draft.
    fn add_paths(&mut self, sid: Sid, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    paths.iter().map(|p| files::load(p)).collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                let mut refusals = Vec::new();
                for file in loaded {
                    match file {
                        Ok((name, data)) => refusals.extend(this.attach(sid, name, data, cx)),
                        Err(refusal) => refusals.push(refusal.to_string()),
                    }
                }
                this.settle_notice(sid, refusals, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The `+` button: the platform's file picker.
    fn pick(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.session else { return };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let line = match picked.await {
                Ok(Ok(Some(paths))) => {
                    this.update(cx, |this, cx| this.add_paths(sid, paths, cx))
                        .ok();
                    return;
                }
                // Cancelled.
                Ok(Ok(None)) | Err(_) => return,
                // Linux without a file chooser portal says so here.
                Ok(Err(why)) => picker_notice(&why.to_string()),
            };
            this.update(cx, |this, cx| this.notice(sid, line, cx)).ok();
        })
        .detach();
    }

    /// Adds a chip to `sid`'s draft and starts its upload; the refusal's line when it is not taken.
    fn attach(
        &mut self,
        sid: Sid,
        name: String,
        data: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let id = self.drafts.new_id();
        match self.drafts.entry(sid).add(id, &name, data).map(|_| ()) {
            Ok(()) => {
                self.keep_files(sid);
                self.upload(sid, id, cx);
                None
            }
            Err(refusal) => Some(refusal.to_string()),
        }
    }

    /// Shows what a batch of attachments refused, in one line, under `sid`'s input; with nothing
    /// refused it takes the old line down, as any edit does.
    fn settle_notice(&mut self, sid: Sid, refusals: Vec<String>, cx: &mut Context<Self>) {
        self.drafts.entry(sid).notice = join_notices(refusals);
        cx.notify();
    }

    /// `Req::BlobPut` for the chip; the reply moves it to `Ready` or `Failed`.
    fn upload(&mut self, sid: Sid, id: ChipId, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else { return };
        let Some(chip) = self.drafts.get(sid).and_then(|d| d.chip(id)) else {
            return;
        };
        let put = Req::BlobPut {
            name: chip.name.clone(),
            data: chip.data.to_vec(),
        };
        let answer = match self.say {
            Some(_) => say::upload(&net, put, cx),
            None => request(&net, put, cx),
        };
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            this.update(cx, |this, cx| {
                // A reply for a chip that is gone (removed, sent) finds nothing and changes nothing.
                if let Some(draft) = this.drafts.get_mut(sid) {
                    match result {
                        Ok(Resp::BlobHash(hash)) => draft.uploaded(id, hash),
                        Ok(_) => draft.failed(id, "the daemon answered something else".into()),
                        Err(why) => draft.failed(id, why),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn retry_chip(&mut self, id: ChipId, cx: &mut Context<Self>) {
        let Some(sid) = self.session else { return };
        if self.drafts.get_mut(sid).is_some_and(|d| d.retry(id)) {
            self.upload(sid, id, cx);
            cx.notify();
        }
    }

    fn remove_chip(&mut self, id: ChipId, cx: &mut Context<Self>) {
        let Some(sid) = self.session else { return };
        if let Some(chip) = self.drafts.get_mut(sid).and_then(|d| d.remove(id)) {
            self.previews.borrow_mut().forget(chip.id);
            self.drafts.prune(sid);
            self.keep_files(sid);
            cx.notify();
        }
    }
}

/// Whether the input's caret is on its first and on its last row, wrapped rows counted once the
/// input has been laid out.
fn caret_edges(input: &TextareaState) -> (bool, bool) {
    let text = input.value();
    let cursor = input.cursor();
    let map = input.display_map();
    let rows = map.display_row_count();
    if rows == 0 {
        return history::edges(&text, cursor);
    }
    let (line, col) = history::line_col(&text, cursor);
    let row = map
        .buffer_pos_to_display_pos(gpui_component::input::BufferPoint::new(line, col))
        .row;
    (row == 0, row + 1 >= rows)
}

/// [`request`] under the op id `op` (a prompt's, which its stored message keeps).
fn request_as(
    net: &Entity<Net>,
    op: OpId,
    req: Req,
    cx: &mut Context<Composer>,
) -> Task<Result<Resp, String>> {
    let (client, rt) = {
        let net = net.read(cx);
        (net.client_for_req(&req), net.rt())
    };
    let sent = rt.spawn(async move { client.request_as(op, req).await });
    cx.spawn(async move |_, _| match sent.await {
        Ok(Ok(resp)) => Ok(resp),
        Ok(Err(why)) => Err(unsure::refused(&why)),
        Err(why) => Err(why.to_string()),
    })
}

/// Runs `req` on the daemon link. Unlike `Net::run` the error is this request's own: `Net::error`
/// is one slot, which the next request that succeeds clears.
fn request(net: &Entity<Net>, req: Req, cx: &mut Context<Composer>) -> Task<Result<Resp, String>> {
    let (client, rt) = {
        let net = net.read(cx);
        (net.client_for_req(&req), net.rt())
    };
    let sent = rt.spawn(async move { client.request(req).await });
    cx.spawn(async move |_, _| match sent.await {
        Ok(Ok(resp)) => Ok(resp),
        Ok(Err(why)) => Err(unsure::refused(&why)),
        Err(why) => Err(why.to_string()),
    })
}

/// A `POST` of `body` to the web API at `path` on the daemon that holds `sid` (`Req::BoardApi`).
/// For the router's paths, which an older daemon does not know: the caller reads a failure as
/// nothing, and `Net::error` is left alone.
fn board(
    net: &Entity<Net>,
    sid: Sid,
    path: &str,
    body: String,
    cx: &mut Context<Composer>,
) -> Task<Result<Resp, String>> {
    let req = Req::BoardApi {
        method: "POST".into(),
        path: path.into(),
        body,
    };
    net.update(cx, |n, cx| {
        let on = n.model.box_of(sid);
        n.try_run_on(on, req, cx)
    })
}

/// The card's colour while files are dragged over it: paper with a fifth of neon pink in it.
/// Opaque on purpose, a see-through fill lets the desk's dots show and goes muddy.
fn drop_fill() -> Rgba {
    let mix = |paper: f32, neon: f32| paper * 0.8 + neon * 0.2;
    Rgba {
        r: mix(paper().r, neon().r),
        g: mix(paper().g, neon().g),
        b: mix(paper().b, neon().b),
        a: 1.,
    }
}

/// A button that cannot be pressed now: [`button`]'s box in panel grey with a muted label, and no
/// hover (gpui takes one hover style per element, and `button` has set its own).
fn disabled_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    ruled(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(34.))
            .px(px(10.))
            .font_family(FONT_PIXEL)
            .text_size(BTN_SIZE)
            .line_height(relative(1.))
            .bg(panel())
            .text_color(muted())
            .cursor_default(),
    )
    .child(label)
}

impl Focusable for Composer {
    /// The input once it exists, else the placeholder handle (focusing that moves to the input).
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.input {
            Some(input) => input.read(cx).focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = self.ensure_input(window, cx);
        let target = self.target(cx);
        self.sync_input(&input, window, cx);
        self.last_target = target;

        let takes = target.takes_prompts();
        let text = input.read(cx).value();
        let query = slash::query(&text);
        if takes && query.is_some() {
            // ponytail: retried from render rather than a timer: it only matters once `/` is typed.
            self.ask_commands(cx);
        }
        let query = query.unwrap_or_default();
        if query != self.query {
            self.query = query.to_owned();
            self.pick = 0;
        }
        let menu = self.menu(cx);
        self.pick = self.pick.min(menu.len().saturating_sub(1));
        self.menu_shown = !menu.is_empty();
        let menu = (!menu.is_empty()).then(|| self.menu_list(menu, cx));
        let on = self.chat_model(cx);
        // the picker floats over the transcript, its foot just above the card
        let picker = self.model_picker.clone().filter(|_| takes).map(|p| {
            deferred(
                div()
                    .absolute()
                    .bottom_full()
                    .mb(px(6.))
                    .left_0()
                    .child(self.picker_view(&p, on, cx)),
            )
        });

        let watches = self.watches(window, cx);
        let draft = self.session.and_then(|sid| self.drafts.get(sid));
        let chips = draft.map_or(&[][..], |d| &d.chips[..]);
        let notice = self.stop_line(cx).or_else(|| draft.and_then(|d| d.line()));
        let suggestion = self
            .shown_suggestion(cx)
            .filter(|_| takes)
            .map(|s| (s.accepted, s.hint.clone()))
            .map(|(accepted, hint)| self.suggestion_line(accepted, &hint, cx));
        let sending = draft.is_some_and(|d| d.sending);
        let can_send = takes && !sending && (!self.input_empty || !chips.is_empty());

        let attach = if takes {
            button("c-attach", "+").on_click(cx.listener(|this, _, _, cx| this.pick(cx)))
        } else {
            disabled_button("c-attach", "+")
        };
        let send = if can_send {
            // the button is a plain Enter: it steers a working session, like the terminal's Enter
            button_dark("c-send", "send").on_click(cx.listener(|this, _, window, cx| {
                let text = this
                    .input
                    .as_ref()
                    .map(|i| i.read(cx).value().to_string())
                    .unwrap_or_default();
                let how = slash::how_for(this.working(cx), false, &text);
                this.send(how, window, cx);
            }))
        } else {
            disabled_button("c-send", "send")
        };

        let permission = self.permission(cx);
        self.last_permission = permission.clone();
        // A 10 px colour square above `+`: the mode's name is its tooltip, a click steps the mode.
        let square = permission.map(|mode| {
            let look = permission::look(&mode);
            let tip = look.tip.clone();
            // One id per mode: gpui keeps a tooltip by id, and the old mode's must not outlive
            // the click that changed it.
            ruled(div().size(px(10.)).bg(look.color))
                .id(SharedString::from(format!("c-permission-{mode}")))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("{tip} (shift-tab)")).build(window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cycle_permission(cx);
                }))
        });
        let attach = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(5.))
            .children(square)
            .child(attach);
        // The context XP bar above `send`, the square's twin on the right.
        let ctx = self.xp(cx);
        self.last_xp = ctx;
        let ring = self
            .level_up
            .step(self.session, ctx.map(|c| xp::level(&c)), Instant::now());
        let send = div()
            .flex()
            .flex_col()
            .items_stretch()
            .gap(px(5.))
            .children(ctx.map(|c| xp::bar(c, ring)))
            .child(send);

        let this = cx.entity().downgrade();
        let field = Textarea::new(&input)
            .appearance(false)
            .bordered(false)
            .disabled(!takes)
            .text_size(BODY_SIZE)
            .on_paste(move |item, _, cx| {
                this.update(cx, |this, cx| this.paste(item, cx))
                    .unwrap_or(false)
            });

        let dictating = self
            .dictating
            .filter(|(sid, _, _)| self.session == Some(*sid))
            .map(|(_, since, writing)| (since, writing));
        let mut card = ruled(
            div()
                .id("composer-card")
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(8.))
                .bg(paper()),
        );
        card.style().box_shadow = Some(theme::hard_shadow());
        let card = card
            .when(takes, |card| {
                card.drag_over::<ExternalPaths>(|style, _, _, _| {
                    style.border_color(neon()).bg(drop_fill())
                })
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    if let Some(sid) = this.session {
                        this.add_paths(sid, paths.paths().to_vec(), cx);
                    }
                }))
            })
            .when_some(picker, |card, picker| card.relative().child(picker))
            .children(watches)
            .when_some(dictating, |card, (since, writing)| {
                card.border_color(neon())
                    .child(dictation_strip(since, writing, window))
            })
            .when(!chips.is_empty(), |card| {
                card.child(chips::row(chips, &self.previews, window.scale_factor(), cx))
            })
            .when_some(menu, |card, menu| card.child(menu))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .child(attach)
                    .child(div().flex_1().min_w_0().child(field))
                    .children(self.limits(cx).and_then(limits::view))
                    .child(send),
            )
            .when_some(notice, |card, line| {
                card.child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(META_SIZE)
                        .text_color(bad())
                        .child(line),
                )
            })
            .when_some(suggestion, |card, line| card.child(line));

        // No padding on the root: the shell's gutter is the room round the card, so that its border
        // lines up with the panes above it (the 3px hard shadow falls into that gutter).
        div()
            .id("composer")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_escape))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .w_full()
            .flex_none()
            .child(card)
            .child(self.ctx.clone())
    }
}

/// While the message box is dictated into: a small sound wave in neon over the input, and
/// nothing else. `writing`: the recording is over and the speech model is turning it into text,
/// so the wave lies almost flat.
fn dictation_strip(since: Instant, writing: bool, window: &mut Window) -> Div {
    /// The bars of the wave.
    const BARS: usize = 24;
    /// The tallest a bar gets, in px.
    const TALL: f32 = 22.;
    let t = since.elapsed().as_secs_f32();
    window.request_animation_frame();
    // ponytail: the wave is drawn from the clock, not from the microphone's level; read the level
    // from pw-record's file if it should follow the voice.
    let bars = (0..BARS).map(|i| {
        let i = i as f32;
        let level = if writing {
            0.12 + 0.1 * (t * 9. - i * 0.6).sin().max(0.)
        } else {
            (t * 7. + i * 0.9).sin().abs() * (0.55 + 0.45 * (t * 2.3 + i * 0.5).sin())
        };
        div()
            .w(px(4.))
            .h(px(3. + (TALL - 3.) * level.clamp(0., 1.)))
            .bg(neon())
    });
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .h(px(TALL))
        .children(bars)
}
