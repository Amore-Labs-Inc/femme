//! The select screen as a picture ([`crate::org::scene`]): everybody at their tables in a painted
//! house, in place of the tree wherever there is room for it. What can be done here is what can be
//! done on the tree: point, open, file a chat, go through somebody's branches.
//!
//! The pictures are made in the background when the screen opens and given back when it goes
//! ([`OrgView::put_away`]). Who moves and when is the conductor's ([`clock`]). The only timer is the one
//! a drawn frame sets for the next change, so a screen that is not drawn has none.

use std::sync::Arc;
use std::time::{Duration, Instant};

use femme_proto::Sid;
use gpui::{
    div, px, AnyElement, App, AppContext as _, Context, InteractiveElement as _, IntoElement,
    KeyBinding, ParentElement as _, RenderImage, Styled as _, Subscription, Task, Window,
};

use super::tree::{Cursor, Dir};
use super::{still_motion, OrgView, Page};
use crate::org::fixture::branch_look;
use crate::org::model::{Org, SeatState};
use crate::org::scene::art::{self, Art};
use crate::org::scene::clock::{self, Conductor, Who};
use crate::org::scene::lay::{painted, Lay, Put};
use crate::org::scene::places::{self, Body, Table};
use crate::org::scene::walk::{self, At};
use crate::org::scene::{key, pick, Cut, Frame, Spot, What};
use crate::theme::{GUTTER, RULE};
use crate::ui::ruled;

mod over;
#[cfg(test)]
mod tests;

mod keys {
    gpui::actions!(org_scene, [NextAtTable, PrevAtTable]);
}
use keys::{NextAtTable, PrevAtTable};

/// The key context of the picture: Tab goes round a table there.
const CONTEXT: &str = "OrgScene";
/// Height of the title bar over the picture, and of the line under it.
const TITLE: f32 = 34.;
const LINE: f32 = 40.;
/// The line takes a second row in a page narrower than this, or a pair's words would be cut off.
const LINE_WIDE: f32 = 1200.;
/// Height a word about trouble takes.
const TROUBLE: f32 = 32.;

/// Binds Tab and Shift+Tab for the picture.
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NextAtTable, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PrevAtTable, Some(CONTEXT)),
    ]);
}

/// What the select screen keeps while it shows a picture.
pub(super) struct House {
    /// The scene the user has picked; `None` leaves it to the clock.
    picked: Option<String>,
    /// The scene on show. It does not change while the screen is open.
    name: Option<&'static str>,
    pub(super) art: Option<Art>,
    /// It could not be read: the tree is shown until the screen is opened again.
    broken: bool,
    /// The seats of an org this scene had no place for: with the same ones it is not tried again.
    misfit: Option<Vec<String>>,
    /// The step the pictures are being made for.
    want: Option<u32>,
    making: Option<Task<()>>,
    pub(super) table: Table,
    /// The clock of everything that moves, and who says what does. There as long as the pictures are.
    since: Instant,
    conductor: Option<Conductor>,
    /// The timer of the picture's next change. It goes with the pictures.
    beat: Option<Task<()>>,
    /// Hears when the window is hidden and shown again.
    seen: Option<Subscription>,
    /// The cursor is on the count of those without a place.
    more: bool,
    /// The person the open list is of.
    list_of: Option<String>,
    /// The list of somebody's branches is open over the picture.
    pub(super) listed: bool,
    /// The worker under the pointer.
    hover: Option<Sid>,
    /// At whose table a chat is being held, and the layer that says so.
    over: Option<(usize, String)>,
    /// Something covers the whole window: nothing moves.
    covered: bool,
    /// Pictures the window still has. gpui frees them only with the window in hand.
    retired: Vec<Arc<RenderImage>>,
}

/// Height of the line under a picture `wide` px across.
fn line_high(wide: f32) -> f32 {
    if wide < LINE_WIDE {
        LINE + 24.
    } else {
        LINE
    }
}

impl House {
    pub(super) fn new() -> Self {
        House {
            // A test must not read what the user has picked, nor go by the hour.
            picked: if cfg!(test) {
                Some("bento".to_owned())
            } else {
                pick::load()
            },
            name: None,
            art: None,
            broken: false,
            misfit: None,
            want: None,
            making: None,
            table: Table::default(),
            since: Instant::now(),
            conductor: None,
            beat: None,
            seen: None,
            more: false,
            list_of: None,
            listed: false,
            hover: None,
            over: None,
            covered: false,
            retired: Vec::new(),
        }
    }

