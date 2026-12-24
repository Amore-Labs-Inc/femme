//! The org in the centre of the window: the select screen (`view/select.rs`), where the user picks
//! who to talk to, and the versus screen (`view/versus.rs`), where a pair of co-leads answers side
//! by side. One view with a page; closed, it leaves the centre to the chat on show.

mod round;
mod select;
pub mod tree;
mod versus;

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use femme_proto::{Id, Sid};
use gpui::{
    div, px, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle, SharedString, Size,
    Styled as _, Subscription, Task, Window,
};
use serde_json::json;

use super::model::{Person, Place, Stage};
use super::{head, Org};
use crate::composer::{say, Composer};
use crate::net::Net;
use crate::theme::{bad, paper, BODY_SIZE};
use crate::ui::ruled;
use tree::{Cursor, Dir};

/// How long the pointer rests on a person before the cursor goes there: a pointer on its way to the
/// branches crosses other people's boxes.
const REST: Duration = Duration::from_millis(90);
/// How long `ROUND 2` and `FIGHT!` stay.
const BANNER: Duration = Duration::from_millis(1100);

/// What the shell is told.
pub enum OrgEvent {
    /// Show this chat; the org has closed.
    Show(Sid),
    /// The org has closed; the centre is the chat's again.
    Closed,
    /// The versus screen has taken the centre: its composer should have the keyboard.
    Page,
    /// The view moves over to another person: what comes next slides in from this side (1: the
    /// right, -1: the left).
    Shift(f32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    Closed,
    Select,
    /// The pair with this id.
    Versus(String),
}

/// The org's view of the centre.
pub struct OrgView {
    org: Entity<Org>,
    net: Option<Entity<Net>>,
    page: Page,
    cursor: Cursor,
    focus: FocusHandle,
    /// The versus screen's message box; made when the first pair is opened.
    composer: Option<Entity<Composer>>,
    dictation: Option<Entity<crate::dictation::Dictation>>,
    /// The size the page was last laid out in.
    size: Rc<Cell<Size<gpui::Pixels>>>,
    branches: ScrollHandle,
    rounds: ScrollHandle,
    /// The newest round the user has seen, how far it was and how many notes it had: a change moves
    /// the view and may raise a banner.
    seen: Option<(String, Stage, usize)>,
    /// Frames for which the rounds still go to the news. A round that has just grown is measured one
    /// frame before it can be scrolled to.
    follow: u8,
    banner: Option<(Instant, SharedString)>,
    /// Rounds whose `peek`, `fight` or `run` is on its way: their buttons are off.
    busy: HashSet<String>,
    /// The person being opened: their seat is being given a chat.
    opening: Option<Task<()>>,
    resting: Option<Task<()>>,
    /// Redraws at the next frame of the heads' animation.
    beat: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OrgEvent> for OrgView {}

impl OrgView {
    /// A closed view over `org`; `net` is what the versus screen's composer uploads through.
    pub fn new(org: Entity<Org>, net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        let mut subs = vec![cx.observe(&org, |t, _, cx| t.org_changed(cx))];
        if let Some(net) = &net {
            // The branches' names and dots are the model's.
            subs.push(cx.observe(net, |t, _, cx| {
                if t.page == Page::Select {
                    cx.notify();
                }
            }));
        }
        OrgView {
            org,
            net,
            page: Page::Closed,
            cursor: Cursor::default(),
            focus: cx.focus_handle(),
            composer: None,
            dictation: None,
            size: Rc::default(),
            branches: ScrollHandle::new(),
            rounds: ScrollHandle::new(),
            seen: None,
            follow: 0,
            banner: None,
            busy: HashSet::new(),
            opening: None,
            resting: None,
            beat: None,
            _subs: subs,
        }
    }

    /// The dictation switch, for the versus screen's composer.
    pub(crate) fn set_dictation(&mut self, dictation: Entity<crate::dictation::Dictation>) {
        self.dictation = Some(dictation);
    }

    /// Whether the org has the centre.
    pub fn is_open(&self) -> bool {
        self.page != Page::Closed
    }

    /// The pair on the versus screen, by id.
    pub fn pair(&self) -> Option<&str> {
        match &self.page {
            Page::Versus(id) => Some(id),
            _ => None,
        }
    }

    /// The versus screen's message box while it is on show: what a drawing goes to.
    pub(crate) fn message_box(&self) -> Option<&Entity<Composer>> {
        self.composer.as_ref().filter(|_| self.pair().is_some())
    }

    /// Opens the select screen with the cursor on the person `sid` belongs to.
    pub fn select(&mut self, sid: Option<Sid>, cx: &mut Context<Self>) {
        crate::usage::used("org: select screen", cx);
        self.org.update(cx, |o, cx| o.calm(cx));
        let org = self.org.read(cx).data();
        let at = org.and_then(|o| {
            let mine = sid.and_then(|s| o.place(s)).map(Place::person);
            mine.or_else(|| o.ranks().1.first().copied())
                .or(o.people.first())
        });
        if let Some(p) = at {
            let to = Cursor::on(&p.id);
            self.point_at(to);
        }
        self.page = Page::Select;
        cx.notify();
    }

