//! The title bar's `+`: the one place a chat starts. Its menu has two sections. `new chat` lists the
//! models (`claude`, `deepseek`, `inkling 2 mini (uncensored)`, `antigravity`, `subq savant`, `any
//! opengateway model…`) and `claude in a folder…`; `previous chat` has `open a past chat…`. A model
//! then asks, while `femmed local` is connected, the box: `femme` or `this laptop`. Inkling is served on the laptop only, so it goes
//! there without asking and is dimmed while that daemon is down. `open a past chat…` asks the box the
//! same way, then lists that machine's Claude Code conversations and pi sessions (deepseek, inkling)
//! no FEMME chat holds: picking one opens it as a chat, a Claude one as a copy while a terminal
//! still has it open. `claude in a folder…` opens the projects picker (a Claude chat in the folder picked).
//!
//! While it is open Up/Down move the highlight, Enter picks and Esc closes, wherever the keyboard is
//! (the femme menu's way: the focus never moves, so the composer keeps its caret); a press outside
//! closes it.

use std::time::{SystemTime, UNIX_EPOCH};

use femme_proto::rpc::{Conversation, GatewayModel, Req, Resp};
use femme_proto::state::{Agent, Mode};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    anchored, deferred, div, point, px, AnyElement, Context, Div, InteractiveElement as _,
    IntoElement, KeystrokeEvent, MouseDownEvent, ParentElement as _, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window,
};

use super::{AddProject, Sidebar};
use crate::net::BoxId;
use crate::session;
use crate::theme::accent;
use crate::ui::{brand_tile, menu, menu_item, menu_item_off, meta, Brand};

/// A model the menu starts a chat on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pick {
    Claude,
    Deepseek,
    Inkling,
    /// Google's Antigravity CLI (`agy`), driven over ACP: a headless chat on its default model.
    Antigravity,
    /// Subquadratic's SubQ Savant, through opencode (`opencode acp`).
    Subq,
    /// Not one model: any chat model OpenGateway serves, picked from a list ([`Step::Models`]).
    Gateway,
    /// Not a model: a past chat on that box (a Claude Code conversation or a pi session), picked
    /// from a list.
    Existing,
}

impl Pick {
    const ALL: [Pick; 7] = [
        Pick::Claude,
        Pick::Deepseek,
        Pick::Inkling,
        Pick::Antigravity,
        Pick::Subq,
        Pick::Gateway,
        Pick::Existing,
    ];

    fn label(self) -> &'static str {
        match self {
            Pick::Claude => "claude",
            Pick::Deepseek => "deepseek",
            Pick::Inkling => "inkling 2 mini (uncensored)",
            Pick::Antigravity => "antigravity",
            Pick::Subq => "subq savant",
            Pick::Gateway => "any opengateway model…",
            Pick::Existing => "open a past chat…",
        }
    }

    /// The session-making request, in the daemon's home directory; `None` for `Existing`, whose
    /// request is made from the conversation picked ([`resume`]), and for `Gateway`, whose
    /// request is made from the model picked.
    fn req(self) -> Option<Req> {
        match self {
            Pick::Claude => Some(session::new_claude("")),
            Pick::Deepseek => Some(session::new_deepseek("")),
            Pick::Inkling => Some(session::new_inkling("")),
            Pick::Antigravity => Some(session::new_antigravity("")),
            Pick::Subq => Some(session::new_subq("")),
            Pick::Gateway | Pick::Existing => None,
        }
    }

    /// What going on with `p` on box `on` does: start the chat, or list that box's conversations.
    fn on(self, on: BoxId) -> Act {
        match self {
            Pick::Existing => Act::List(on),
            Pick::Gateway => Act::Models(on),
            p => Act::Start(p, on),
        }
    }
}

/// A past chat of the list: a Claude Code conversation, or a pi session (`pi`: a deepseek or
/// inkling chat).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Past {
    conv: Conversation,
    pi: bool,
}

/// The chat that takes past chat `p` over: headless, in its folder, going on from it on its own
/// agent (pi keeps the model the session last ran on). A Claude one is a copy (`fork`) while a
/// terminal has it open, so the two never write one transcript; a pi one is never open.
fn resume(p: &Past) -> Req {
    let c = &p.conv;
    Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: c.cwd.clone(),
        agent: if p.pi { Agent::Pi } else { Agent::Claude },
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: Some(c.uuid.clone()),
        fork: !p.pi && c.open,
    }
}

/// The list from the two answers, Claude's and pi's, newest first: what either gave, so an older
/// daemon that knows no pi request still lists its Claude conversations; the failure only when
/// both failed (Claude's reason, the one an older daemon gives for the older request too).
fn merge(
    claude: Result<Vec<Conversation>, String>,
    pi: Result<Vec<Conversation>, String>,
) -> Convs {
    let tag = |v: Vec<Conversation>, pi: bool| v.into_iter().map(move |conv| Past { conv, pi });
    let mut v: Vec<Past> = match (claude, pi) {
        (Err(e), Err(_)) => return Convs::Failed(e),
        (c, p) => tag(c.unwrap_or_default(), false)
            .chain(tag(p.unwrap_or_default(), true))
            .collect(),
    };
    v.sort_by_key(|p| std::cmp::Reverse(p.conv.modified));
    Convs::Got(v)
}