    /// The pictures go, and their timer; the next opening starts from nothing.
    fn leave(&mut self) {
        self.drop_art();
        self.name = None;
        self.broken = false;
        self.misfit = None;
        self.table = Table::default();
        self.more = false;
        self.close_list();
        self.hover = None;
        self.over = None;
    }

    /// Closes the open list; whether there was one.
    pub(super) fn close_list(&mut self) -> bool {
        self.list_of = None;
        std::mem::take(&mut self.listed)
    }

    fn drop_art(&mut self) {
        self.want = None;
        self.making = None;
        self.conductor = None;
        self.beat = None;
        self.seen = None;
        self.retire();
    }

    fn retire(&mut self) {
        if let Some(art) = self.art.take() {
            self.retired.extend(art.into_images());
        }
    }

    fn give_back(&mut self, window: &mut Window, cx: &mut App) {
        for image in self.retired.drain(..) {
            cx.drop_image(image, Some(window));
        }
    }

    /// The milliseconds since the pictures came, by the clock the timers go by.
    fn now(&self, cx: &App) -> u64 {
        let now = cx.background_executor().now();
        now.saturating_duration_since(self.since).as_millis() as u64
    }

    /// The first pictures are being made: neither the tree nor the picture is on the screen.
    pub(super) fn is_coming(&self) -> bool {
        self.art.is_none() && self.want.is_some()
    }

    /// Whether the keys and the screen are the picture's, not the tree's.
    pub(super) fn is_up(&self) -> bool {
        self.art.is_some()
    }
}