    /// Goes to person `id`: the versus screen of a pair, or the chat of somebody with one seat.
    pub fn go_to(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(person) = self.org.read(cx).data().and_then(|o| o.person(id)).cloned() else {
            return;
        };
        self.point_at(Cursor::on(id));
        if person.is_pair() {
            return self.show_pair(&person, cx);
        }
        let known = person.seats.first().and_then(|s| s.sid);
        if let Some(sid) = known {
            self.leave_for(sid, cx);
        }
        // A seat with no chat gets one, and one whose chat was closed a new one.
        let asked = self.org.update(cx, |o, cx| o.open(id, cx));
        self.opening = Some(cx.spawn(async move |this, cx| {
            let first = asked.await.ok().and_then(|sids| sids.first().copied());
            this.update(cx, |t, cx| {
                if let Some(sid) = first.filter(|_| first != known) {
                    t.leave_for(sid, cx);
                }
            })
            .ok();
        }));
    }

    /// [`Self::go_to`] from the chat `from` (`None`: from the pair on show): the view slides over
    /// in the direction the person stands in.
    pub fn move_to(&mut self, from: Option<Sid>, id: &str, cx: &mut Context<Self>) {
        let side = self.org.read(cx).data().map_or(1., |org| {
            let here = from
                .and_then(|sid| org.place(sid).map(|p| p.person().id.as_str()))
                .or(self.pair());
            let at = |id: &str| org.people.iter().position(|p| p.id == id);
            if here.and_then(at) > at(id) {
                -1.
            } else {
                1.
            }
        });
        cx.emit(OrgEvent::Shift(side));
        self.go_to(id, cx);
    }

    fn show_pair(&mut self, person: &Person, cx: &mut Context<Self>) {
        crate::usage::used("org: versus screen", cx);
        self.org.update(cx, |o, cx| o.calm(cx));
        if person.seats.iter().any(|s| s.sid.is_none()) {
            let asked = self.org.update(cx, |o, cx| o.open(&person.id, cx));
            self.opening = Some(cx.spawn(async move |_, _| {
                asked.await.ok();
            }));
        }
        let composer = self
            .composer
            .get_or_insert_with(|| cx.new(|cx| Composer::new(self.net.clone(), cx)))
            .clone();
        let (org, to) = (self.org.clone(), person.id.clone());
        let hand_over: say::Say = Rc::new(move |text, files, cx| {
            let files: Vec<_> = files.iter().map(say::file_json).collect();
            let body = json!({"person": to, "text": text, "files": files});
            org.update(cx, |o, cx| {
                let sent = o.post("say", body, cx);
                cx.spawn(async move |_, _| sent.await.map(|_| ()))
            })
        });
        let dictation = self.dictation.clone();
        composer.update(cx, |c, cx| {
            if let Some(d) = dictation {
                c.set_dictation(d);
            }
            c.set_say(draft_id(&person.id), hand_over, cx);
        });
        self.page = Page::Versus(person.id.clone());
        self.banner = None;
        self.seen = None;
        self.org_changed(cx);
        cx.emit(OrgEvent::Page);
        cx.notify();
    }

    /// Closes the org and has the shell show `sid`.
    fn leave_for(&mut self, sid: Sid, cx: &mut Context<Self>) {
        self.page = Page::Closed;
        cx.emit(OrgEvent::Show(sid));
        cx.notify();
    }

    /// Gives the centre back to the chat on show. False when it already had it.
    pub fn close(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_open() {
            return false;
        }
        self.page = Page::Closed;
        self.opening = None;
        cx.emit(OrgEvent::Closed);
        cx.notify();
        true
    }

    /// Esc: from the versus screen back to the select screen, from there back to the chat.
    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.page, Page::Select) {
            Page::Versus(id) => {
                self.point_at(Cursor::on(&id));
                window.focus(&self.focus, cx);
                cx.notify();
            }
            _ => {
                self.close(cx);
            }
        }
    }

    /// New data: the versus screen goes to a round that is new or has moved on, with its banner.
    fn org_changed(&mut self, cx: &mut Context<Self>) {
        if let (Page::Versus(id), Some(org)) = (&self.page, self.org.read(cx).data()) {
            let rounds = org.rounds_of(id);
            let now = rounds
                .last()
                .map(|r| (r.id.clone(), r.stage, r.notes.len()));
            if now != self.seen {
                let first = self.seen.is_none();
                let new = now.as_ref().map(|n| &n.0) != self.seen.as_ref().map(|s| &s.0);
                let word = match &now {
                    Some((_, Stage::Fight, _)) => Some("FIGHT!".into()),
                    Some(_) if new => Some(format!("ROUND {}", rounds.len())),
                    _ => None,
                };
                // What was there when the screen opened is not news.
                self.banner = word
                    .filter(|_| !first && still_motion(cx).is_none())
                    .map(|w| (Instant::now(), w.into()));
                self.follow = 3;
                self.seen = now;
            }
        }
        if self.is_open() {
            cx.notify();
        }
    }

