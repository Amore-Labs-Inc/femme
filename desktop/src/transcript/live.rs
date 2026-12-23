//! The transcript of a session as the daemon streams it: `Item` rows (`Changes` on the session's
//! scope) and `Delta` text for the item in progress, drawn as a list that stays pinned to its end
//! while text arrives. Older history comes a page at a time when the user scrolls to the top; long
//! items, attached pictures and answers to questions go to the daemon as requests.
//!
//! The data is [`Items`]; which rows the list shows is [`turns::layout`]; what the list has to be
//! told when they change is [`splice::plan`]. This file keeps them together and talks to the
//! daemon.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use femme_client::{Client, Event, RequestError};
use femme_proto::rpc::{ErrCode, Req, Resp, Scope};
use femme_proto::state::{BgTask, Goal, GoalState, ItemKind, ItemStatus, SessionStatus};
use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, list, px, relative, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable,
    FollowMode, InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset,
    ListState, MouseButton, ParentElement as _, Pixels, Render, Rgba,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
};
use gpui_base::animation::cubic_bezier;
use gpui_component::scroll::Scrollbar;
use gpui_component::WindowExt as _;
use tokio::sync::watch;

use super::agents::{self, Chip};
use super::ask::Ask;
use super::items::Items;
use super::markdown::{self, Doc};
use super::outbox::Sent;
use super::select;
use super::splice;
use super::thumb::Thumb;
use super::turns::{self, Key, Layout};
use super::working;
use crate::motion::appear;
use crate::net::{BoxId, ClientEvent, Net};
use crate::theme::{
    accent_deep, bad, done, goal, goal_met, ink, muted, neon, panel, paper, FONT_MONO, FONT_PIXEL,
};
use crate::ui::{dot, meta, ruled};
use crate::video::Clip;
use gpui::{Image, ImageFormat};
use gpui_component::tooltip::Tooltip;

/// How many older items one request asks for.
const PAGE: u16 = 100;

/// How long to wait before joining a scope again after the daemon refused.
const RETRY: Duration = Duration::from_secs(3);

/// The tallest a goal's card is, opened or as a tooltip, before it scrolls or is cut: a goal can
/// run to thousands of characters, and the card must not push the transcript out of the pane.
const GOAL_CARD_H: f32 = 220.;

/// How long the user has to be away from the end before the "↓" pill shows: a short scroll up
/// and back does not make it blink.
const PILL_AFTER: Duration = Duration::from_millis(150);

/// How often the output of the background task on show is read again.
const TASK_POLL: Duration = Duration::from_secs(2);

/// How many lines of a background task's output the panel under the strip shows.
const TASK_LINES: usize = 12;

/// The height of one of those lines.
const TASK_LINE: Pixels = px(15.);

/// How long the scroll back to the end takes when the pill is clicked.
const GLIDE: Duration = Duration::from_millis(200);

/// The transcript of one session: build it once with [`Transcript::new`], point it at a session
/// with [`Transcript::set_session`].
pub struct Transcript {
    pub(super) net: Option<Entity<Net>>,
    pub(super) items: Items,
    /// The thread on show: the main one, or the subagent of this `Agent` call (see [`Items::view`]).
    pub(super) view: Option<String>,
    /// The subagents of the turn, for the strip under the list.
    chips: Vec<Chip>,
    /// The session's background tasks as the model last listed them: the strip's other chips.
    tasks: Vec<BgTask>,
    /// The task whose output shows under the strip (its chip was clicked), and that output's
    /// last lines once the daemon answered.
    task_open: Option<(String, Option<Vec<String>>)>,
    /// Asks for that output again every [`TASK_POLL`].
    task_poll: Option<Task<()>>,
    /// The chat's MCP servers: sign-in steps and the `/mcp` panel ([`super::mcp`]).
    pub(super) mcp: super::mcp::Mcp,
    /// The session's `/goal` as the model last said it, for the strip above the composer.
    goal: Option<Goal>,
    /// The goal strip was clicked: the whole condition and the last reason show under it.
    goal_open: bool,
    /// The rows the list was last told about.
    pub(super) layout: Layout,
    /// The `seq`s the user opened: thinking, tool rows, fold lines.
    pub(super) open: HashSet<u64>,
    /// The user's words on finished turns, by the item id of their `TurnEnd` ([`super::rating`]).
    pub(super) ratings: HashMap<String, super::rating::Rating>,
    pub(super) list: ListState,
    focus: FocusHandle,
    /// The session whose scope should be subscribed; the task [`hold`] follows it.
    want: watch::Sender<Option<(BoxId, Sid)>>,
    /// Counts the sessions shown, so answers to requests made for an earlier one are dropped.
    generation: u64,
    /// A page of older items is being fetched.
    pub(super) paging: bool,
    /// The last fetch of older items failed: the header offers it again instead of retrying.
    pub(super) page_failed: bool,
    fetching: HashSet<[u8; 32]>,
    failed: HashSet<[u8; 32]>,
    /// The attached files seen so far, by path.
    pub(super) thumbs: HashMap<String, Thumb>,
    /// The open questions.
    pub(super) asks: HashMap<u64, Ask>,
    /// The markdown of the messages, read once per version of the item.
    docs: HashMap<u64, (u64, Arc<Doc>)>,
    /// The rows of items made in the last second, and when each was first drawn: they fade in.
    pub(super) fresh: HashMap<u64, Instant>,
    /// Rows came in at the end while the user was reading further up, since when.
    unseen: Option<Instant>,
    /// Redraws once the pill's wait is over.
    pill_timer: Option<Task<()>>,
    /// The scroll back to the end under way: when it started and from how far down.
    glide: Option<(Instant, Pixels)>,
    /// The last request that failed, shown until it is dismissed.
    pub(super) note: Option<String>,
    /// The right-click menu of the thumbnails, and the preview its `open` keeps on screen.
    pub(super) ctx: Entity<crate::ui::ctx::Menu>,
    /// Redraws once a second while the session works, for the clock in the working line.
    ticker: Option<Task<()>>,
    /// The working line the last row shows, `None` when the session is idle.
    pub(super) working: Option<String>,
    /// Since when the session is compacting the conversation (`None`: it is not), from the model
    /// (a typed `/compact`) or from the driver's own rows (auto-compaction).
    pub(super) compacting: Option<i64>,
    /// The prompts on their way that the last row shows ([`crate::net::Model::outbox`]).
    pub(super) sent: Vec<Sent>,
    /// The outbox's version when the transcript last looked.
    sent_ver: u64,
    /// Redraws when the oldest prompt on its way runs out.
    sent_timer: Option<Task<()>>,
    _events: Option<Subscription>,
    _status: Option<Subscription>,
}