impl OrgView {
    /// The select screen as a picture; `None` where the tree has to do: too little room, a scene that
    /// cannot be read, somebody the scene has no place for.
    pub(super) fn scene_page(
        &mut self,
        org: &Org,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (wide, high) = self.page_size(window);
        let trouble = self.org.read(cx).trouble().map(str::to_owned);
        let rule = 2. * f32::from(RULE);
        let wide = wide - rule;
        let line = line_high(wide);
        let taken = TITLE + line + 2. * f32::from(GUTTER);
        let gone = trouble.as_ref().map_or(0., |_| TROUBLE + f32::from(GUTTER));
        let high = high - taken - gone - rule;
        let scale = window.scale_factor();
        let step = places::step(wide, high, scale).filter(|_| !self.house.broken);
        let h = &mut self.house;
        let held = h.art.as_ref().map(|a| a.scene.holds(org));
        if let Some(Err(why)) = held {
            let scene = h.name.unwrap_or("?");
            eprintln!("femme-desktop: org scene {scene}: {why}; the tree is shown");
            h.misfit = Some(seats(org));
        } else if h.misfit.as_ref().is_some_and(|m| *m != seats(org)) {
            h.misfit = None;
        }
        let (Some(step), None) = (step, &h.misfit) else {
            self.no_picture(window, cx);
            return None;
        };
        self.furnish(step, org, cx);
        if self.house.broken {
            return None;
        }
        if self.house.misfit.is_some() {
            self.no_picture(window, cx);
            return None;
        }
        self.sit_down(org, cx);
        // The open list is the person's it was opened for: it closes when they are gone.
        let gone = self
            .house
            .list_of
            .as_deref()
            .is_some_and(|p| org.person(p).is_none());
        if gone {
            self.house.close_list();
        }
        if !cx.has_active_drag() {
            self.house.over = None;
        }
        let mut stage =
            ruled(div().relative().flex_none().w_full().overflow_hidden()).h(px(high + rule));
        if let Some(art) = &self.house.art {
            let lay = Lay::new(art.scene.size, art.step, wide, high, scale);
            let ground = art.ground;
            let still = self.still(cx) || !window.is_visible();
            let (puts, wait) = self.pictures(org, still, cx);
            self.wake(wait, cx);
            self.watch(window, cx);
            stage = stage
                .bg(ground)
                .child(painted(puts, lay))
                .children(self.hits(org, lay, cx))
                .children(self.names(org, lay, wide, high, cx))
                .children(self.counts_left(org, lay, cx))
                .children(self.list(org, high, cx));
        }
        self.house.give_back(window, cx);
        let picked = org.person(&self.cursor.person);
        let page = div()
            .id("org-scene")
            .key_context(CONTEXT)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(GUTTER)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|t, _: &NextAtTable, _, cx| t.tab(false, cx)))
            .on_action(cx.listener(|t, _: &PrevAtTable, _, cx| t.tab(true, cx)))
            .child(self.measure(cx))
            .child(self.header(
                "arrows move · tab their chats · enter talks · esc goes back",
                self.scene_switch(cx),
                cx,
            ))
            .children(trouble.map(super::trouble))
            .child(stage)
            .children(picked.map(|p| self.line(p, line, cx)));
        Some(page.into_any_element())
    }

    /// The page shows something else for now: the pictures go, and so does their timer.
    pub(super) fn no_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.house.drop_art();
        self.house.close_list();
        self.house.give_back(window, cx);
    }

    /// Makes sure the pictures are there, or on their way, at `step` device pixels to an art pixel.
    fn furnish(&mut self, step: u32, org: &Org, cx: &mut Context<Self>) {
        let h = &mut self.house;
        if h.want == Some(step)
            || h.want.is_none() && h.art.as_ref().is_some_and(|a| a.step == step)
        {
            return;
        }
        let name = h.name.or_else(|| {
            let have = pick::have();
            pick::choose(h.picked.as_deref(), pick::Local::now(), &have)
        });
        let Some(files) = name.and_then(pick::files) else {
            h.broken = true;
            return;
        };
        // A scene that cannot show this org is known from its file: nothing is decoded for it.
        if let Err(why) = art::fits(files, org) {
            eprintln!(
                "femme-desktop: org scene {}: {why}; the tree is shown",
                name.unwrap_or("?")
            );
            h.misfit = Some(seats(org));
            return;
        }
        (h.name, h.want) = (name, Some(step));
        // Made on a thread of its own, which ends with the load: the memory a load takes goes back
        // with that thread, not with whichever worker of the pool happened to make it. The pool's
        // worker only waits for it.
        let made = cx.background_spawn(async move {
            let job = std::thread::Builder::new()
                .name("org-scene-art".to_owned())
                .spawn(move || Art::load(files, step));
            match job {
                Ok(job) => job
                    .join()
                    .unwrap_or_else(|_| Err("the pictures were not made".to_owned())),
                Err(e) => Err(format!("no thread for the pictures: {e}")),
            }
        });
        h.making = Some(cx.spawn(async move |this, cx| {
            let made = made.await;
            this.update(cx, |t, cx| t.furnished(made, cx)).ok();
        }));
    }

    fn furnished(&mut self, made: Result<Art, String>, cx: &mut Context<Self>) {
        if self.page != Page::Select {
            return;
        }
        let h = &mut self.house;
        h.want = None;
        // Until now the old ones were shown, at their own size.
        h.retire();
        match made {
            Ok(art) => {
                if h.conductor.is_none() {
                    h.conductor = Some(Conductor::new(&art.scene, clock_seed()));
                    h.since = cx.background_executor().now();
                }
                h.art = Some(art);
            }
            Err(why) => {
                eprintln!("femme-desktop: org scene {}: {why}", h.name.unwrap_or("?"));
                h.broken = true;
            }
        }
        cx.notify();
    }

    /// Called by the shell each time it draws, with the window in hand: gives the pictures back once
    /// the select screen is not what the centre shows, and stops what moves while something covers it.
    pub(crate) fn put_away(
        &mut self,
        shown: bool,
        covered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.house.covered = covered;
        if !shown || self.page != Page::Select {
            self.house.leave();
        }
        self.house.give_back(window, cx);
    }

    /// Nothing moves now: the user or the machine wants it so, something covers the picture, or a
    /// list is open over it.
    fn still(&self, cx: &App) -> bool {
        still_motion(cx).is_some() || self.house.covered || self.house.listed
    }

    /// Redraws in `wait` ms, when the picture changes next. A redraw for another reason shows what is
    /// due by then, so only the last one asked for counts.
    fn wake(&mut self, wait: u64, cx: &mut Context<Self>) {
        self.house.beat = (wait != clock::NEVER).then(|| {
            let wait = Duration::from_millis(wait.max(1));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
        });
    }

    /// A hidden window has no timer; shown again it is drawn, and that sets the next one.
    fn watch(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.house.seen.is_some() {
            return;
        }
        let me = cx.weak_entity();
        self.house.seen = Some(window.observe_window_visibility(move |_, _, cx| {
            me.update(cx, |t, cx| {
                t.house.beat = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// What a branch is drawn as: its engine, and what it is doing.
    fn worker(&self, sid: Sid, cx: &App) -> (&'static str, SeatState) {
        let net = self.net.as_ref();
        match net.and_then(|n| n.read(cx).model.sessions.get(&sid)) {
            Some(s) => (places::engine(s.agent), places::state(Some(s))),
            None => match branch_look(sid) {
                Some((agent, state)) => (places::engine(agent), state),
                None => ("other", places::state(None)),
            },
        }
    }

    /// The engine a manager's chat runs on; when the chat is not there, the one its model is of.
    fn runs(&self, seat: &crate::org::model::Seat, cx: &App) -> &'static str {
        let net = self.net.as_ref().map(|n| &n.read(cx).model.sessions);
        match net.and_then(|all| all.get(&seat.sid?)) {
            Some(chat) => places::engine(chat.agent),
            None => places::engine_of(&seat.model),
        }
    }

    /// Gives every worker a place, as far as there are any.
    fn sit_down(&mut self, org: &Org, cx: &App) {
        let Some(art) = &self.house.art else {
            return;
        };
        let mut table = std::mem::take(&mut self.house.table);
        table.keep(&org.people);
        for p in &org.people {
            let places = art.scene.groups.get(&p.id).map_or(0, |g| g.slots.len());
            table.seat(p, places, |sid| self.worker(sid, cx).1);
        }
        self.house.table = table;
    }

    /// Where the cursor is in the picture.
    fn at(&self, org: &Org) -> At {
        let person = self.cursor.person.clone();
        if self.house.more {
            return At::More(person);
        }
        let of = org.person(&person);
        let sid = self
            .cursor
            .branch
            .and_then(|b| of?.branches.get(b).copied());
        match sid {
            None => At::Person(person),
            Some(sid) if self.house.table.place(&person, sid).is_some() => At::Worker(person, sid),
            Some(_) => At::More(person),
        }
    }

    fn go(&mut self, to: At, org: &Org) {
        let mut cursor = Cursor::on(to.person());
        if let At::Worker(p, sid) = &to {
            let all = org.person(p).map(|p| p.branches.as_slice());
            cursor.branch = all.and_then(|b| b.iter().position(|b| b == sid));
        }
        self.point_at(cursor);
        self.house.more = matches!(to, At::More(_));
    }

    /// An arrow key in the picture. False when it is the open list's to take, or the tree's.
    pub(super) fn arrow(&mut self, dir: Dir, cx: &mut Context<Self>) -> bool {
        if self.house.listed {
            // Up from the list's first row goes back to the count it hangs on.
            if dir == Dir::Up
                && self
                    .cursor
                    .branch
                    .is_none_or(|b| b < self.branches_per_row())
            {
                self.shut_list();
                return true;
            }
            return false;
        }
        let Some(org) = self.org.read(cx).data().cloned() else {
            return false;
        };
        let Some(art) = &self.house.art else {
            return false;
        };
        let (at, table) = (self.at(&org), &self.house.table);
        if dir == Dir::Down && walk::at_the_bottom(&art.scene, &org, table, &at) {
            let person = at.person().to_owned();
            if org.person(&person).is_some_and(|p| !p.branches.is_empty()) {
                self.open_list(&person, cx);
            }
            return true;
        }
        let to = walk::arrow(&art.scene, &org, table, &at, dir);
        self.go(to, &org);
        true
    }

    fn tab(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(org) = self.org.read(cx).data().cloned() else {
            return;
        };
        self.house.close_list();
        if let Some(art) = &self.house.art {
            let to = walk::tab(&art.scene, &org, &self.house.table, &self.at(&org), back);
            self.go(to, &org);
        }
        self.resting = None;
        cx.notify();
    }

    /// Enter on a lit count: the list opens, whichever way the count is lit (the cursor on it now, or
    /// the pointer resting there). False when the cursor is on somebody.
    pub(super) fn enter_more(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(org) = self.org.read(cx).data().cloned() else {
            return false;
        };
        let lit = self.house.more || matches!(self.at(&org), At::More(_));
        if !self.house.is_up() || self.house.listed || !lit {
            return false;
        }
        let person = self.cursor.person.clone();
        self.open_list(&person, cx);
        true
    }

    fn open_list(&mut self, person: &str, cx: &mut Context<Self>) {
        crate::usage::used("org: branch list", cx);
        self.point_at(Cursor {
            branch: Some(0),
            ..Cursor::on(person)
        });
        self.house.more = false;
        self.house.listed = true;
        self.house.list_of = Some(person.to_owned());
        self.resting = None;
        cx.notify();
    }

    /// Closes the list; the cursor is on the count again. False when it was not open.
    pub(super) fn shut_list(&mut self) -> bool {
        if !self.house.close_list() {
            return false;
        }
        self.cursor.branch = None;
        self.house.more = true;
        true
    }

    /// The pointer came to rest elsewhere: the count is not under the cursor any more.
    pub(super) fn leave_more(&mut self) {
        self.house.more = false;
    }

    /// What is painted now, from the back to the front, and how long until that changes, in ms.
    /// `still`: everybody and everything rests, and only a new state is another picture.
    fn pictures(&mut self, org: &Org, still: bool, cx: &App) -> (Vec<Put>, u64) {
        let (now, at) = (self.house.now(cx), self.at(org));
        let mut conductor = self.house.conductor.take();
        let (Some(art), Some(who)) = (&self.house.art, &mut conductor) else {
            return (Vec::new(), clock::NEVER);
        };
        let scene = &art.scene;
        let chat = |sid| self.worker(sid, cx);
        let cast = places::cast(scene, org, &self.house.table, chat, |s| self.runs(s, cx));
        let wait = if still {
            who.rest(now);
            clock::NEVER
        } else {
            who.turn(scene, &cast, now)
        };
        let mut puts = Vec::new();
        let mut put = |file: &str, src: Cut, x: i32, y: i32| {
            if let Some(p) = art.picture(file, src) {
                let at = Cut {
                    x: x + p.at.x,
                    y: y + p.at.y,
                    ..p.at
                };
                let image = p.image.clone();
                puts.push(Put { image, at });
            }
        };
        let shown = |frames: &[Frame], n: usize| frames.get(n).unwrap_or(&frames[0]).src;
        let mut marks: Vec<(&str, Spot)> = Vec::new();
        let mut bodies = cast.iter().peekable();
        for (n, d) in scene.draw.iter().enumerate() {
            match &d.what {
                What::Piece { file, src, x, y } => {
                    put(file, src.unwrap_or_default(), *x, *y);
                }
                What::Loop(i) => {
                    let l = &scene.loops[*i];
                    let frame = who.frame(Who::Loop(*i), now).unwrap_or(0);
                    put(&l.file, shown(&l.frames, frame), l.x, l.y);
                }
                What::Egg(i) => {
                    let l = &scene.eggs[*i].show;
                    if let Some(frame) = who.frame(Who::Egg(*i), now) {
                        put(&l.file, shown(&l.frames, frame), l.x, l.y);
                    }
                }
                What::Lead { .. } | What::Slot { .. } => {
                    let Some(b) = bodies.next_if(|b| b.place == n) else {
                        continue;
                    };
                    let frame = who.frame(Who::Person(n), now).unwrap_or(0);
                    let [x, y] = b.seat.foot;
                    put(
                        &scene.atlas,
                        shown(b.frames, frame),
                        x - b.anchor[0],
                        y - b.anchor[1],
                    );
                    // Who waits keeps the mark that says so under the cursor too: the name shows the
                    // cursor.
                    if b.state.needs_you() {
                        marks.push(("waiting", b.seat.mark));
                    } else if lit(&at, b) {
                        marks.push(("focus", b.seat.mark));
                    }
                }
            }
        }
        for (name, [x, y]) in marks {
            if let Some(m) = scene.marks.get(name) {
                put(&m.file, m.src, x - m.src.w / 2, y - m.src.h / 2);
            }
        }
        drop(cast);
        self.house.conductor = conductor;
        (puts, wait)
    }
}

/// Whether the cursor is on `b`.
fn lit(at: &At, b: &Body) -> bool {
    match at {
        At::Person(p) => b.worker.is_none() && p == b.table,
        At::Worker(_, sid) => b.worker == Some(*sid),
        At::More(_) => false,
    }
}

/// Who is in `org`: every seat's `<person>/<seat>`.
fn seats(org: &Org) -> Vec<String> {
    let all = org.people.iter();
    all.flat_map(|p| p.seats.iter().map(|s| key(&p.id, &s.key)))
        .collect()
}

/// A seed for who moves when: another one each time.
#[cfg(not(test))]
fn clock_seed() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |d| d.as_nanos() as u64)
}

/// A test plays the same minutes each time: those of [`tests::SEED`].
#[cfg(test)]
fn clock_seed() -> u64 {
    tests::SEED.get()
}