/// What a list request's answer holds, or why it holds none.
fn convs_of(answer: Result<Resp, String>) -> Result<Vec<Conversation>, String> {
    match answer? {
        Resp::Conversations(v) | Resp::PiConversations(v) => Ok(v),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// How long ago `then` was, from `now` (both ms since the epoch): `3 m`, `2 h`, `4 d`; `now` under
/// a minute (and for a clock that runs behind the other machine's).
fn age(then: i64, now: i64) -> String {
    let m = (now - then) / 60_000;
    match m {
        ..=0 => "now".to_owned(),
        1..60 => format!("{m} m"),
        60..1440 => format!("{} h", m / 60),
        _ => format!("{} d", m / 1440),
    }
}

/// Milliseconds since the epoch, now.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `dir` with its home part as `~`, where the path shows it: `/home/<user>`, `/Users/<user>`,
/// `/root`. The box's home is not known here, so another layout stays whole.
fn short_dir(dir: &str) -> String {
    let rest = |p: &str| -> Option<usize> {
        let tail = dir.strip_prefix(p)?;
        let user = tail.split('/').next()?;
        (!user.is_empty()).then(|| p.len() + user.len())
    };
    let cut = rest("/home/")
        .or_else(|| rest("/Users/"))
        .or_else(|| (dir == "/root" || dir.starts_with("/root/")).then_some(5));
    match cut {
        Some(n) => format!("~{}", &dir[n..]),
        None => dir.to_owned(),
    }
}

/// Project folders seen by name, lowercased segment -> the project's name in the list. A chat
/// opened inside one groups under it; one opened in a shared folder is grouped by its title.
const KNOWN_PROJECTS: &[(&str, &str)] = &[
    ("femme", "femme"),
    ("femme-work", "femme"),
    ("femme-updates", "femme"),
    ("exposure", "exposure"),
    ("exposure-anket", "exposure"),
    ("anket", "exposure"),
    ("academy", "winter academy"),
    ("academy-adhoc", "winter academy"),
    ("platform", "platform"),
    ("havers", "platform"),
    ("genus", "genus"),
    ("instinct", "instinct"),
    ("imecebot", "instinct"),
    ("ps2-rea", "ps2 rea"),
    ("rea", "ps2 rea"),
    ("fastlm", "fastlm"),
    ("aws", "aws"),
    ("tinkertech", "tinkertech"),
];

/// Folders that name no project on their own: a chat opened in one is grouped by its title.
const SHARED: &[&str] = &[
    "home",
    "darkwarro",
    "documents",
    "web_apps",
    "web-apps",
    "twitter",
    "desktop",
    "repos",
    "repo",
    "projects",
    "src",
    "var",
    "opt",
    "users",
    "root",
    "claude",
    ".claude",
];

/// A cwd segment, lowercased, with a version/hex suffix cut (`exposure.5b13…`, `ps2-rea-2`).
fn segment(seg: &str) -> String {
    let s = seg.to_lowercase();
    let s = s.split('.').next().unwrap_or("");
    s.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-')
        .to_string()
}

/// The project a past chat belongs to: a known project folder in its path, else the deepest real
/// folder, else a known project named in its title, else `other`.
fn project_of(cwd: &str, title: &str) -> String {
    if cwd.starts_with("/tmp") {
        return "scratch".to_owned();
    }
    let mut segs: Vec<String> = cwd
        .split('/')
        .filter(|s| !s.is_empty())
        .map(segment)
        .collect();
    // The folder right under `home`/`Users` is the user's own name: it names no project.
    if segs.len() > 1 && matches!(segs[0].as_str(), "home" | "users") {
        segs.remove(1);
    }
    for s in segs.iter().rev() {
        if let Some((_, name)) = KNOWN_PROJECTS.iter().find(|(k, _)| k == s) {
            return (*name).to_owned();
        }
    }
    if let Some(s) = segs.iter().rev().find(|s| !SHARED.contains(&s.as_str())) {
        return s.clone();
    }
    project_in_title(title).unwrap_or_else(|| "other".to_owned())
}

/// A known project named (as a whole word) in `title`, the longest such name winning.
fn project_in_title(title: &str) -> Option<String> {
    let t = title.to_lowercase();
    KNOWN_PROJECTS
        .iter()
        .filter(|(k, _)| {
            t.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|w| w == *k)
        })
        .max_by_key(|(k, _)| k.len())
        .map(|(_, name)| (*name).to_owned())
}

/// The one character a keystroke types, or `None` for a named key (`down`, `enter`, `escape`) or an
/// app chord (ctrl/alt/cmd). Shift and layout are already in it.
fn typed_char(ks: &gpui::Keystroke) -> Option<char> {
    let m = ks.modifiers;
    if m.control || m.alt || m.platform {
        return None;
    }
    if ks.key == "space" {
        return Some(' ');
    }
    let text = ks.key_char.as_deref().unwrap_or(&ks.key);
    let mut it = text.chars();
    let c = it.next()?;
    it.next().is_none().then_some(c)
}

/// What the list step has: the request is out, the answer, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Convs {
    Looking,
    /// Newest first ([`merge`]).
    Got(Vec<Past>),
    Failed(String),
}

/// What the models step has: the request is out, the answer, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Models {
    Looking,
    /// The usable ones first, as the daemon sent them.
    Got(Vec<GatewayModel>),
    Failed(String),
}

/// The rows of the models step: the models the key may call under one heading, the rest of the
/// catalogue (dimmed, not pickable) under another. Only models whose id (`maker/model`) contains
/// `query` (case-insensitive) are kept. A row's `conv` is the model's place in [`Models::Got`].
fn model_rows(models: &Models, query: &str) -> Vec<ConvRow> {
    let say = |t: String| {
        vec![ConvRow {
            title: t,
            meta: String::new(),
            pick: false,
            conv: None,
            header: false,
        }]
    };
    let v = match models {
        Models::Looking => return say("looking…".to_owned()),
        Models::Failed(e) => return say(e.clone()),
        Models::Got(v) if v.is_empty() => return say("OpenGateway lists no models".to_owned()),
        Models::Got(v) => v,
    };
    let q = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for (usable, heading) in [(true, "on your plan"), (false, "not on your plan")] {
        let of: Vec<(usize, &GatewayModel)> = v
            .iter()
            .enumerate()
            .filter(|(_, m)| m.usable == usable && m.id.to_lowercase().contains(&q))
            .collect();
        if of.is_empty() {
            continue;
        }
        rows.push(ConvRow {
            title: heading.to_owned(),
            meta: of.len().to_string(),
            pick: false,
            conv: None,
            header: true,
        });
        for (ix, m) in of {
            let (maker, name) = m.id.split_once('/').unwrap_or(("", &m.id));
            rows.push(ConvRow {
                title: name.to_owned(),
                meta: maker.to_owned(),
                pick: usable,
                conv: Some(ix),
                header: false,
            });
        }
    }
    if rows.is_empty() {
        return say(format!("no models match “{query}”"));
    }
    rows
}