impl Transcript {
    /// A transcript that shows nothing until [`set_session`](Self::set_session) names a session.
    /// Without a daemon (`net` is `None`) it stays empty.
    pub fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        super::faces::register(cx);
        let (want, wanted) = watch::channel(None);
        if let Some(net) = &net {
            let n = net.read(cx);
            // One holder per box: each keeps the subscription when the session shown is its own.
            for (b, client) in n.clients() {
                n.rt().spawn(hold(client, b, wanted.clone()));
            }
        }
        // One row past the items: the working line, empty when the session is idle.
        let list = ListState::new(1, ListAlignment::Top, px(300.));
        list.set_follow_mode(FollowMode::Tail);
        // The handler runs inside the list's own scroll code: it must not touch the list.
        let this = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let (top, following) = (event.visible_range.start == 0, event.is_following_tail);
            this.update(cx, |t, cx| t.scrolled(top, following, cx)).ok();
        });
        let events = net.as_ref().map(|net| {
            cx.subscribe(net, |this, _, event: &ClientEvent, cx| {
                this.event(&event.0, cx);
            })
        });
        // The working line comes and goes with the session's status, which lives in the model,
        // as does the goal strip.
        let status = net.as_ref().map(|net| {
            cx.observe(net, |this, net, cx| {
                let ver = net.read(cx).model.outbox.ver;
                let goal = this.goal_now(cx);
                if goal != this.goal {
                    this.goal = goal;
                    this.goal_open = false;
                    cx.notify();
                }
                if this.tasks_now(cx) != this.tasks {
                    cx.notify();
                }
                if this.busy(cx) != this.ticker.is_some() || ver != this.sent_ver {
                    this.sent_ver = ver;
                    cx.notify();
                }
            })
        });
        Self {
            net,
            items: Items::new(None),
            view: None,
            chips: Vec::new(),
            tasks: Vec::new(),
            task_open: None,
            task_poll: None,
            goal: None,
            goal_open: false,
            mcp: super::mcp::Mcp::default(),
            layout: Layout::default(),
            open: HashSet::new(),
            ratings: HashMap::new(),
            list,
            focus: cx.focus_handle(),
            want,
            generation: 0,
            paging: false,
            page_failed: false,
            fetching: HashSet::new(),
            failed: HashSet::new(),
            thumbs: HashMap::new(),
            asks: HashMap::new(),
            docs: HashMap::new(),
            fresh: HashMap::new(),
            unseen: None,
            pill_timer: None,
            glide: None,
            note: None,
            ctx: cx.new(crate::ui::ctx::Menu::new),
            ticker: None,
            working: None,
            compacting: None,
            sent: Vec::new(),
            sent_timer: None,
            sent_ver: 0,
            _events: events,
            _status: status,
        }
    }

    /// Shows the transcript of `sid` (`None`: nothing). The scope of the session shown before is
    /// left and the new one joined from its newest items.
    pub fn set_session(&mut self, sid: Option<Sid>, cx: &mut Context<Self>) {
        if self.items.sid() == sid {
            return;
        }
        self.items.switch(sid);
        self.view = None;
        self.chips.clear();
        self.tasks.clear();
        self.close_task();
        self.goal = None;
        self.goal_open = false;
        self.mcp_reset();
        self.layout = Layout::default();
        self.open.clear();
        self.ratings.clear();
        self.asks.clear();
        self.docs.clear();
        self.fresh.clear();
        self.thumbs.clear();
        self.fetching.clear();
        self.failed.clear();
        (self.paging, self.page_failed) = (false, false);
        self.unseen = None;
        self.pill_timer = None;
        self.glide = None;
        self.note = None;
        self.generation += 1;
        self.list.reset(1);
        self.list.set_follow_mode(FollowMode::Tail);
        let at = self
            .net
            .as_ref()
            .and_then(|n| Some((n.read(cx).model.box_of(sid?), sid?)));
        self.want.send_replace(at);
        self.load_ratings(cx);
        cx.notify();
    }

    /// What the daemon said: rows and text of the session shown.
    fn event(&mut self, event: &Event, cx: &mut Context<Self>) {
        let Some(mine) = self.items.sid() else {
            return;
        };
        let changed = match event {
            Event::Changes {
                scope: Scope::Session(sid),
                rows,
                ..
            } if *sid == mine => self.items.apply_rows(rows),
            Event::Delta {
                sid,
                item_id,
                offset,
                text,
            } if *sid == mine => self.items.apply_delta(item_id, *offset, text),
            Event::Reset {
                scope: Scope::Session(sid),
            } if *sid == mine => {
                self.items.reset();
                self.docs.clear();
                true
            }
            _ => false,
        };
        if changed {
            self.refresh(cx);
        }
    }

    /// Brings the list up to the items: the rows are worked out again, the list is told which
    /// were added, removed or changed.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let next = turns::layout(&self.items, self.view.as_deref(), &self.open, &self.ratings);
        let plan = splice::plan(&self.layout.rows, &next.rows);
        if let Some((old, count)) = plan.splice {
            self.list.splice(old, count);
        }
        for i in plan.remeasure {
            self.list.remeasure_items(i..i + 1);
        }
        if self.layout.rows.last() != next.rows.last()
            && !self.list.is_following_tail()
            && self.unseen.is_none()
        {
            self.unseen = Some(Instant::now());
            self.pill_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PILL_AFTER).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            }));
        }
        self.layout = next;
        let items = &self.items;
        self.asks.retain(|seq, _| {
            items
                .get(*seq)
                .is_some_and(|e| e.item.status == ItemStatus::Pending)
        });
        cx.notify();
    }

    /// The list was scrolled by the user: to the top (older items are wanted), or back to the end.
    fn scrolled(&mut self, top: bool, following: bool, cx: &mut Context<Self>) {
        // The user's own scroll wins over the glide to the end.
        self.glide = None;
        if top {
            self.page_failed = false;
            self.load_older(cx);
        }
        if following && self.unseen.is_some() {
            self.seen();
            cx.notify();
        }
    }

    /// Shows one thread: the main one (`None`) or a subagent's. The list starts over at its end.
    pub(super) fn set_view(&mut self, view: Option<String>, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        self.view = view;
        self.layout = Layout::default();
        self.open.clear();
        self.fresh.clear();
        self.unseen = None;
        self.pill_timer = None;
        self.glide = None;
        self.list.reset(1);
        self.list.set_follow_mode(FollowMode::Tail);
        self.refresh(cx);
    }

    /// The session's `/btw` side questions and their answers, oldest first: the question as it was
    /// asked (without the `/btw`), and `None` for one whose fork is still running. The daemon writes
    /// both into the transcript (`btw-<id>` and `btw-<id>-a`), so this reads what it already has.
    pub fn btws(&self) -> Vec<(String, Option<String>)> {
        super::items::btws(&self.items)
    }

    /// The session's last `n` changes to files, newest first (`items::edits`): the right strip's
    /// diffs card.
    pub fn edits(&self, n: usize) -> Vec<super::items::FileEdit> {
        super::items::edits(&self.items, n).0
    }

    /// Fetches the long inputs among the last `n` changes, so [`Self::edits`] can show them.
    pub fn fetch_edits(&mut self, n: usize, cx: &mut Context<Self>) {
        for hash in super::items::edits(&self.items, n).1 {
            self.fetch_blob(hash, cx);
        }
    }

    /// Back from a subagent to the main thread; false when that is what was showing.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.view.is_none() {
            return false;
        }
        self.set_view(None, cx);
        true
    }

    /// Opens or closes a thinking row, a tool row or a fold line.
    pub(super) fn toggle(&mut self, seq: u64, cx: &mut Context<Self>) {
        if !self.open.remove(&seq) {
            self.open.insert(seq);
        }
        self.refresh(cx);
    }

    /// The user is back at the end: the pill goes at once.
    fn seen(&mut self) {
        self.unseen = None;
        self.pill_timer = None;
    }

    /// Scrolls to the end and follows the text as it arrives again.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.glide = None;
        self.list.set_follow_mode(FollowMode::Tail);
        self.seen();
        cx.notify();
    }

    /// How far down the view is, and how far down the end is, as far as the list has measured.
    fn scroll_span(&self) -> (Pixels, Pixels) {
        (
            -self.list.scroll_px_offset_for_scrollbar().y,
            self.list.max_offset_for_scrollbar().y,
        )
    }

    /// Glides to the end over 200 ms, then follows the text again; a jump under "reduce motion".
    /// From far up it first jumps to a screen above the end, so the glide never sweeps through
    /// pages of rows.
    fn glide_to_end(&mut self, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            return self.follow(cx);
        }
        self.seen();
        let (now, end) = self.scroll_span();
        let screen = self.list.viewport_bounds().size.height;
        if end - now > screen * 2. {
            self.list.scroll_by(end - screen - now);
        }
        self.glide = Some((Instant::now(), self.scroll_span().0));
        cx.notify();
    }

    /// One frame of the glide, before the list is laid out. The end is read again every frame:
    /// rows below the view are measured only as they come into it, so it moves while the glide
    /// runs, and following the tail at the end lands exactly on it whatever was left.
    fn glide_step(&mut self, window: &mut Window) {
        let Some((start, from)) = self.glide else {
            return;
        };
        let t = start.elapsed().as_secs_f32() / crate::motion::scaled(GLIDE).as_secs_f32();
        if t >= 1. {
            self.glide = None;
            self.list.set_follow_mode(FollowMode::Tail);
            return;
        }
        let (now, end) = self.scroll_span();
        let ease = cubic_bezier(0.32, 0.72, 0., 1.);
        let want = from + (end - from) * ease(t);
        if want > now {
            self.list.scroll_by(want - now);
        }
        window.request_animation_frame();
    }

    /// The markdown of the message `seq` (whose text is `text`), read again only when the item
    /// changed.
    pub(super) fn doc(&mut self, seq: u64, text: &str) -> Arc<Doc> {
        let ver = self.items.get(seq).map_or(0, |e| e.ver);
        if let Some((v, doc)) = self.docs.get(&seq) {
            if *v == ver {
                return doc.clone();
            }
        }
        let doc = Arc::new(markdown::parse(text));
        self.docs.insert(seq, (ver, doc.clone()));
        doc
    }

    /// Moves the task of the call `call` (a Bash command or a subagent the turn waits for), or
    /// with `None` every foreground task of the chat, to the background: the turn goes on. With
    /// `None` and nothing in the foreground it does nothing (the key is harmless).
    pub fn background(&mut self, call: Option<String>, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        if call.is_none()
            && !self.items.iter().any(|e| {
                e.item.kind == ItemKind::ToolCall && turns::tool_line(&self.items, e).backgroundable
            })
        {
            return;
        }
        self.request(
            Req::Background {
                sid,
                tool_use_id: call,
            },
            cx,
            |this, res, cx| {
                if let Err(e) = res {
                    this.note = Some(format!("not moved to the background: {e}"));
                    cx.notify();
                }
            },
        );
    }

    /// Runs `req` on the daemon and calls `done` with the answer, unless another session has been
    /// shown meanwhile.
    pub(super) fn request(
        &mut self,
        req: Req,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Resp, RequestError>, &mut Context<Self>) + 'static,
    ) {
        let Some(net) = &self.net else {
            return;
        };
        let (client, rt) = {
            let n = net.read(cx);
            (n.client_for_req(&req), n.rt())
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.spawn(async move {
            tx.send(client.request(req).await).ok();
        });
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let Ok(answer) = rx.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    done(this, answer, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks for the page of items before the oldest one held.
    pub(super) fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(sid), Some(before_seq)) = (self.items.sid(), self.items.older()) else {
            return;
        };
        if self.paging {
            return;
        }
        self.paging = true;
        self.page_failed = false;
        let req = Req::TranscriptPage {
            sid,
            before_seq,
            limit: PAGE,
        };
        self.request(req, cx, move |this, answer, cx| {
            this.paging = false;
            match answer {
                Ok(Resp::Page { items, next_before }) => {
                    // The older items go above what the user was reading, which stays where it is.
                    let place = this.place();
                    if let Some(net) = this.net.clone() {
                        net.update(cx, |net, cx| {
                            if net.model.outbox.seen(sid, &items) {
                                cx.notify();
                            }
                        });
                    }
                    this.items.apply_page(items, next_before);
                    this.refresh(cx);
                    this.restore(place);
                    return;
                }
                Ok(_) => {}
                Err(e) => this.note = Some(format!("older messages: {e}")),
            }
            this.page_failed = true;
            cx.notify();
        });
        cx.notify();
    }

    /// The row at the top of the view and how far the view starts into it; the first message
    /// when the view is on the "older messages" header. `None` while the view is at the end.
    fn place(&self) -> Option<(Key, Pixels)> {
        let top = self.list.logical_scroll_top();
        let rows = &self.layout.rows;
        let on_header = rows.get(top.item_ix).is_some_and(|r| r.key == Key::More);
        let (ix, offset) = if on_header {
            (top.item_ix + 1, px(0.))
        } else {
            (top.item_ix, top.offset_in_item)
        };
        rows.get(ix).map(|r| (r.key, offset))
    }

    /// Puts the view back on the row `place` named, wherever it is now.
    fn restore(&mut self, place: Option<(Key, Pixels)>) {
        let Some((key, offset)) = place else {
            return;
        };
        if let Some(ix) = self.layout.rows.iter().position(|r| r.key == key) {
            self.list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: offset,
            });
        }
    }

    /// Fetches the body of a long item (a blob) once.
    pub(super) fn fetch_blob(&mut self, hash: [u8; 32], cx: &mut Context<Self>) {
        if self.failed.contains(&hash) || !self.fetching.insert(hash) {
            return;
        }
        self.request(Req::BlobGet { hash }, cx, move |this, answer, cx| {
            this.fetching.remove(&hash);
            match answer {
                Ok(Resp::Blob(bytes)) => {
                    if this.items.set_blob(hash, &bytes) {
                        this.refresh(cx);
                    }
                }
                Ok(_) => {
                    this.failed.insert(hash);
                }
                // Gone, not broken: a streaming body is re-put with every delta and its earlier
                // blob deleted at once, and retention evicts old ones. The item's next rev names
                // the new hash (fetched then); until it lands the preview shows.
                Err(RequestError::Server {
                    code: ErrCode::NotFound,
                    ..
                }) => {
                    this.failed.insert(hash);
                    this.refresh(cx);
                }
                Err(e) => {
                    this.failed.insert(hash);
                    this.note = Some(format!("a long item was not fetched: {e}"));
                    cx.notify();
                }
            }
        });
    }

    /// Whether one of `wants` is still on its way (a fetch that failed is not).
    pub(super) fn fetching_any(&self, wants: &[[u8; 32]]) -> bool {
        wants.iter().any(|h| !self.failed.contains(h))
    }

    /// Opens an attached markdown file in the lightbox, rendered: read from the box, then shown.
    pub(super) fn open_doc(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        let path = path.to_owned();
        let req = Req::FsRead {
            sid,
            path: path.clone(),
        };
        self.request(req, cx, move |this, answer, cx| {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            match answer {
                Ok(Resp::FsData(bytes)) => match String::from_utf8(bytes) {
                    Ok(text) => crate::lightbox::Lightbox::doc(&name, &text, cx),
                    Err(_) => this.note = Some(format!("{name}: not UTF-8 text")),
                },
                Ok(_) => this.note = Some(format!("{name}: no data")),
                Err(e) => this.note = Some(format!("{name}: {e}")),
            }
            cx.notify();
        });
    }

    /// Reads an attached picture from the box, once.
    pub(super) fn want_thumb(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        if self.thumbs.contains_key(path) {
            return;
        }
        self.thumbs.insert(path.to_owned(), Thumb::Loading);
        let path = path.to_owned();
        let req = Req::FsRead {
            sid,
            path: path.clone(),
        };
        self.request(req, cx, move |this, answer, cx| {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            let thumb = match answer {
                Ok(Resp::FsData(bytes)) if crate::video::is_video(&name) => {
                    this.video_thumb(path, name, bytes, cx);
                    return;
                }
                Ok(Resp::FsData(bytes)) => Thumb::from_bytes(&name, bytes),
                Ok(_) => Thumb::Failed,
                Err(e) => {
                    this.note = Some(format!("{name}: {e}"));
                    Thumb::Failed
                }
            };
            this.thumbs.insert(path, thumb);
            cx.notify();
        });
    }

    /// A video's thumbnail: its file kept on this machine and a still of it, made off the main
    /// thread (`ffmpeg`).
    fn video_thumb(&mut self, path: String, name: String, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let made = cx.background_executor().spawn(async move {
            let clip = Clip::from_bytes(&name, &bytes).map_err(|e| e.to_string())?;
            let still = clip.poster()?;
            Ok::<_, String>(Thumb::Ready {
                image: Arc::new(Image::from_bytes(ImageFormat::Png, still)),
                name,
                clip: Some(clip),
            })
        });
        cx.spawn(async move |this, cx| {
            let thumb = made.await;
            this.update(cx, |this, cx| {
                if let Err(why) = &thumb {
                    this.note = Some(format!("{path}: {why}"));
                }
                this.thumbs.insert(path, thumb.unwrap_or(Thumb::Failed));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Esc puts the selected text away before it does anything else.
        if event.keystroke.key == "escape" && select::clear(window, cx) {
            cx.stop_propagation();
            return;
        }
        let page = self.list.viewport_bounds().size.height * 0.9;
        match event.keystroke.key.as_str() {
            "pageup" => self.list.scroll_by(-page),
            "pagedown" => self.list.scroll_by(page),
            "home" => self.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
            "end" => {
                self.list.set_follow_mode(FollowMode::Tail);
                self.seen();
            }
            "escape" if self.view.is_some() => {
                self.back(cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        }
        self.glide = None;
        window.refresh();
        cx.notify();
    }

    /// The words over an empty transcript.
    fn hint(&self) -> Div {
        let word = if self.net.is_none() {
            "no daemon"
        } else if self.items.sid().is_none() {
            "no session"
        } else {
            "nothing here yet"
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .font_family(FONT_PIXEL)
            .text_size(px(22.))
            .text_color(muted())
            .child(word)
    }

    /// The pill that brings the user back to the end of the text, rising 6 px as it fades in.
    fn pill(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let shown = self.unseen.is_some_and(|t| t.elapsed() >= PILL_AFTER);
        // Keyed by the session shown, so a pill left over from the last session does not fade
        // out over the next one.
        let a = appear(("to-end", self.generation), shown, window, cx)?;
        Some(
            div()
                .absolute()
                .bottom(px(12.) - a.offset(6.))
                .opacity(a.opacity())
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    ruled(
                        div()
                            .id("to-end")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(10.))
                            .py(px(4.))
                            .bg(ink())
                            .text_color(paper())
                            .cursor_pointer()
                            // Deep pink, like the dark button: the label stays paper.
                            .hover(|s| s.bg(accent_deep())),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.glide_to_end(cx)))
                    .child(div().font_family(FONT_MONO).text_size(px(12.)).child("↓"))
                    .child(
                        div()
                            .font_family(FONT_PIXEL)
                            .text_size(px(20.))
                            .line_height(relative(1.))
                            .child("new"),
                    ),
                ),
        )
    }
}

/// Keeps box `me`'s subscription on the scope of the session `want` names when it is `me`'s: the scope held is
/// left before the next is joined, and a join the daemon refuses is tried again. Ends (leaving the
/// scope) when the transcript is dropped.
async fn hold(client: Arc<Client>, me: BoxId, mut want: watch::Receiver<Option<(BoxId, Sid)>>) {
    let mut held: Option<Sid> = None;
    loop {
        let target = want
            .borrow_and_update()
            .filter(|(b, _)| *b == me)
            .map(|(_, sid)| sid);
        if held != target {
            if let Some(old) = held.take() {
                client.unsubscribe(Scope::Session(old)).await;
            }
            if let Some(sid) = target {
                if client.subscribe(Scope::Session(sid)).await.is_ok() {
                    held = Some(sid);
                } else {
                    tokio::select! {
                        changed = want.changed() => if changed.is_err() { break },
                        () = tokio::time::sleep(RETRY) => {}
                    }
                }
            }
            // The wish may have moved while the daemon was answering: read it again.
            continue;
        }
        if want.changed().await.is_err() {
            break;
        }
    }
    if let Some(old) = held {
        client.unsubscribe(Scope::Session(old)).await;
    }
}

impl Focusable for Transcript {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Transcript {
    /// The "✻ Thinking… (42s · ↓ 1.2k tokens)" line while the session shown works, and a ticker
    /// that redraws it every second; `None` (and no ticker) otherwise.
    fn busy(&self, cx: &App) -> bool {
        let (Some(sid), Some(net)) = (self.items.sid(), &self.net) else {
            return false;
        };
        net.read(cx)
            .model
            .sessions
            .get(&sid)
            .is_some_and(|s| s.status == SessionStatus::Working)
    }

    /// Since when the session on show is compacting: the model's mark (a typed `/compact`) until a
    /// "Conversation compacted" row says it ended, else the driver's own rows.
    fn compacting_now(&self, cx: &App) -> Option<i64> {
        let sid = self.items.sid()?;
        if let Some(since) = working::compacting(&self.items, self.view.as_deref()) {
            return Some(since);
        }
        let marked = self
            .net
            .as_ref()
            .and_then(|n| n.read(cx).model.compacting.get(&sid).copied())?;
        let ended = self.items.view(self.view.as_deref()).any(|e| {
            e.item.kind == ItemKind::Event
                && e.item.ts >= marked
                && self
                    .items
                    .shown(e)
                    .text
                    .starts_with("Conversation compacted")
        });
        (!ended).then_some(marked)
    }

    fn working_line(&mut self, cx: &mut Context<Self>) -> Option<String> {
        // A subagent's view works while its call has no result.
        let view_done = self
            .view
            .as_ref()
            .is_some_and(|v| !self.chips.iter().any(|c| c.running && c.id == *v));
        let work = working::working(&self.items, self.view.as_deref());
        let line = self.busy(cx) && !view_done && !work.ended;
        // a background task's chip counts too, also while the session is idle
        if !line && self.tasks.is_empty() {
            self.ticker = None;
            return None;
        }
        if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(crate::power::tick()).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }));
        }
        let work = if self.compacting.is_some() {
            working::Working {
                verb: "Compacting",
                ..work
            }
        } else {
            work
        };
        line.then(|| working::line(&work, now_ms()))
    }

    /// The background tasks of the session shown, as the model has them.
    fn tasks_now(&self, cx: &App) -> Vec<BgTask> {
        let Some((net, sid)) = self.net.as_ref().zip(self.items.sid()) else {
            return Vec::new();
        };
        let s = net.read(cx).model.sessions.get(&sid);
        s.map(|s| s.bg_tasks.clone()).unwrap_or_default()
    }

    fn close_task(&mut self) {
        self.task_open = None;
        self.task_poll = None;
    }

    /// A click on a task's chip: its output shows under the strip and is read again every
    /// [`TASK_POLL`] until the chip is clicked again or the task is gone.
    fn toggle_task(&mut self, id: String, cx: &mut Context<Self>) {
        if self.task_open.as_ref().is_some_and(|(open, _)| *open == id) {
            self.close_task();
        } else {
            self.task_open = Some((id, None));
            self.task_poll = Some(cx.spawn(async move |this, cx| loop {
                if this.update(cx, |t, cx| t.read_task(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(TASK_POLL).await;
            }));
        }
        cx.notify();
    }

    /// Asks the daemon for the end of the open task's output.
    fn read_task(&mut self, cx: &mut Context<Self>) {
        let (Some(sid), Some((id, _))) = (self.items.sid(), self.task_open.clone()) else {
            return;
        };
        let req = Req::TaskOutput {
            sid,
            task_id: id.clone(),
        };
        self.request(req, cx, move |this, res, cx| {
            let Some((open, lines)) = &mut this.task_open else {
                return;
            };
            if *open != id {
                return;
            }
            *lines = Some(match res {
                Ok(Resp::TaskOutput { output, truncated }) => {
                    let mut l = agents::last_lines(&output, TASK_LINES);
                    if l.is_empty() {
                        l.push(if truncated { "…" } else { "(no output yet)" }.to_owned());
                    }
                    l
                }
                Ok(_) => return,
                Err(e) => vec![format!("no output: {e}")],
            });
            cx.notify();
        });
    }

    /// The `✕` of a task's chip: Claude stops the task; its chip goes with the next task list.
    fn stop_task(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        self.request(Req::TaskStop { sid, task_id: id }, cx, |this, res, cx| {
            if let Err(e) = res {
                this.note = Some(format!("not stopped: {e}"));
                cx.notify();
            }
        });
    }

    /// The strip under the list: the main thread first, then one chip per subagent of the turn
    /// (the thread on show is lit), then one per background shell or Monitor of the session
    /// (`⟳ description · 14m ✕`), which stay between turns. A click on a task's chip shows the end
    /// of its output under the strip; only its `✕` stops it. Nothing while there is neither.
    fn strip(&self, cx: &mut Context<Self>) -> Option<Div> {
        let tasks = agents::task_chips(&self.tasks);
        if self.chips.is_empty() && self.view.is_none() && tasks.is_empty() {
            return None;
        }
        let now = now_ms();
        let tab = |id: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(18.))
                .px(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(panel()))
                .when(on, |d| d.bg(panel()).text_color(ink()))
        };
        let main = tab("agents-main", self.view.is_none())
            .child("‹ main")
            .on_click(cx.listener(|this, _, _, cx| {
                this.back(cx);
            }));
        let chips = self.chips.iter().enumerate().map(|(ix, c)| {
            let on = self.view.as_deref() == Some(c.id.as_str());
            let id = c.id.clone();
            let when = if c.running {
                agents::elapsed(c.since, now)
            } else {
                "done".to_owned()
            };
            div()
                .id(("agent", ix))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(18.))
                .px(px(6.))
                .max_w(px(220.))
                .cursor_pointer()
                .hover(|s| s.bg(panel()))
                .when(on, |d| d.bg(panel()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_view(Some(id.clone()), cx);
                }))
                .child(dot(if c.running { neon() } else { done() }))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if c.running { ink() } else { muted() })
                        .child(c.label.clone()),
                )
                .child(div().flex_none().text_color(muted()).child(when))
        });
        let open = self.task_open.as_ref();
        let task_chips = tasks.into_iter().enumerate().map(|(ix, t)| {
            let on = open.is_some_and(|(id, _)| *id == t.id);
            let (show, stop, tip) = (t.id.clone(), t.id, t.tip);
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(18.))
                .max_w(px(340.))
                .when(on, |d| d.bg(panel()))
                .child(
                    div()
                        .id(("task", ix))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .min_w_0()
                        .h_full()
                        .pl(px(6.))
                        .pr(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(panel()))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_task(show.clone(), cx);
                        }))
                        .child(div().min_w_0().truncate().text_color(ink()).child(t.label))
                        .child(
                            div()
                                .flex_none()
                                .child(format!("· {}", agents::elapsed(t.since, now))),
                        ),
                )
                .child(
                    div()
                        .id(("task-stop", ix))
                        .flex()
                        .flex_none()
                        .items_center()
                        .h_full()
                        .px(px(4.))
                        .cursor_pointer()
                        .text_color(ink())
                        .hover(|s| s.bg(panel()).text_color(bad()))
                        .tooltip(|window, cx| Tooltip::new("stop").build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.stop_task(stop.clone(), cx);
                        }))
                        .child("✕"),
                )
        });
        let row = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(24.))
            .px(px(6.))
            .overflow_hidden()
            .child(main)
            .children(chips)
            .children(task_chips);
        // the open task's output: its last lines, one row each. The panel has its full height
        // from the start, so the chips do not move while the lines come in
        let output = open.map(|(_, lines)| {
            let lines = lines.clone().unwrap_or_else(|| vec!["…".to_owned()]);
            div()
                .flex()
                .flex_col()
                .h(TASK_LINE * TASK_LINES as f32 + px(6.))
                .px(px(12.))
                .line_height(TASK_LINE)
                .text_color(ink())
                .children(lines.into_iter().map(|l| div().truncate().child(l)))
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(Rgba { a: 0.16, ..ink() })
                .bg(paper())
                .font_family(FONT_MONO)
                .text_size(px(11.))
                .text_color(muted())
                .overflow_hidden()
                .child(row)
                .children(output),
        )
    }

    /// The `/goal` of the session shown, as the model has it.
    fn goal_now(&self, cx: &App) -> Option<Goal> {
        let (net, sid) = self.net.as_ref().zip(self.items.sid())?;
        net.read(cx).model.sessions.get(&sid)?.goal.clone()
    }

    /// The strip above the composer while the session has a `/goal`: `▸ ◎ goal · <condition> ·
    /// working | not met yet`, then `✓ goal · … · achieved` (or `◎ goal · … · stopped at its
    /// limit, not met`, [`goal_words`]) until the next prompt. Hovering shows
    /// the condition and the checker's last reason (cut at [`GOAL_CARD_H`]); a click opens them
    /// under the strip (`▾`, scrolling past [`GOAL_CARD_H`]) and a second click minimizes it again.
    fn goal_strip(&self, cx: &mut Context<Self>) -> Option<Div> {
        let g = self.goal.as_ref()?;
        let (mark, colour, verdict) = goal_words(g)?;
        // the strip says it stopped at its limit: the card gives the checker's reason alone
        let card = (g.condition.clone(), g.said().map(str::to_owned));
        let row = div()
            .id("goal")
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(24.))
            .px(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(panel()))
            .when(self.goal_open, |d| d.bg(panel()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.goal_open = !this.goal_open;
                cx.notify();
            }))
            .tooltip(move |window, cx| {
                let card = card.clone();
                Tooltip::element(move |_, _| {
                    goal_card(&card.0, card.1.as_deref())
                        .max_h(px(GOAL_CARD_H))
                        .overflow_hidden()
                })
                .build(window, cx)
            })
            .child(
                div()
                    .flex_none()
                    .child(if self.goal_open { "▾" } else { "▸" }),
            )
            .child(div().flex_none().text_color(colour).child(mark))
            .child(div().flex_none().child("goal ·"))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(ink())
                    .child(g.condition.replace('\n', " ")),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(if g.state == GoalState::Met {
                        colour
                    } else {
                        muted()
                    })
                    .child(format!("· {verdict}")),
            );
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(Rgba { a: 0.16, ..ink() })
                .bg(paper())
                .font_family(FONT_MONO)
                .text_size(px(11.))
                .text_color(muted())
                .overflow_hidden()
                .child(row)
                .when(self.goal_open, |d| {
                    d.child(
                        div()
                            .id("goal-card")
                            .max_h(px(GOAL_CARD_H))
                            .overflow_y_scroll()
                            .child(goal_card(&g.condition, g.said()).px(px(6.)).pb(px(6.))),
                    )
                }),
        )
    }

    /// The prompts of the session shown that are on their way; a redraw is set for when the next
    /// one runs out, and the list follows the end again when one is added.
    fn sent_now(&mut self, cx: &mut Context<Self>) -> Vec<Sent> {
        let (Some(sid), Some(net)) = (self.items.sid(), self.net.clone()) else {
            return Vec::new();
        };
        let now = Instant::now();
        let outbox = &net.read(cx).model.outbox;
        let sent: Vec<Sent> = outbox.shown(sid, now).cloned().collect();
        let expiry = outbox.next_expiry(sid, now);
        if sent != self.sent {
            if sent.iter().any(|s| !self.sent.iter().any(|o| o.op == s.op)) {
                self.follow(cx);
            }
            self.sent_timer = expiry.map(|at| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(at.saturating_duration_since(Instant::now()))
                        .await;
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
            });
        }
        sent
    }
}