    /// Brings the news into view: the top of the newest round, or its notes, which stand under it.
    /// With no news, rounds that stand at their end stay there while they grow: the buttons are there.
    fn follow(&mut self, rounds: usize, window: &mut Window) {
        if self.follow == 0 {
            let below = self.rounds.max_offset().y + self.rounds.offset().y;
            if below <= px(2.) {
                self.rounds.scroll_to_bottom();
            }
            return;
        }
        self.follow -= 1;
        match &self.seen {
            Some((_, _, notes)) if *notes > 0 => self.rounds.scroll_to_bottom(),
            _ => self.rounds.scroll_to_top_of_item(rounds.saturating_sub(1)),
        }
        window.request_animation_frame();
    }

    /// Which frame the heads are in; with a head that moves, the next one is asked for.
    fn frame(&mut self, moving: bool, cx: &mut Context<Self>) -> bool {
        if !moving || still_motion(cx).is_some() {
            return false;
        }
        if self.beat.is_none() {
            self.beat = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(head::next_beat(head::BEAT))
                    .await;
                this.update(cx, |t, cx| {
                    t.beat = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        head::beat(head::BEAT)
    }

    /// Sends one of a round's actions; its buttons are off until it is answered.
    fn act(
        &mut self,
        what: &'static str,
        round: &str,
        body: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if !self.busy.insert(round.to_owned()) {
            return;
        }
        let sent = self.org.update(cx, |o, cx| o.post(what, body, cx));
        let round = round.to_owned();
        cx.spawn(async move |this, cx| {
            sent.await.ok();
            this.update(cx, |t, cx| {
                t.busy.remove(&round);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Moves the cursor; somebody else's branches are shown from their first one.
    fn point_at(&mut self, to: Cursor) {
        if to.person != self.cursor.person {
            self.branches.set_offset(gpui::Point::default());
        }
        self.cursor = to;
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if k.modifiers.modified() || self.page != Page::Select {
            return;
        }
        let dir = match k.key.as_str() {
            "left" => Dir::Left,
            "right" => Dir::Right,
            "up" => Dir::Up,
            "down" => Dir::Down,
            "enter" => {
                self.enter(cx);
                return cx.stop_propagation();
            }
            "escape" => {
                self.back(window, cx);
                return cx.stop_propagation();
            }
            _ => return,
        };
        let per_row = self.branches_per_row();
        if let Some(org) = self.org.read(cx).data() {
            let to = self.cursor.step(org, dir, per_row);
            self.point_at(to);
            if let Some(b) = self.cursor.branch {
                self.branches.scroll_to_item(b / per_row);
            }
        }
        self.resting = None;
        cx.stop_propagation();
        cx.notify();
    }

    /// Enter: the branch under the cursor, else the person.
    fn enter(&mut self, cx: &mut Context<Self>) {
        let Cursor { person, branch } = self.cursor.clone();
        let sid = branch.and_then(|b| {
            let org = self.org.read(cx).data()?;
            org.person(&person)?.branches.get(b).copied()
        });
        match sid {
            Some(sid) => self.leave_for(sid, cx),
            None => self.go_to(&person, cx),
        }
    }

    /// The pointer came to rest on `person` (or left): the cursor follows after a moment.
    fn rest_on(&mut self, person: String, on: bool, cx: &mut Context<Self>) {
        self.resting = on.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REST).await;
                this.update(cx, |t, cx| {
                    if t.cursor.person != person {
                        t.point_at(Cursor::on(&person));
                        cx.notify();
                    }
                })
                .ok();
            })
        });
    }
}

/// Why the last action did not work, in a line of its own.
fn trouble(why: String) -> gpui::Div {
    ruled(div().flex_none().bg(paper()).px(px(10.)).py(px(4.)))
        .text_size(BODY_SIZE)
        .text_color(bad())
        .child(why)
}

/// `Some` when nothing should move: the system's "reduce motion", or low power.
fn still_motion(cx: &App) -> Option<()> {
    (cx.reduce_motion() || crate::power::low()).then_some(())
}

/// The id a pair's draft is kept under: no session has it, and it is the same after a restart.
fn draft_id(person: &str) -> Sid {
    let hash = person.bytes().fold(0x6c62_272e_07bb_0142_u128, |h, b| {
        (h ^ u128::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    // The top bits are a ULID's time: all ones is a day no session was made on.
    Id(hash | (0x7fff_ffff_ffff << 80))
}

impl Focusable for OrgView {
    /// The message box on the versus screen, the stage itself on the select screen.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.message_box() {
            Some(composer) => composer.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl Render for OrgView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.page.clone() {
            Page::Closed => gpui::Empty.into_any_element(),
            Page::Select => self.select_page(window, cx),
            Page::Versus(id) => self.versus_page(&id, window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pair_keeps_its_own_draft_and_always_the_same_one() {
        assert_eq!(draft_id("femme"), draft_id("femme"));
        assert_ne!(draft_id("femme"), draft_id("inference"));
        assert_eq!(draft_id("femme").0 >> 80, 0x7fff_ffff_ffff);
    }
}