/// A row of the list step: a project heading, a chat (its title and the dimmer line under it), or a
/// note that only says something (`looking…`, no match, the error).
#[derive(Clone, Debug, PartialEq, Eq)]
struct ConvRow {
    title: String,
    meta: String,
    /// A chat that can be picked; false for a heading or a note.
    pick: bool,
    /// The chat's place in [`Convs::Got`], for picking it; `None` for a heading or a note.
    conv: Option<usize>,
    /// A project heading, drawn apart from its chats.
    header: bool,
}

/// The rows of the list step: the chats grouped by project, projects and the chats within them
/// newest first, a heading per project. Only chats whose project or title contains `query`
/// (case-insensitive) are kept; an empty `query` keeps all. Ages are counted from `now`.
fn conv_rows(convs: &Convs, now: i64, query: &str) -> Vec<ConvRow> {
    let say = |t: String| {
        vec![ConvRow {
            title: t,
            meta: String::new(),
            pick: false,
            conv: None,
            header: false,
        }]
    };
    match convs {
        Convs::Looking => say("looking…".to_owned()),
        Convs::Failed(e) => say(e.clone()),
        Convs::Got(v) if v.is_empty() => say("no past chats here".to_owned()),
        Convs::Got(v) => {
            let q = query.trim().to_lowercase();
            // `v` is newest first, so a project enters the list on its newest chat and keeps that
            // order; its chats are pushed in the same order, newest first.
            let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
            for (ix, p) in v.iter().enumerate() {
                let proj = project_of(&p.conv.cwd, &p.conv.title);
                if !q.is_empty()
                    && !proj.to_lowercase().contains(&q)
                    && !p.conv.title.to_lowercase().contains(&q)
                {
                    continue;
                }
                match groups.iter().position(|(g, _)| *g == proj) {
                    Some(at) => groups[at].1.push(ix),
                    None => groups.push((proj, vec![ix])),
                }
            }
            if groups.is_empty() {
                return say(if q.is_empty() {
                    "no past chats here".to_owned()
                } else {
                    format!("no chats match “{query}”")
                });
            }
            let mut rows = Vec::new();
            for (proj, xs) in groups {
                rows.push(ConvRow {
                    title: proj,
                    meta: xs.len().to_string(),
                    pick: false,
                    conv: None,
                    header: true,
                });
                for ix in xs {
                    let p = &v[ix];
                    let c = &p.conv;
                    // The folder last: a long one is cut, never the age or the notes.
                    let note = if p.pi {
                        " · pi"
                    } else if c.open {
                        " · in a terminal · opens a copy"
                    } else {
                        ""
                    };
                    let meta = format!("{}{note} · {}", age(c.modified, now), short_dir(&c.cwd));
                    rows.push(ConvRow {
                        title: if c.title.trim().is_empty() {
                            "untitled".to_owned()
                        } else {
                            c.title.clone()
                        },
                        meta,
                        pick: true,
                        conv: Some(ix),
                        header: false,
                    });
                }
            }
            rows
        }
    }
}

/// Which question the menu asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Model,
    Place(Pick),
    /// The conversations of that box.
    List(BoxId),
    /// OpenGateway's models, as that box's daemon lists them.
    Models(BoxId),
}

/// What picking a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    /// Ask where `Pick` runs.
    Ask(Pick),
    /// Start the chat on that box.
    Start(Pick, BoxId),
    /// List that box's past chats.
    List(BoxId),
    /// List OpenGateway's models, asked of that box.
    Models(BoxId),
    /// The projects picker.
    Project,
}

/// One row: its words, what it does, and why it cannot (`Some`: dimmed, inert, the reason after).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    /// The section heading drawn above this row (`new chat`, `previous chat`), on a section's first row.
    head: Option<&'static str>,
    label: &'static str,
    act: Act,
    off: Option<&'static str>,
}

/// What picking `p` leads to with the box (`remote`) and this laptop (`local`) connected or not:
/// the second question only when both could run it, else straight to the one that can.
fn after(p: Pick, remote: bool, local: bool) -> (Act, Option<&'static str>) {
    match (p, remote, local) {
        (Pick::Inkling, _, true) => (p.on(BoxId::Local), None),
        (Pick::Inkling, _, false) => (p.on(BoxId::Local), Some("needs this laptop")),
        (_, true, true) => (Act::Ask(p), None),
        (_, false, true) => (p.on(BoxId::Local), None),
        (_, true, false) => (p.on(BoxId::Remote), None),
        (_, false, false) => (p.on(BoxId::Remote), Some("offline")),
    }
}

/// The rows of `step` (none for the list, whose rows are [`conv_rows`]).
pub(super) fn entries(step: Step, remote: bool, local: bool) -> Vec<Entry> {
    match step {
        Step::Model => {
            let model = |p: Pick| {
                let (act, off) = after(p, remote, local);
                Entry {
                    head: None,
                    label: p.label(),
                    act,
                    off,
                }
            };
            let mut v: Vec<Entry> = Pick::ALL
                .into_iter()
                .filter(|p| *p != Pick::Existing)
                .map(model)
                .collect();
            v[0].head = Some("new chat");
            v.push(Entry {
                head: None,
                label: "claude in a folder…",
                act: Act::Project,
                off: None,
            });
            v.push(Entry {
                head: Some("previous chat"),
                ..model(Pick::Existing)
            });
            v
        }
        Step::Place(p) => [
            ("femme", BoxId::Remote, remote),
            ("this laptop", BoxId::Local, local),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (label, on, up))| Entry {
            head: (i == 0).then_some("run on"),
            label,
            act: p.on(on),
            off: (!up).then_some("offline"),
        })
        .collect(),
        Step::List(_) | Step::Models(_) => Vec::new(),
    }
}

/// The row the arrows light next from `lit`, going down (or up) and wrapping round, over the rows
/// that can be picked (`on`); with nothing lit the first (last) of them.
fn next_lit(lit: Option<usize>, down: bool, on: &[bool]) -> Option<usize> {
    let n = on.len();
    let from = lit.unwrap_or(if down { n - 1 } else { 0 });
    (1..=n)
        .map(|d| {
            if down {
                (from + d) % n
            } else {
                (from + n * 2 - d) % n
            }
        })
        .find(|&i| on[i])
}