impl Render for Transcript {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.unseen.is_some() && self.list.is_following_tail() {
            self.seen();
        }
        if self.unseen.is_some() {
            // The list takes up following again while it is laid out, after this render: look
            // once more when the frame is done, so the pill goes when the user is back at the end.
            let this = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                this.update(cx, |t, cx| {
                    if t.list.is_following_tail() {
                        t.seen();
                        cx.notify();
                    }
                })
                .ok();
            });
        }
        self.glide_step(window);
        self.chips = agents::chips(&self.items);
        self.tasks = self.tasks_now(cx);
        // the task on show is gone (it ended, or was stopped): so is its output
        if let Some((id, _)) = &self.task_open {
            if !self.tasks.iter().any(|t| t.task_id == *id) {
                self.close_task();
            }
        }
        // a task's end row may be a blob (a background Agent's long answer): fetched, so the
        // chip of an agent that stopped goes even when its row is not on screen
        let wanted: Vec<_> = self
            .items
            .iter()
            .filter(|e| e.item.kind == ItemKind::Event)
            .filter_map(|e| self.items.wants_blob(e))
            .collect();
        for hash in wanted {
            self.fetch_blob(hash, cx);
        }
        let compacting = self.compacting_now(cx);
        if compacting != self.compacting {
            let last = self.layout.rows.len();
            self.list.remeasure_items(last..last + 1);
        }
        self.compacting = compacting;
        let working = self.working_line(cx);
        let sent = self.sent_now(cx);
        if working.is_some() != self.working.is_some() || sent != self.sent {
            let last = self.layout.rows.len();
            self.list.remeasure_items(last..last + 1);
        }
        self.working = working;
        self.sent = sent;
        let pill = self.pill(window, cx);
        let strip = self.strip(cx);
        let goal_strip = self.goal_strip(cx);
        let mcp_panel = self.mcp_panel(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(paper())
            .track_focus(&self.focus)
            // A click gives the transcript the keyboard unless a text field has it: a click on a
            // row must not take it from the composer. This listener runs after the fields in the
            // rows (a question's answer box takes the keyboard when the click reaches it) and
            // before gpui's own focus-on-click for this element, which it cancels.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, cx| {
                    if window.has_focused_input(cx) {
                        window.prevent_default();
                    }
                }),
            )
            .on_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        list(
                            self.list.clone(),
                            cx.processor(|this, ix, window, cx| this.row(ix, window, cx)),
                        )
                        .size_full()
                        .pt(px(6.))
                        .pb(px(10.)),
                    )
                    .child(Scrollbar::vertical(&self.list))
                    .when(self.layout.rows.is_empty() && self.sent.is_empty(), |d| {
                        d.child(self.hint())
                    })
                    .children(pill)
                    .when_some(self.note.clone(), |d, note| {
                        d.child(
                            ruled(
                                div()
                                    .id("note")
                                    .absolute()
                                    .bottom(px(8.))
                                    .left(px(12.))
                                    .max_w(relative(0.8))
                                    .px(px(8.))
                                    .py(px(3.))
                                    .bg(paper())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.note = None;
                                        cx.notify();
                                    })),
                            )
                            .child(meta(note).text_color(bad())),
                        )
                    }),
            )
            .children(strip)
            .children(goal_strip)
            .children(mcp_panel)
            .child(self.ctx.clone())
    }
}

/// The strip's mark, its colour and its verdict for a goal; none once it is cleared. A goal that
/// only its own limit ended (Claude Code 2.1.354) never gets the tick or the colour of one met.
fn goal_words(g: &Goal) -> Option<(&'static str, Rgba, &'static str)> {
    Some(match g.state {
        GoalState::Active => ("◎", goal(), "working"),
        GoalState::NotMet => ("◎", goal(), "not met yet"),
        GoalState::Met if g.stopped_short() => ("◎", goal(), "stopped at its limit, not met"),
        GoalState::Met => ("✓", goal_met(), "achieved"),
        GoalState::Cleared => return None,
    })
}

/// A goal's whole condition and the checker's last reason: the strip's tooltip, and what a click
/// on it keeps on show.
fn goal_card(condition: &str, reason: Option<&str>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(6.))
        .max_w(px(520.))
        .bg(paper())
        .font_family(FONT_MONO)
        .text_size(px(11.))
        .text_color(ink())
        .child(condition.to_owned())
        .when_some(reason, |d, r| {
            d.child(div().text_color(muted()).child(r.to_owned()))
        })
}

/// Unix ms now.
pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::state::GOAL_STOPPED;

    #[test]
    fn the_goal_strip_never_calls_a_goal_its_limit_ended_achieved() {
        let words = |state, reason: Option<&str>| {
            goal_words(&Goal {
                condition: "c".into(),
                state,
                reason: reason.map(str::to_owned),
            })
        };
        assert_eq!(
            words(GoalState::Active, None),
            Some(("◎", goal(), "working"))
        );
        assert_eq!(
            words(GoalState::NotMet, Some("r")),
            Some(("◎", goal(), "not met yet"))
        );
        assert_eq!(
            words(GoalState::Met, Some("r")),
            Some(("✓", goal_met(), "achieved"))
        );
        let stopped = format!("{GOAL_STOPPED}the 2-turn limit was reached");
        assert_eq!(
            words(GoalState::Met, Some(&stopped)),
            Some(("◎", goal(), "stopped at its limit, not met"))
        );
        assert_eq!(words(GoalState::Cleared, None), None);
    }
}