/// The open menu.
pub(super) struct NewMenu {
    step: Step,
    /// The highlighted row, by the pointer or the arrows.
    lit: Option<usize>,
    /// The window it opened in: another window's keys are not its business.
    window: gpui::AnyWindowHandle,
    /// The list step's conversations.
    convs: Convs,
    /// The models step's models.
    models: Models,
    /// The list step's search: keeps only chats whose project or title contains it.
    query: String,
    /// The list step's scroller, so the arrows keep the lit row in view.
    scroll: ScrollHandle,
}

impl NewMenu {
    /// The rows of a step that is a list (past chats, models), ages counted from `now`; `None`
    /// for a step of fixed rows.
    fn list_rows(&self, now: i64) -> Option<Vec<ConvRow>> {
        match self.step {
            Step::List(_) => Some(conv_rows(&self.convs, now, &self.query)),
            Step::Models(_) => Some(model_rows(&self.models, &self.query)),
            _ => None,
        }
    }
}

impl Sidebar {
    /// The `+` was clicked: the menu opens on its first question.
    pub(super) fn open_new(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.new_menu = Some(NewMenu {
            step: Step::Model,
            lit: None,
            window: window.window_handle(),
            convs: Convs::Looking,
            models: Models::Looking,
            query: String::new(),
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    /// Closes the `+` menu; false when it was not open.
    pub(super) fn close_new(&mut self, cx: &mut Context<Self>) -> bool {
        if self.new_menu.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn new_entries(&self, step: Step) -> Vec<Entry> {
        entries(step, self.can_create(), self.can_create_local())
    }

    /// Which rows of the open menu can be picked, in order.
    fn new_pickable(&self) -> Vec<bool> {
        let Some(m) = &self.new_menu else {
            return Vec::new();
        };
        match m.list_rows(0) {
            Some(rows) => rows.iter().map(|r| r.pick).collect(),
            None => self
                .new_entries(m.step)
                .iter()
                .map(|e| e.off.is_none())
                .collect(),
        }
    }

    /// Asks box `on`'s daemon which models OpenGateway serves; the answer fills the models step
    /// if it is still open. A daemon older than the request says so, as the list's one line.
    fn list_models(&mut self, on: BoxId, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else { return };
        let answer = net.update(cx, |n, cx| n.try_run_on(on, Req::GatewayModels, cx));
        cx.spawn(async move |this, cx| {
            let got = match answer.await {
                Ok(Resp::GatewayModels(v)) => Models::Got(v),
                Ok(other) => Models::Failed(format!("unexpected answer {other:?}")),
                Err(e) => Models::Failed(e),
            };
            this.update(cx, |this, cx| {
                let Some(m) = this
                    .new_menu
                    .as_mut()
                    .filter(|m| m.step == Step::Models(on))
                else {
                    return;
                };
                m.models = got;
                m.lit = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks box `on` for its Claude conversations and pi sessions, both at once; the answers fill
    /// the list step if it is still open.
    fn list_convs(&mut self, on: BoxId, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else { return };
        let (claude, pi) = net.update(cx, |n, cx| {
            (
                // The daemon's cap: enough past chats that searching by project finds the old ones
                // too (it sends CONVERSATIONS_MAX, 200, at most).
                n.try_run_on(on, Req::Conversations { limit: 200 }, cx),
                n.try_run_on(on, Req::PiConversations { limit: 200 }, cx),
            )
        });
        cx.spawn(async move |this, cx| {
            let claude = convs_of(claude.await);
            let pi = convs_of(pi.await);
            this.update(cx, |this, cx| {
                // ponytail: an answer from a list closed and opened again on the same box while
                // it was out fills the new one; it is the same box's list, so harmless.
                let Some(m) = this.new_menu.as_mut().filter(|m| m.step == Step::List(on)) else {
                    return;
                };
                m.convs = merge(claude, pi);
                m.lit = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs row `ix` of the open menu; a dimmed row does nothing.
    fn pick_new(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(step) = self.new_menu.as_ref().map(|m| m.step) else {
            return;
        };
        if let Step::Models(on) = step {
            let req = self.new_menu.as_ref().and_then(|m| {
                let row = model_rows(&m.models, &m.query).into_iter().nth(ix)?;
                match (&m.models, row.conv.filter(|_| row.pick)) {
                    (Models::Got(v), Some(at)) => v.get(at).map(|g| session::new_gateway(&g.id)),
                    _ => None,
                }
            });
            if let Some(req) = req {
                self.close_new(cx);
                self.start(on, req, cx);
            }
            return;
        }
        if let Step::List(on) = step {
            let req = self.new_menu.as_ref().and_then(|m| {
                let at = conv_rows(&m.convs, 0, &m.query)
                    .get(ix)
                    .and_then(|r| r.conv)?;
                match &m.convs {
                    Convs::Got(v) => v.get(at).map(resume),
                    _ => None,
                }
            });
            if let Some(req) = req {
                self.close_new(cx);
                self.start(on, req, cx);
            }
            return;
        }
        let Some(e) = self
            .new_entries(step)
            .into_iter()
            .nth(ix)
            .filter(|e| e.off.is_none())
        else {
            return;
        };
        match e.act {
            Act::Ask(p) => {
                if let Some(m) = &mut self.new_menu {
                    m.step = Step::Place(p);
                    m.lit = None;
                }
                cx.notify();
            }
            Act::Start(p, on) => {
                self.close_new(cx);
                if let Some(req) = p.req() {
                    self.start(on, req, cx);
                }
            }
            Act::List(on) => {
                if let Some(m) = &mut self.new_menu {
                    m.step = Step::List(on);
                    m.lit = None;
                    m.convs = Convs::Looking;
                    m.query.clear();
                }
                self.list_convs(on, cx);
                cx.notify();
            }
            Act::Models(on) => {
                if let Some(m) = &mut self.new_menu {
                    m.step = Step::Models(on);
                    m.lit = None;
                    m.models = Models::Looking;
                    m.query.clear();
                }
                self.list_models(on, cx);
                cx.notify();
            }
            Act::Project => {
                self.close_new(cx);
                cx.emit(AddProject);
            }
        }
    }

    /// Every key down in the app while the menu is open: Up/Down move the highlight, Enter picks it,
    /// Esc closes. Anything else goes where it was going.
    pub(super) fn new_key(&mut self, ev: &KeystrokeEvent, window: &Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let Some((lit, at, list)) = self.new_menu.as_ref().map(|m| {
            let list = matches!(m.step, Step::List(_) | Step::Models(_));
            (m.lit, m.window, list)
        }) else {
            return;
        };
        if at != window.window_handle() {
            return;
        }
        // In a list (past chats, models), typing filters it and Backspace edits the filter. Those
        // keys would otherwise fall through to the composer behind the menu.
        if list {
            if k.key == "backspace" {
                if let Some(m) = self.new_menu.as_mut() {
                    if m.query.pop().is_some() {
                        m.lit = None;
                    }
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if let Some(c) = typed_char(k) {
                if let Some(m) = self.new_menu.as_mut() {
                    if m.query.chars().count() < 40 {
                        m.query.push(c);
                        m.lit = None;
                    }
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
        if k.modifiers.modified() {
            return;
        }
        match k.key.as_str() {
            "escape" => {
                self.close_new(cx);
            }
            key @ ("down" | "up") => {
                let on = self.new_pickable();
                if let Some(m) = &mut self.new_menu {
                    m.lit = next_lit(lit, key == "down", &on).or(lit);
                    if let (true, Some(ix)) = (list, m.lit) {
                        m.scroll.scroll_to_item(ix);
                    }
                }
                cx.notify();
            }
            "enter" => match lit {
                Some(ix) => self.pick_new(ix, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Row `ix` of the open menu, empty: lit by the pointer or the arrows, picked by a click;
    /// muted and inert when `off`.
    fn new_row(&self, ix: usize, off: bool, lit: bool, cx: &Context<Self>) -> Stateful<Div> {
        let id = SharedString::from(format!("sb-new-{ix}"));
        (if off {
            menu_item_off(id)
        } else {
            menu_item(id)
        })
        .when(lit && !off, |r| r.bg(accent()))
        .on_mouse_move(cx.listener(move |this, _, _, cx| {
            if let Some(m) = this.new_menu.as_mut().filter(|_| !off) {
                if m.lit != Some(ix) {
                    m.lit = Some(ix);
                    cx.notify();
                }
            }
        }))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.pick_new(ix, cx);
        }))
    }

    /// The menu under the `+`, when it is open: a sheet over the window takes the presses outside
    /// it (they close it), so nothing behind reacts to them.
    pub(super) fn new_menu_view(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let m = self.new_menu.as_ref()?;
        let (body, width) = match m.list_rows(now_ms()) {
            Some(listed) => {
                let rows = listed
                    .into_iter()
                    .enumerate()
                    .map(|(ix, r)| {
                        if r.header {
                            // A project heading: not a row, not pickable.
                            return div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .pt(px(10.))
                                .pb(px(2.))
                                .child(div().text_size(px(13.)).text_color(accent()).child(r.title))
                                .child(meta(r.meta))
                                .into_any_element();
                        }
                        let row = self.new_row(ix, !r.pick, m.lit == Some(ix), cx);
                        // A model: its maker's tile, its name, the maker; dimmed when the key
                        // may not call it.
                        if let (Models::Got(v), Step::Models(_), Some(at)) =
                            (&m.models, m.step, r.conv)
                        {
                            let id = v.get(at).map_or("", |g| g.id.as_str());
                            let model = format!("opengateway/{id}");
                            return row
                                .gap(px(8.))
                                .child(brand_tile(Brand::of(Agent::Pi, Some(&model))))
                                .child(div().flex_1().min_w_0().truncate().child(r.title))
                                .child(meta(r.meta))
                                .into_any_element();
                        }
                        if !r.pick {
                            // A note (`looking…`, no match, the error): wraps rather than cut off.
                            return row
                                .h_auto()
                                .min_h(px(28.))
                                .py(px(4.))
                                .child(r.title)
                                .into_any_element();
                        }
                        row.h(px(44.))
                            .flex_col()
                            .items_start()
                            .justify_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .w_full()
                                    .line_height(px(20.))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(r.title),
                            )
                            .child(meta(r.meta).w_full().line_height(px(16.)))
                            .into_any_element()
                    })
                    .collect::<Vec<AnyElement>>();
                // The filter line stays put above the scroller, so the scroller's children are
                // exactly the rows and `scroll_to_item`'s index still means a row.
                let search = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .py(px(4.))
                    .child(meta("⌕"))
                    .child(meta(if !m.query.is_empty() {
                        m.query.clone()
                    } else if matches!(m.step, Step::Models(_)) {
                        "type to filter by maker or model".to_owned()
                    } else {
                        "type to filter by project or title".to_owned()
                    }));
                let list = div()
                    .id("sb-new-list")
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .track_scroll(&m.scroll)
                    .children(rows);
                (
                    vec![div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(search)
                        .child(list)
                        .into_any_element()],
                    px(440.),
                )
            }
            None => {
                let rows = self
                    .new_entries(m.step)
                    .into_iter()
                    .enumerate()
                    .flat_map(|(ix, e)| {
                        let head = e.head.map(|h| {
                            div()
                                .pt(px(if ix == 0 { 2. } else { 10. }))
                                .pb(px(2.))
                                .px(px(4.))
                                .text_size(px(13.))
                                .text_color(accent())
                                .child(h)
                                .into_any_element()
                        });
                        let row = self
                            .new_row(ix, e.off.is_some(), m.lit == Some(ix), cx)
                            .child(e.label)
                            .when_some(e.off, |r, why| r.child(div().flex_1()).child(meta(why)))
                            .into_any_element();
                        head.into_iter().chain([row])
                    })
                    .collect();
                (rows, px(340.))
            }
        };
        let screen = window.viewport_size();
        let sheet = div()
            .w(screen.width)
            .h(screen.height)
            .block_mouse_except_scroll();
        Some(
            div()
                .absolute()
                .top(px(26.))
                .left(px(4.))
                .child(deferred(
                    anchored().position(point(px(0.), px(0.))).child(sheet),
                ))
                .child(deferred(
                    menu()
                        .id("sb-new-menu")
                        .occlude()
                        .w(width)
                        .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                            this.close_new(cx);
                        }))
                        .children(body),
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::state::Agent;

    fn say(
        step: Step,
        remote: bool,
        local: bool,
    ) -> Vec<(&'static str, Act, Option<&'static str>)> {
        entries(step, remote, local)
            .into_iter()
            .map(|e| (e.label, e.act, e.off))
            .collect()
    }

    #[test]
    fn the_box_is_asked_only_when_this_laptop_is_connected() {
        use Act::*;
        use BoxId::*;
        let inkling = "inkling 2 mini (uncensored)";
        assert_eq!(
            say(Step::Model, true, false),
            [
                ("claude", Start(Pick::Claude, Remote), None),
                ("deepseek", Start(Pick::Deepseek, Remote), None),
                (
                    inkling,
                    Start(Pick::Inkling, Local),
                    Some("needs this laptop")
                ),
                ("antigravity", Start(Pick::Antigravity, Remote), None),
                ("subq savant", Start(Pick::Subq, Remote), None),
                ("any opengateway model…", Models(Remote), None),
                ("claude in a folder…", Project, None),
                ("open a past chat…", List(Remote), None),
            ]
        );
        assert_eq!(
            say(Step::Model, true, true),
            [
                ("claude", Ask(Pick::Claude), None),
                ("deepseek", Ask(Pick::Deepseek), None),
                (inkling, Start(Pick::Inkling, Local), None),
                ("antigravity", Ask(Pick::Antigravity), None),
                ("subq savant", Ask(Pick::Subq), None),
                ("any opengateway model…", Ask(Pick::Gateway), None),
                ("claude in a folder…", Project, None),
                ("open a past chat…", Ask(Pick::Existing), None),
            ]
        );
        // The box down: the laptop runs it; both down: nothing can.
        assert_eq!(
            say(Step::Model, false, true)[0].1,
            Start(Pick::Claude, Local)
        );
        assert_eq!(say(Step::Model, false, false)[1].2, Some("offline"));
        assert_eq!(
            say(Step::Place(Pick::Deepseek), true, true),
            [
                ("femme", Start(Pick::Deepseek, Remote), None),
                ("this laptop", Start(Pick::Deepseek, Local), None),
            ]
        );
    }

    #[test]
    fn the_menu_has_a_new_chat_and_a_previous_chat_section() {
        let heads: Vec<(Option<&str>, &str)> = entries(Step::Model, true, true)
            .into_iter()
            .filter(|e| e.head.is_some())
            .map(|e| (e.head, e.label))
            .collect();
        assert_eq!(
            heads,
            [
                (Some("new chat"), "claude"),
                (Some("previous chat"), "open a past chat…")
            ]
        );
    }

    #[test]
    fn the_arrows_step_over_the_rows_that_cannot_be_picked() {
        let on = [true, true, false, true];
        assert_eq!(next_lit(None, true, &on), Some(0));
        assert_eq!(next_lit(None, false, &on), Some(3));
        assert_eq!(next_lit(Some(1), true, &on), Some(3));
        assert_eq!(next_lit(Some(3), true, &on), Some(0));
        assert_eq!(next_lit(Some(3), false, &on), Some(1));
        assert_eq!(next_lit(Some(0), false, &on), Some(3));
        assert_eq!(next_lit(None, true, &[false, false]), None);
    }

    #[test]
    fn each_model_starts_a_headless_chat_on_its_own_model() {
        assert_eq!(Pick::Existing.req(), None);
        let of = |p: Pick| match p.req().unwrap() {
            Req::SessionCreate {
                effort: None,
                parent: None,
                agent,
                model,
                cwd,
                ..
            } => (agent, model.unwrap(), cwd),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            of(Pick::Claude),
            (Agent::Claude, session::CLAUDE_MODEL.into(), String::new())
        );
        // its own default model: the daemon asks agy which one that is
        assert_eq!(
            match Pick::Antigravity.req().unwrap() {
                Req::SessionCreate {
                    effort: None,
                    parent: None,
                    agent,
                    model,
                    mode,
                    ..
                } => (agent, model, mode),
                other => panic!("{other:?}"),
            },
            (Agent::Antigravity, None, Mode::Headless)
        );
        assert_eq!(
            of(Pick::Deepseek),
            (Agent::Pi, session::DEEPSEEK_MODEL.into(), String::new())
        );
        assert_eq!(
            of(Pick::Subq),
            (
                Agent::Opencode,
                "subq/subq-savant-1.4".into(),
                String::new()
            )
        );
        assert_eq!(
            of(Pick::Inkling),
            (
                Agent::Pi,
                "inkling/inkling-2-mini-sq-10".into(),
                String::new()
            )
        );
    }

    #[test]
    fn the_models_list_has_the_usable_ones_first_and_the_rest_dimmed() {
        let m = |id: &str, usable| GatewayModel {
            id: id.into(),
            usable,
        };
        let got = Models::Got(vec![
            m("deepseek/flash", true),
            m("z-ai/glm-5.3", true),
            m("openai/gpt-6", false),
        ]);
        let said = |q: &str| -> Vec<(String, String, bool, Option<usize>)> {
            model_rows(&got, q)
                .into_iter()
                .map(|r| (r.title, r.meta, r.pick, r.conv))
                .collect()
        };
        let row = |t: &str, m: &str, pick, at| (t.to_owned(), m.to_owned(), pick, at);
        assert_eq!(
            said(""),
            [
                row("on your plan", "2", false, None),
                row("flash", "deepseek", true, Some(0)),
                row("glm-5.3", "z-ai", true, Some(1)),
                row("not on your plan", "1", false, None),
                row("gpt-6", "openai", false, Some(2)),
            ]
        );
        // the filter is over maker and model; a heading goes with its last row
        assert_eq!(
            said("GLM"),
            [
                row("on your plan", "1", false, None),
                row("glm-5.3", "z-ai", true, Some(1))
            ]
        );
        assert_eq!(said("nope")[0].0, "no models match “nope”");
        assert_eq!(model_rows(&Models::Looking, "")[0].title, "looking…");
        let failed = model_rows(&Models::Failed("offline".into()), "");
        assert_eq!(
            (failed[0].title.as_str(), failed[0].pick),
            ("offline", false)
        );
        // the request of a picked model: pi, on the gateway's provider
        match session::new_gateway("z-ai/glm-5.3") {
            Req::SessionCreate {
                agent, model, mode, ..
            } => {
                assert_eq!(agent, Agent::Pi);
                assert_eq!(model.as_deref(), Some("opengateway/z-ai/glm-5.3"));
                assert_eq!(mode, Mode::Headless);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn past_chats_asks_the_box_like_claude_then_lists_it() {
        use Act::*;
        use BoxId::*;
        let row = |remote, local| say(Step::Model, remote, local)[7];
        let name = "open a past chat…";
        assert_eq!(row(true, true), (name, Ask(Pick::Existing), None));
        assert_eq!(row(true, false), (name, List(Remote), None));
        assert_eq!(row(false, true), (name, List(Local), None));
        assert_eq!(row(false, false), (name, List(Remote), Some("offline")));
        assert_eq!(
            say(Step::Place(Pick::Existing), true, true),
            [
                ("femme", List(Remote), None),
                ("this laptop", List(Local), None),
            ]
        );
        assert_eq!(
            say(Step::Place(Pick::Existing), true, false)[1],
            ("this laptop", List(Local), Some("offline"))
        );
    }

    fn conv(uuid: &str, cwd: &str, title: &str, modified: i64, open: bool) -> Conversation {
        Conversation {
            uuid: uuid.into(),
            cwd: cwd.into(),
            title: title.into(),
            modified,
            open,
        }
    }

    const MIN: i64 = 60_000;

    #[test]
    fn the_list_groups_chats_by_project_newest_first_with_a_heading_each() {
        let now = 1_000 * 24 * 60 * MIN;
        let v = vec![
            conv("a", "/srv/app", "", now - 4 * 24 * 60 * MIN, false),
            conv(
                "b",
                "/home/cem/femme",
                "Fix the login bug",
                now - 3 * MIN,
                true,
            ),
            conv("c", "/root/x", "Tidy", now - 2 * 60 * MIN, false),
        ];
        let got = merge(Ok(v), Ok(Vec::new()));
        // Newest first within the list, projects by their newest chat.
        assert_eq!(uuids(&got), ["b", "c", "a"]);
        let rows = conv_rows(&got, now, "");
        let heads: Vec<(&str, &str)> = rows
            .iter()
            .filter(|r| r.header)
            .map(|r| (r.title.as_str(), r.meta.as_str()))
            .collect();
        assert_eq!(heads, [("femme", "1"), ("x", "1"), ("app", "1")]);
        let chats: Vec<(&str, &str)> = rows
            .iter()
            .filter(|r| r.pick)
            .map(|r| (r.title.as_str(), r.meta.as_str()))
            .collect();
        assert_eq!(
            chats,
            [
                (
                    "Fix the login bug",
                    "3 m · in a terminal · opens a copy · ~/femme"
                ),
                ("Tidy", "2 h · ~/x"),
                ("untitled", "4 d · /srv/app"),
            ]
        );
        // Each pickable row carries the chat it opens (an index into the newest-first list).
        let picked: Vec<&str> = rows
            .iter()
            .filter_map(|r| r.conv)
            .map(|i| match &got {
                Convs::Got(v) => v[i].conv.uuid.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(picked, ["b", "c", "a"]);
        let note = |c: &Convs| {
            let r = conv_rows(c, now, "");
            assert_eq!(r.len(), 1);
            assert!(!r[0].pick && !r[0].header);
            r[0].title.clone()
        };
        assert_eq!(note(&Convs::Looking), "looking…");
        assert_eq!(note(&Convs::Got(Vec::new())), "no past chats here");
        assert_eq!(
            note(&Convs::Failed("unknown request".into())),
            "unknown request"
        );
        // The arrows have nothing to light while it only says something.
        let on: Vec<bool> = conv_rows(&Convs::Looking, now, "")
            .iter()
            .map(|r| r.pick)
            .collect();
        assert_eq!(next_lit(None, true, &on), None);
    }

    #[test]
    fn a_chat_opens_under_its_project_even_from_a_shared_folder() {
        assert_eq!(project_of("/home/cem/femme", ""), "femme");
        assert_eq!(project_of("/home/cem/femme-work/FEMME-1", ""), "femme");
        assert_eq!(
            project_of("/home/cem/Documents/Web_Apps/Exposure.5b13", ""),
            "exposure"
        );
        assert_eq!(
            project_of("/home/cem/Documents/Web_Apps/exposure-anket", ""),
            "exposure"
        );
        assert_eq!(
            project_of("/home/cem/Documents/Academy-adhoc", ""),
            "winter academy"
        );
        assert_eq!(
            project_of("/home/cem/Documents/Twitter/PS2-REA-3", ""),
            "ps2 rea"
        );
        // A shared folder (Documents, Web_Apps, the home dir) names nothing: the title does.
        assert_eq!(
            project_of("/home/cem/Documents/Web_Apps", "deploy exposure"),
            "exposure"
        );
        assert_eq!(
            project_of("/home/cem/Documents/Web_Apps", "fix the login bug"),
            "other"
        );
        assert_eq!(project_of("/tmp/probe-x", ""), "scratch");
        assert_eq!(project_of("", "femme fable cap"), "femme");
    }

    #[test]
    fn a_project_keeps_its_chats_newest_first_and_counts_them() {
        let now = MIN * 10_000;
        let v = vec![
            conv("1", "/home/cem/femme", "older", now - 5 * MIN, false),
            conv("2", "/home/cem/femme", "newer", now - MIN, false),
            conv("3", "/home/cem/exposure", "exp", now - 2 * MIN, false),
        ];
        let got = merge(Ok(v), Ok(Vec::new()));
        let rows = conv_rows(&got, now, "");
        let heads: Vec<(String, String)> = rows
            .iter()
            .filter(|r| r.header)
            .map(|r| (r.title.clone(), r.meta.clone()))
            .collect();
        assert_eq!(
            heads,
            [
                ("femme".into(), "2".into()),
                ("exposure".into(), "1".into())
            ]
        );
        let titles: Vec<&str> = rows
            .iter()
            .filter(|r| r.pick)
            .map(|r| r.title.as_str())
            .collect();
        assert_eq!(titles, ["newer", "older", "exp"]);
    }

    #[test]
    fn typing_keeps_only_chats_whose_project_or_title_matches() {
        let now = MIN * 10_000;
        let v = vec![
            conv("1", "/home/cem/femme", "Fix login", now - MIN, false),
            conv("2", "/home/cem/Exposure", "deploy", now - 2 * MIN, false),
            conv(
                "3",
                "/home/cem/other",
                "femme related bug",
                now - 3 * MIN,
                false,
            ),
        ];
        let got = merge(Ok(v), Ok(Vec::new()));
        let heads = |q: &str| -> Vec<String> {
            conv_rows(&got, now, q)
                .iter()
                .filter(|r| r.header)
                .map(|r| r.title.clone())
                .collect()
        };
        // "femme" matches the femme project and a title under "other".
        assert_eq!(heads("femme"), ["femme", "other"]);
        // Case-insensitive, and a title-only match keeps that chat under its own project.
        assert_eq!(heads("DEPLOY"), ["exposure"]);
        assert_eq!(heads(""), ["femme", "exposure", "other"]);
        // Nothing matches: a single note, not a heading.
        let none = conv_rows(&got, now, "zzz");
        assert_eq!(none.len(), 1);
        assert!(!none[0].pick && !none[0].header);
        assert!(none[0].title.contains("no chats match"));
    }

    /// The uuids of a got list, in row order.
    fn uuids(c: &Convs) -> Vec<String> {
        match c {
            Convs::Got(v) => v.iter().map(|p| p.conv.uuid.clone()).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn claude_and_pi_chats_list_together_newest_first_and_pi_says_so() {
        let now = 1_000 * 24 * 60 * MIN;
        let claude = vec![
            conv("c1", "/home/cem/femme", "Fix", now - 3 * MIN, false),
            conv("c2", "/srv/app", "Old", now - 3 * 24 * 60 * MIN, true),
        ];
        let pi = vec![
            conv("p1", "/home/cem", "Ask deepseek", now - MIN, false),
            conv("p2", "/tmp", "Inkling talk", now - 2 * 60 * MIN, false),
        ];
        let got = merge(Ok(claude.clone()), Ok(pi.clone()));
        assert_eq!(uuids(&got), ["p1", "c1", "p2", "c2"]);
        let metas: Vec<String> = conv_rows(&got, now, "")
            .into_iter()
            .filter(|r| r.pick)
            .map(|r| r.meta)
            .collect();
        assert_eq!(
            metas,
            [
                "1 m · pi · ~",
                "3 m · ~/femme",
                "2 h · pi · /tmp",
                "3 d · in a terminal · opens a copy · /srv/app",
            ]
        );
        // An older daemon knows no pi request: its Claude conversations still list.
        let old = merge(Ok(claude), Err("unknown request".into()));
        assert_eq!(uuids(&old), ["c1", "c2"]);
        // The Claude request failed but pi answered: pi's sessions list.
        let pi_only = merge(Err("no claude here".into()), Ok(pi));
        assert_eq!(uuids(&pi_only), ["p1", "p2"]);
        // Both failed: the failure row, with Claude's reason.
        assert_eq!(
            merge(Err("a".into()), Err("b".into())),
            Convs::Failed("a".into())
        );
        assert_eq!(
            convs_of(Ok(Resp::PiConversations(Vec::new()))),
            Ok(Vec::new())
        );
        assert!(convs_of(Err("x".into())).is_err());
    }

    #[test]
    fn a_picked_pi_chat_goes_on_headless_on_pi_never_as_a_copy() {
        let p = Past {
            conv: conv("s1", "/home/cem/x", "t", 0, true),
            pi: true,
        };
        assert_eq!(
            resume(&p),
            Req::SessionCreate {
                effort: None,
                parent: None,
                cwd: "/home/cem/x".into(),
                agent: Agent::Pi,
                mode: Mode::Headless,
                label: None,
                name: None,
                prompt: None,
                model: None,
                resume: Some("s1".into()),
                fork: false,
            }
        );
    }

    #[test]
    fn a_picked_conversation_goes_on_in_its_folder_as_a_copy_only_while_open() {
        let of = |c: &Conversation| match resume(&Past {
            conv: c.clone(),
            pi: false,
        }) {
            Req::SessionCreate {
                effort: None,
                parent: None,
                cwd,
                agent,
                mode,
                label,
                name,
                prompt,
                model,
                resume,
                fork,
            } => {
                assert_eq!((agent, mode), (Agent::Claude, Mode::Headless));
                assert_eq!((label, name, prompt, model), (None, None, None, None));
                (cwd, resume.unwrap(), fork)
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            of(&conv("u1", "/tmp/demo", "t", 0, false)),
            ("/tmp/demo".into(), "u1".into(), false)
        );
        assert_eq!(
            of(&conv("u2", "/home/cem", "", 0, true)),
            ("/home/cem".into(), "u2".into(), true)
        );
    }

    #[test]
    fn ages_and_folders_read_short() {
        assert_eq!(age(0, 59_999), "now");
        assert_eq!(age(10 * MIN, 0), "now");
        assert_eq!(age(0, 3 * MIN), "3 m");
        assert_eq!(age(0, 59 * MIN), "59 m");
        assert_eq!(age(0, 60 * MIN), "1 h");
        assert_eq!(age(0, 23 * 60 * MIN + 59 * MIN), "23 h");
        assert_eq!(age(0, 4 * 24 * 60 * MIN), "4 d");
        assert_eq!(short_dir("/home/cem/femme"), "~/femme");
        assert_eq!(short_dir("/home/cem"), "~");
        assert_eq!(short_dir("/Users/cem/code/x"), "~/code/x");
        assert_eq!(short_dir("/root"), "~");
        assert_eq!(short_dir("/root/a"), "~/a");
        assert_eq!(short_dir("/rootless/a"), "/rootless/a");
        assert_eq!(short_dir("/home/"), "/home/");
        assert_eq!(short_dir("/tmp/demo"), "/tmp/demo");
    }
}
