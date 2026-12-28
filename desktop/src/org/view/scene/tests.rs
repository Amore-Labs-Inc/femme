//! The picture in a window: that it gives everything back, stands still when nobody sees it, and
//! does for the mouse and the keys what the tree does.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{point, size, Entity, Modifiers, Pixels, Render, TestAppContext, VisualTestContext};

use super::over::{name_spot, over_mark, plate_wide, HIT, NAME};
use super::*;
use crate::org::fixture::Fixture;
use crate::org::source::Source;
use crate::org::view::OrgEvent;
use crate::org::Org as Chart;

thread_local! {
    /// Who moves when in the scenes of this test ([`clock_seed`]). Set it before [`stage`].
    pub(super) static SEED: Cell<u64> = const { Cell::new(1) };
}

/// The shell, as far as the org sees it: it draws the view while that has the centre, and has it put
/// its pictures away each time.
struct Shell {
    view: Entity<OrgView>,
    covered: bool,
    /// How often it was drawn.
    drawn: usize,
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn += 1;
        let shown = self.view.read(cx).is_open();
        let covered = self.covered;
        self.view
            .update(cx, |v, cx| v.put_away(shown, covered, window, cx));
        div().size_full().children(shown.then(|| self.view.clone()))
    }
}

struct Stage<'a> {
    cx: &'a mut VisualTestContext,
    shell: Entity<Shell>,
    view: Entity<OrgView>,
    /// The chats the shell was told to show.
    shown: Rc<RefCell<Vec<Sid>>>,
}

/// A window of `wide` by `high` pixels over the fake org at `scene`, the select screen closed.
fn stage<'a>(cx: &'a mut TestAppContext, scene: &str, (wide, high): (f32, f32)) -> Stage<'a> {
    cx.update(|cx| {
        gpui_component::init(cx);
        bind_keys(cx);
    });
    let fake = Fixture::new(scene, Instant::now());
    let source = Source::Fixture(Rc::new(RefCell::new(fake)), None);
    let chart = cx.new(|cx| Chart::over(source, cx));
    let view = cx.new(|cx| OrgView::new(chart, None, cx));
    let inner = view.clone();
    let (shell, cx) = cx.add_window_view(|_, cx| {
        cx.observe(&inner, |_, _, cx| cx.notify()).detach();
        Shell {
            view: inner,
            covered: false,
            drawn: 0,
        }
    });
    cx.simulate_resize(size(px(wide), px(high)));
    let shown = Rc::new(RefCell::new(Vec::new()));
    let told = shown.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &OrgEvent, _| {
            if let OrgEvent::Show(sid) = ev {
                told.borrow_mut().push(*sid);
            }
        })
        .detach();
    });
    cx.run_until_parked();
    Stage {
        cx,
        shell,
        view,
        shown,
    }
}

impl Stage<'_> {
    fn open(&mut self) {
        self.cx.update(|window, cx| {
            self.view.update(cx, |v, cx| v.select(None, cx));
            let focus = self.view.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        self.cx.run_until_parked();
    }

    fn close(&mut self) {
        self.cx.update(|_, cx| {
            self.view.update(cx, |v, cx| v.close(cx));
        });
        self.cx.run_until_parked();
    }

    fn house<T>(&mut self, look: impl FnOnce(&House) -> T) -> T {
        self.cx.update(|_, cx| look(&self.view.read(cx).house))
    }

    fn images(&mut self) -> Vec<Arc<RenderImage>> {
        self.house(|h| h.art.iter().flat_map(|a| a.images().cloned()).collect())
    }

    fn ticks(&mut self) -> bool {
        self.house(|h| h.beat.is_some())
    }

    fn drawn(&mut self) -> usize {
        self.cx.update(|_, cx| self.shell.read(cx).drawn)
    }

    /// Who moves now.
    fn moving(&mut self) -> Vec<Who> {
        self.house(|h| h.conductor.iter().flat_map(Conductor::moving).collect())
    }

    /// Lets `ms` go by in small steps; how often it was drawn meanwhile.
    fn pass(&mut self, ms: u64) -> usize {
        let before = self.drawn();
        for _ in 0..ms / 50 {
            self.cx.executor().advance_clock(Duration::from_millis(50));
            self.cx.run_until_parked();
        }
        self.drawn() - before
    }

    /// Goes on to the next 50 ms in which something begins to move after nothing did: how often it
    /// was drawn in them, and how many move then.
    fn next_begins(&mut self) -> (usize, usize) {
        while !self.moving().is_empty() {
            self.pass(50);
        }
        loop {
            let drawn = self.pass(50);
            let moving = self.moving().len();
            if moving > 0 {
                return (drawn, moving);
            }
        }
    }

    fn cover(&mut self, on: bool) {
        self.cx.update(|_, cx| {
            self.shell.update(cx, |t, cx| {
                t.covered = on;
                cx.notify();
            })
        });
        self.cx.run_until_parked();
    }

    /// How many of `images` the window has a texture of.
    fn textures(&mut self, images: &[Arc<RenderImage>]) -> usize {
        self.cx.update(|window, _| {
            let there = images.iter().filter(|i| window.has_image_atlas_entry(i));
            there.count()
        })
    }

    /// Another size; the page is laid out for it at the frame after the one that measured it.
    fn resize(&mut self, wide: f32, high: f32) {
        self.cx.simulate_resize(size(px(wide), px(high)));
        self.cx.run_until_parked();
        self.cx.update(|window, _| window.refresh());
        self.cx.run_until_parked();
    }

    fn at(&mut self) -> At {
        self.cx.update(|_, cx| {
            let v = self.view.read(cx);
            let org = v.org.read(cx).data().cloned().unwrap();
            v.at(&org)
        })
    }

    /// The middle of `cut` in the window.
    fn point(&mut self, cut: impl FnOnce(&House) -> Cut) -> gpui::Point<Pixels> {
        self.cx.update(|window, cx| {
            let v = self.view.read(cx);
            let h = &v.house;
            let art = h.art.as_ref().unwrap();
            let (wide, high) = v.page_size(window);
            let rule = 2. * f32::from(RULE);
            let trouble = v
                .org
                .read(cx)
                .trouble()
                .map_or(0., |_| TROUBLE + f32::from(GUTTER));
            let high =
                high - trouble - TITLE - line_high(wide - rule) - 2. * f32::from(GUTTER) - rule;
            let scale = window.scale_factor();
            let lay = Lay::new(art.scene.size, art.step, wide - rule, high, scale);
            let (x, y) = lay.spot(cut(h).centre());
            // The title bar is a little lower than the room that is kept for it.
            point(px(x), px(y + trouble + TITLE + f32::from(GUTTER) - 6.))
        })
    }

    fn click(&mut self, cut: impl FnOnce(&House) -> Cut) {
        let at = self.point(cut);
        self.cx.simulate_click(at, Modifiers::default());
        self.cx.run_until_parked();
    }
}

const ROOM: (f32, f32) = (1300., 900.);

#[gpui::test]
fn every_texture_is_given_back_each_time_it_closes(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    let mut all = Vec::new();
    for round in 0..5 {
        s.open();
        let images = s.images();
        let painted = s.textures(&images);
        assert!(painted > 40, "round {round}: only {painted} were painted");
        all.extend(images);
        s.close();
        assert_eq!(s.textures(&all), 0, "round {round}");
        assert!(s.house(|h| h.art.is_none() && h.retired.is_empty()));
    }
}

#[gpui::test]
fn nothing_is_kept_timed_or_made_while_it_is_closed(cx: &mut TestAppContext) {
    let mut s = stage(cx, "busy", ROOM);
    let idle = |s: &mut Stage| {
        let beats = s.house(|h| h.beat.is_some());
        beats || s.house(|h| h.making.is_some() || h.want.is_some() || h.conductor.is_some())
    };
    assert!(!idle(&mut s), "before it is opened");
    s.open();
    assert!(s.house(|h| h.beat.is_some()));
    s.close();
    assert!(!idle(&mut s));
    // Closed before the pictures were ready: they are not taken in.
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.select(None, cx)));
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.close(cx)));
    s.cx.run_until_parked();
    assert!(!idle(&mut s) && s.images().is_empty());
}

#[gpui::test]
fn a_neighbours_rest_is_not_stopped_by_the_leave_of_the_one_before(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    // The pointer reaches the next neighbour before it has left the one before, in either order.
    s.cx.update(|_, cx| {
        s.view.update(cx, |v, cx| {
            v.rest_on("2".into(), "femme".into(), true, cx);
            v.rest_on("1".into(), "desk".into(), false, cx);
        })
    });
    s.cx.executor().advance_clock(Duration::from_millis(120));
    s.cx.run_until_parked();
    assert_eq!(
        s.cx.update(|_, cx| s.view.read(cx).cursor.person.clone()),
        "femme"
    );
    // From one worker straight to the next at the same table.
    s.cx.update(|_, cx| {
        s.view.update(cx, |v, cx| {
            v.rest_on("3".into(), "cola".into(), true, cx);
            v.rest_on("4".into(), "cola".into(), true, cx);
            v.rest_on("3".into(), "cola".into(), false, cx);
        })
    });
    s.cx.executor().advance_clock(Duration::from_millis(120));
    s.cx.run_until_parked();
    assert_eq!(s.at(), At::Person("cola".into()));
}

#[test]
fn a_name_the_open_list_covers_moves_past_its_edge_and_a_pair_moves_together() {
    use super::over::group_lift;
    // The list at the top covers [0, 100) of a 300 px stage: a name is covered when any of it is under.
    assert_eq!(group_lift(&[50.], 10., 300., Some((true, 100.))), 64.);
    assert_eq!(group_lift(&[120.], 10., 300., Some((true, 100.))), 0.);
    assert_eq!(group_lift(&[200.], 10., 300., Some((true, 100.))), 0.);
    // A pair: its title and its two move by the same, the largest, so the title stays above.
    assert_eq!(group_lift(&[50., 95.], 10., 300., Some((true, 100.))), 64.);
    // At the bottom the list covers [200, 300).
    assert_eq!(group_lift(&[280.], 10., 300., Some((false, 100.))), -94.);
    assert_eq!(group_lift(&[120.], 10., 300., Some((false, 100.))), 0.);
    assert_eq!(group_lift(&[50.], 10., 300., None), 0.);
}

#[test]
fn the_open_list_is_as_tall_as_its_rows_and_no_taller() {
    use super::super::select::panel_height;
    // One row is 74 px, with the padding and the title bar 132 px; five rows are taller.
    assert_eq!(panel_height(1, 1000.), 132.);
    assert_eq!(
        panel_height(0, 1000.),
        132.,
        "an empty list is one row high"
    );
    assert_eq!(panel_height(5, 1000.), 428.);
    // A room of 400 px holds five rows only up to that room; the least panel is 150 px.
    assert_eq!(panel_height(5, 400.), 400.);
    assert_eq!(panel_height(1, 100.), 132.);
}

#[gpui::test]
fn the_screen_opens_on_the_person_of_the_chat_on_show(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    let sid = s.cx.update(|_, cx| {
        let org = s.view.read(cx).org.clone();
        org.read(cx)
            .data()
            .and_then(|o| o.person("femme")?.seats.first()?.sid)
    });
    let sid = sid.expect("femme has a chat");
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.select(Some(sid), cx)));
    assert_eq!(
        s.cx.update(|_, cx| s.view.read(cx).cursor.person.clone()),
        "femme"
    );
}

#[gpui::test]
fn the_open_list_closes_when_its_person_is_gone(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.open_list("desk", cx)));
    assert!(s.house(|h| h.listed));
    s.cx.update(|_, cx| {
        let org = s.view.read(cx).org.clone();
        org.update(cx, |o, cx| {
            if let Some(data) = o.data.as_mut() {
                data.people.retain(|p| p.id != "desk");
            }
            cx.notify();
        });
    });
    s.cx.update(|window, _| window.refresh());
    s.cx.run_until_parked();
    assert!(!s.house(|h| h.listed), "the list closed with its person");
    assert_ne!(
        s.cx.update(|_, cx| s.view.read(cx).cursor.person.clone()),
        "desk"
    );
}

#[gpui::test]
fn enter_on_a_lit_count_opens_the_list_whichever_way_it_is_lit(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    let listed = |s: &mut Stage| s.house(|h| h.listed);
    // Lit by the pointer's rest, the cursor on a place: Enter opens the list of that person.
    s.cx.update(|_, cx| {
        s.view.update(cx, |v, _| {
            v.cursor = Cursor::on("desk");
            v.house.more = true;
        })
    });
    s.cx.simulate_keystrokes("enter");
    assert!(listed(&mut s), "lit by the pointer");
    s.close();
    s.open();
    // Lit by the cursor, on a branch that has no place: Enter opens it too.
    s.cx.update(|_, cx| {
        s.view.update(cx, |v, _| {
            v.cursor = Cursor {
                branch: Some(7),
                ..Cursor::on("desk")
            };
            v.house.more = false;
        })
    });
    s.cx.simulate_keystrokes("enter");
    assert!(listed(&mut s), "lit by the cursor");
}

#[gpui::test]
fn the_heads_keep_their_own_frames_after_the_picture_has_had_its_timer(cx: &mut TestAppContext) {
    let mut s = stage(cx, "busy", ROOM);
    s.open();
    // The picture's timer runs out first; the heads then ask for their frame, and it must come.
    s.cx.executor().advance_clock(Duration::from_secs(2));
    s.cx.run_until_parked();
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| _ = v.frame(true, cx)));
    assert!(
        s.cx.update(|_, cx| s.view.read(cx).beat.is_some()),
        "the heads armed their timer"
    );
    s.cx.executor().advance_clock(Duration::from_secs(2));
    s.cx.run_until_parked();
    assert!(
        s.cx.update(|_, cx| s.view.read(cx).beat.is_none()),
        "the heads' timer ran out and let go of its slot"
    );
}

#[gpui::test]
fn it_stands_still_under_the_board_and_with_less_motion(cx: &mut TestAppContext) {
    let mut s = stage(cx, "busy", ROOM);
    s.open();
    assert!(s.ticks());
    s.cover(true);
    assert!(!s.ticks());
    s.cover(false);
    assert!(s.ticks());
    s.cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.refresh();
    });
    s.cx.run_until_parked();
    assert!(!s.ticks());
    assert!(
        s.house(|h| h.art.is_some()),
        "the picture is there all the same"
    );
}

/// The redraws are what the picture costs: it is drawn for a change and not in between.
#[gpui::test]
fn it_wakes_only_for_a_change_and_not_at_all_when_nobody_can_see_one(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    assert_eq!(s.pass(clock::QUIET - 50), 0, "the first two seconds");
    // A minute: about nine turns of at most five changes and eight loops of a dozen.
    let drawn = s.pass(60_000);
    assert!((10..=150).contains(&drawn), "{drawn} redraws in a minute");
    // Somebody begins to move with one redraw, not with several.
    assert_eq!(s.next_begins(), (1, 1));

    let hide = |s: &mut Stage, how| {
        s.cx.simulate_visibility_change(how);
        s.cx.run_until_parked();
    };
    hide(&mut s, gpui::WindowVisibility::Hidden);
    assert!(!s.ticks(), "hidden or minimised");
    assert_eq!(s.pass(20_000), 0);
    hide(&mut s, gpui::WindowVisibility::Visible);
    assert!(s.ticks() && s.moving().is_empty());
    assert_eq!(
        s.pass(clock::QUIET - 50),
        0,
        "quiet again, and no catching up"
    );
    assert!(s.pass(10_000) > 0);

    s.cover(true);
    assert_eq!((s.ticks(), s.pass(20_000)), (false, 0), "under the board");
    s.cover(false);
    assert!(s.pass(10_000) > 0);

    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.open_list("desk", cx)));
    s.cx.run_until_parked();
    assert_eq!((s.ticks(), s.pass(20_000)), (false, 0), "under a list");
    assert!(s.moving().is_empty());
    s.cx.simulate_keystrokes("escape");
    assert_eq!(s.pass(clock::QUIET - 50), 0);
    assert!(s.pass(10_000) > 0);

    // Another window has the keyboard: this one is still seen.
    s.cx.deactivate_window();
    assert!(s.pass(10_000) > 0, "unfocused it goes on");

    s.close();
    assert_eq!((s.ticks(), s.pass(20_000)), (false, 0), "closed");
}

/// About once in a hundred times a second one begins within the same 50 ms: that is a redraw for
/// each, and none for nothing.
#[gpui::test]
fn two_who_begin_almost_together_are_two_redraws(cx: &mut TestAppContext) {
    SEED.set(42);
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    s.pass(clock::QUIET - 50);
    s.pass(60_000);
    assert_eq!(s.next_begins(), (2, 2));
}

/// Going to a pair, to the tree or to another scene takes the timer along, whoever draws next.
#[gpui::test]
fn every_way_out_of_the_picture_stops_its_timer(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    assert!(s.ticks());
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.go_to("femme", cx)));
    s.cx.run_until_parked();
    assert!(!s.ticks(), "the versus screen");
    s.open();
    assert!(s.ticks());
    s.resize(460., 700.);
    assert!(!s.ticks(), "the tree");
    s.resize(1300., 900.);
    assert!(s.ticks());
    s.cx.update(|_, cx| s.view.update(cx, |v, _| v.house.leave()));
    assert!(!s.ticks(), "the switch to another scene");
}

#[gpui::test]
fn the_pointer_and_the_cursor_move_nobody(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    let lead = s.point(|h| h.art.as_ref().unwrap().scene.lead("cola/opus").unwrap().hit);
    let worker = s.point(|h| h.art.as_ref().unwrap().scene.slot("cola", 0).unwrap().hit);
    for at in [lead, worker, lead] {
        s.cx.simulate_mouse_move(at, None, Modifiers::default());
        s.pass(200);
        assert!(s.moving().is_empty());
    }
    s.cx.simulate_keystrokes("left tab tab right");
    assert!(s.moving().is_empty());
}

#[gpui::test]
fn opened_again_on_another_chat_the_list_of_the_one_before_is_shut(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.open_list("desk", cx)));
    let sid = s.cx.update(|_, cx| {
        let org = s.view.read(cx).org.read(cx).data().cloned().unwrap();
        org.person("cola").unwrap().seats[0].sid
    });
    s.cx.update(|_, cx| s.view.update(cx, |v, cx| v.select(sid, cx)));
    s.cx.run_until_parked();
    assert_eq!(s.at(), At::Person("cola".into()));
    assert!(s.house(|h| !h.listed && h.list_of.is_none() && !h.more));
}

/// One of a pair moved to a model the picture has no face for.
#[gpui::test]
fn a_manager_on_another_model_is_painted_as_that_models_worker(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    s.cx.update(|_, cx| {
        let org = s.view.read(cx).org.clone();
        org.update(cx, |o, cx| {
            let femme = o.data.as_mut().unwrap().person_mut("femme").unwrap();
            let seat = &mut femme.seats[1];
            (seat.key, seat.name) = ("neon".into(), "Neon".into());
            (seat.model, seat.state) = ("gemini-4-neon".into(), SeatState::Working);
            cx.notify();
        });
    });
    s.cx.run_until_parked();
    assert!(s.house(House::is_up), "it is not the tree");
    let image = |s: &mut Stage, who: &str| {
        s.house(|h| {
            let art = h.art.as_ref().unwrap();
            let (_, frames) = art.scene.pose(who, SeatState::Working).unwrap();
            let p = art.picture(&art.scene.atlas, frames[0].src).unwrap();
            p.image.id
        })
    };
    let (new, old) = (image(&mut s, "antigravity"), image(&mut s, "femme/astra"));
    let (foot, anchor) = s.house(|h| {
        let scene = &h.art.as_ref().unwrap().scene;
        let anchor = scene.pose("antigravity", SeatState::Working).unwrap().0;
        (scene.lead("femme/astra").unwrap().foot, anchor)
    });
    let puts = s.cx.update(|_, cx| {
        s.view.update(cx, |v, cx| {
            let org = v.org.read(cx).data().cloned().unwrap();
            v.pictures(&org, true, cx).0
        })
    });
    let at = |p: &Put| p.at.x >= foot[0] - anchor[0] && p.at.y >= foot[1] - anchor[1];
    let near = |p: &&Put| at(p) && p.at.x <= foot[0] && p.at.y <= foot[1];
    assert!(puts.iter().filter(near).any(|p| p.image.id == new));
    assert!(puts.iter().all(|p| p.image.id != old), "nor the old face");
}

#[gpui::test]
fn a_small_window_shows_the_tree_and_has_no_picture(cx: &mut TestAppContext) {
    // Two device pixels to a logical one here: 480x330 art pixels at 2x are 480x330 logical ones.
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    let images = s.images();
    assert!(!images.is_empty());
    s.resize(460., 700.);
    assert!(!s.house(House::is_up));
    assert_eq!(s.textures(&images), 0);
    s.resize(1300., 900.);
    assert!(s.house(House::is_up));
    // Another size, other pictures: the old ones are gone.
    let images = s.images();
    s.resize(600., 500.);
    assert!(s.house(|h| h.art.as_ref().unwrap().step == 2));
    assert_eq!(s.textures(&images), 0);
}

#[gpui::test]
fn the_pictures_themselves_are_freed_when_the_screen_closes(cx: &mut TestAppContext) {
    let mut s = stage(cx, "busy", ROOM);
    let mut held = Vec::new();
    for _ in 0..3 {
        s.open();
        assert!(s.house(House::is_up));
        held.extend(s.images().iter().map(Arc::downgrade));
        s.close();
        s.cx.update(|window, _| window.refresh());
        s.cx.run_until_parked();
    }
    assert!(!held.is_empty());
    let alive = held.iter().filter(|w| w.upgrade().is_some()).count();
    assert_eq!(
        alive,
        0,
        "{alive} of {} pictures are still in memory",
        held.len()
    );
}

#[gpui::test]
fn an_org_with_somebody_the_picture_does_not_know_is_the_tree(cx: &mut TestAppContext) {
    let mut s = stage(cx, "newcomer", ROOM);
    s.open();
    assert!(!s.house(House::is_up));
    assert!(s.images().is_empty() && s.house(|h| h.retired.is_empty()));
    // Drawn again it stays the tree: the picture is not made anew each time.
    for _ in 0..3 {
        s.cx.update(|window, _| window.refresh());
        s.cx.run_until_parked();
        assert!(s.house(|h| h.want.is_none() && h.making.is_none()));
    }
    // The tree's own keys: down goes into the branches.
    s.cx.simulate_keystrokes("down");
    let branch = s.cx.update(|_, cx| s.view.read(cx).cursor.branch);
    assert_eq!(branch, Some(0));
}

#[gpui::test]
fn a_click_opens_whom_it_hits(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    let worker = s.house(|h| h.table.at("cola", 1).unwrap());
    s.click(|h| h.art.as_ref().unwrap().scene.slot("cola", 1).unwrap().hit);
    assert_eq!(*s.shown.borrow(), [worker]);
    assert!(s.house(|h| h.art.is_none()), "the chat has the centre");
    // One seat: its chat. Two: the versus screen.
    s.open();
    s.click(|h| h.art.as_ref().unwrap().scene.lead("cola/opus").unwrap().hit);
    assert_eq!(s.shown.borrow().len(), 2);
    s.open();
    s.click(|h| {
        h.art
            .as_ref()
            .unwrap()
            .scene
            .lead("femme/astra")
            .unwrap()
            .hit
    });
    let pair =
        s.cx.update(|_, cx| s.view.read(cx).pair().map(str::to_owned));
    assert_eq!(pair.as_deref(), Some("femme"));
}

#[test]
fn the_seats_of_a_pair_are_named_without_the_pairs_name() {
    use super::over::pair_seat;
    assert_eq!(pair_seat("Inference", "Inference · Neon"), "Neon");
    assert_eq!(pair_seat("Inference", "Inference · DeepSeek"), "DeepSeek");
    // Named some other way, or with nothing after the pair's name: the name stays as it is.
    assert_eq!(pair_seat("Inference", "Neon"), "Neon");
    assert_eq!(pair_seat("Inference", "Inference · "), "Inference · ");
    assert_eq!(pair_seat("Inference", "Inference"), "Inference");
}

#[gpui::test]
fn down_with_nobody_below_goes_into_the_persons_chats(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    // Down walks the people in turn; from the last one, with nobody below, it opens their chats.
    let mut walked = Vec::new();
    for _ in 0..12 {
        if s.house(|h| h.listed) {
            break;
        }
        walked.push(s.at());
        s.cx.simulate_keystrokes("down");
    }
    assert!(
        s.house(|h| h.listed),
        "down from {walked:?} never opened the chats"
    );
    let cursor = s.cx.update(|_, cx| s.view.read(cx).cursor.clone());
    let person = cursor.person.clone();
    assert_eq!(
        walked.last(),
        Some(&At::Person(person.clone())),
        "the list is the last person's"
    );
    assert_eq!(cursor.branch, Some(0));
    s.cx.simulate_keystrokes("right");
    let cursor = s.cx.update(|_, cx| s.view.read(cx).cursor.clone());
    assert_eq!(cursor.branch, Some(1), "the arrows walk the list");
    s.cx.simulate_keystrokes("up");
    assert!(!s.house(|h| h.listed));
    assert_eq!(
        s.cx.update(|_, cx| s.view.read(cx).cursor.person.clone()),
        person
    );
}

#[gpui::test]
fn a_word_of_trouble_stands_over_the_picture_and_moves_nothing_else(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    s.cx.update(|_, cx| {
        let org = s.view.read(cx).org.clone();
        org.update(cx, |o, cx| {
            o.trouble = Some("that chat is gone".into());
            cx.notify();
        });
    });
    s.cx.run_until_parked();
    assert!(s.house(House::is_up));
    let worker = s.house(|h| h.table.at("desk", 2).unwrap());
    s.click(|h| h.art.as_ref().unwrap().scene.slot("desk", 2).unwrap().hit);
    assert_eq!(*s.shown.borrow(), [worker]);
}

#[gpui::test]
fn without_an_org_there_is_the_page_that_says_so_and_no_picture(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    let images = s.images();
    s.cx.update(|_, cx| {
        let org = s.view.read(cx).org.clone();
        org.update(cx, |o, cx| {
            o.data = None;
            cx.notify();
        });
    });
    s.cx.run_until_parked();
    assert_eq!(s.textures(&images), 0);
    assert!(s.cx.update(|_, cx| s.view.read(cx).is_open()));
    s.cx.simulate_keystrokes("escape");
    assert!(!s.cx.update(|_, cx| s.view.read(cx).is_open()));
}

/// Put into the open screen, another building is what the mouse and the keys then go by.
#[gpui::test]
fn another_building_takes_the_mouse_and_the_keys_at_its_own_places(cx: &mut TestAppContext) {
    use crate::org::scene::tests::{row, ROW};
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    let step = s.house(|h| h.art.as_ref().unwrap().step);
    s.cx.update(|_, cx| {
        s.view.update(cx, |v, cx| {
            v.house.retire();
            v.house.art = Some(Art::load(&row(), step).unwrap_or_else(|e| panic!("{e}")));
            cx.notify();
        })
    });
    s.cx.run_until_parked();
    assert_eq!(s.at(), At::Person("accountant".into()));
    s.cx.simulate_keystrokes("left left");
    assert_eq!(s.at(), At::Person(ROW[2].into()));
    // The tables have two places: the third chat stands, and the count opens the list of all.
    assert!(s.house(|h| h.table.at("cola", 1).is_some() && h.table.at("cola", 2).is_none()));
    let worker = s.house(|h| h.table.at("cola", 1).unwrap());
    s.click(|h| h.art.as_ref().unwrap().scene.slot("cola", 1).unwrap().hit);
    assert_eq!(*s.shown.borrow(), [worker]);
}

#[gpui::test]
fn the_keys_go_to_the_list_of_those_without_a_place_and_back(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.open();
    assert_eq!(s.at(), At::Person("accountant".into()));
    s.cx.simulate_keystrokes("up");
    assert_eq!(s.at(), At::Person("femme".into()));
    s.cx.simulate_keystrokes("tab");
    let first = s.house(|h| h.table.at("femme", 0).unwrap());
    assert_eq!(s.at(), At::Worker("femme".into(), first));
    s.cx.simulate_keystrokes("shift-tab shift-tab");
    assert_eq!(s.at(), At::More("femme".into()));
    s.cx.simulate_keystrokes("enter");
    assert!(s.house(|h| h.listed));
    // Esc closes the list and only then the screen.
    s.cx.simulate_keystrokes("escape");
    assert!(!s.house(|h| h.listed));
    assert_eq!(s.at(), At::More("femme".into()));
    // In the list the arrows are the tree's; every branch is in it.
    s.cx.simulate_keystrokes("enter right enter");
    let second = s.cx.update(|_, cx| {
        let v = s.view.read(cx);
        v.org
            .read(cx)
            .data()
            .unwrap()
            .person("femme")
            .unwrap()
            .branches[1]
    });
    assert_eq!(*s.shown.borrow(), [second]);
    s.open();
    s.cx.simulate_keystrokes("escape");
    assert!(!s.cx.update(|_, cx| s.view.read(cx).is_open()));
}

#[gpui::test]
fn a_worker_dragged_onto_somebody_is_filed_there(cx: &mut TestAppContext) {
    let mut s = stage(cx, "quiet", ROOM);
    s.open();
    let sid = s.house(|h| h.table.at("cola", 0).unwrap());
    let from = s.point(|h| h.art.as_ref().unwrap().scene.slot("cola", 0).unwrap().hit);
    let to = s.point(|h| {
        h.art
            .as_ref()
            .unwrap()
            .scene
            .lead("academy/fable")
            .unwrap()
            .hit
    });
    let (none, left) = (Modifiers::default(), gpui::MouseButton::Left);
    s.cx.simulate_mouse_down(from, left, none);
    for part in [0.1, 0.5, 1.] {
        let at = point(
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * part,
        );
        s.cx.simulate_mouse_move(at, left, none);
    }
    let over = s.house(|h| h.over.clone().map(|(_, p)| p));
    assert_eq!(
        over.as_deref(),
        Some("academy"),
        "lit up while it is held there"
    );
    s.cx.simulate_mouse_up(to, left, none);
    // The fake answers the next question after a moment.
    s.cx.executor().advance_clock(Duration::from_secs(1));
    s.cx.run_until_parked();
    let filed = |s: &mut Stage, who: &str| {
        s.cx.update(|_, cx| {
            let org = s.view.read(cx).org.read(cx).data().unwrap();
            org.person(who).unwrap().branches.contains(&sid)
        })
    };
    assert!(filed(&mut s, "academy") && !filed(&mut s, "cola"));
    assert!(s.house(|h| h.over.is_none()), "nobody is lit up any more");
    assert!(
        s.house(|h| h.table.place("academy", sid).is_some()),
        "and sits there"
    );
    assert!(s.shown.borrow().is_empty(), "a drag is not a click");
}

#[gpui::test]
fn the_cursor_follows_a_pointer_that_rests_and_not_one_that_passes(cx: &mut TestAppContext) {
    let mut s = stage(cx, "quiet", ROOM);
    s.open();
    let lead = s.point(|h| {
        h.art
            .as_ref()
            .unwrap()
            .scene
            .lead("academy/fable")
            .unwrap()
            .hit
    });
    let worker = s.point(|h| h.art.as_ref().unwrap().scene.slot("cola", 0).unwrap().hit);
    let move_to = |s: &mut Stage, at| {
        s.cx.simulate_mouse_move(at, None, Modifiers::default());
        s.cx.run_until_parked();
    };
    move_to(&mut s, lead);
    s.cx.executor().advance_clock(Duration::from_millis(40));
    move_to(&mut s, point(px(2.), px(2.)));
    s.cx.executor().advance_clock(Duration::from_millis(200));
    s.cx.run_until_parked();
    assert_eq!(s.at(), At::Person("accountant".into()), "it only passed");
    move_to(&mut s, lead);
    s.cx.executor().advance_clock(Duration::from_millis(100));
    s.cx.run_until_parked();
    assert_eq!(s.at(), At::Person("academy".into()));
    // A worker's name shows at once.
    move_to(&mut s, worker);
    let sid = s.house(|h| h.table.at("cola", 0));
    assert!(sid.is_some() && s.house(|h| h.hover) == sid);
    move_to(&mut s, point(px(2.), px(2.)));
    assert_eq!(s.house(|h| h.hover), None);
}

#[test]
fn a_name_keeps_clear_of_the_mark_under_it() {
    let art = Art::load(pick::files("bento").unwrap(), 2).unwrap();
    let groups = art.scene.groups.values();
    let leads = groups.flat_map(|g| g.leads.iter().map(|l| l.seat).chain(g.slots.clone()));
    for seat in leads {
        let [_, y] = over_mark(&seat);
        assert!(y + NAME / 2 <= seat.mark[1] - 6);
    }
}

/// A name stands beside or below somebody only where the scene says so and it lies on nobody; all the
/// others are where they always were: at their label, or over the mark when the label is lower.
#[test]
fn a_name_stands_beside_somebody_only_where_there_is_room_for_it() {
    use crate::org::scene::{Seat, FOLDERS};
    for step in [2, 3] {
        let lay = Lay::new([640, 360], step, 1440., 1000., 1.);
        let mut beside = Vec::new();
        for (scene_name, files) in FOLDERS {
            let scene = Art::load(files, step)
                .unwrap_or_else(|e| panic!("{e}"))
                .scene;
            let spot = |seat: &Seat, name: &str| name_spot(&scene, seat, plate_wide(name, lay));
            let groups = scene.groups.values();
            let leads = groups.clone().flat_map(|g| &g.leads);
            let leads = leads.map(|l| (l.key.as_str(), l.seat));
            let slots = groups.flat_map(|g| &g.slots).map(|s| ("a worker", *s));
            for (key, seat) in leads.chain(slots) {
                let up = seat.label[1].min(seat.mark[1] - 6 - NAME / 2);
                let always = [seat.label[0], up];
                let name = match key {
                    "exposure/astra" => "Exposure & art",
                    _ => "Neon",
                };
                // As wide as 60 art pixels and more: another manager's name, or a chat's.
                let long = "A name of twenty-one.";
                assert!(plate_wide(long, lay) >= 60);
                if spot(&seat, name) == always {
                    assert_eq!(spot(&seat, long), always, "{scene_name}: {key}");
                    assert_eq!(over_mark(&seat), always, "{scene_name}: {key}");
                    continue;
                }
                assert_eq!(spot(&seat, name), seat.label, "{scene_name}: {key}");
                beside.push((*scene_name, key.to_owned()));
                // Over the head, in the middle; the name of a pair counts from there too.
                assert_eq!(over_mark(&seat), [seat.mark[0], up]);
                if key == "inference/neon" {
                    assert_eq!(
                        spot(&seat, long),
                        over_mark(&seat),
                        "too long for its place"
                    );
                }
            }
        }
        beside.sort_unstable();
        let coffee = |key: &str| ("coffee", key.to_owned());
        assert_eq!(beside, [coffee("exposure/astra"), coffee("inference/neon")]);
    }
}

/// Clicks on the switch go through every scene and back to the clock's choice, each from nothing.
#[gpui::test]
fn the_switch_brings_another_scene_and_gives_the_one_before_back(cx: &mut TestAppContext) {
    let mut s = stage(cx, "crowd", ROOM);
    s.cx.update(|_, cx| s.view.update(cx, |v, _| v.house.picked = None));
    s.open();
    let scenes = pick::have();
    let mut seen = Vec::new();
    for click in 1..=scenes.len() {
        let images = s.images();
        assert!(!images.is_empty() && s.ticks() && s.moving().is_empty());
        assert_eq!(
            s.pass(clock::QUIET - 50),
            0,
            "click {click}: it begins quietly"
        );
        let before = s.house(|h| h.name.unwrap());
        seen.push(before);
        let switch =
            s.cx.debug_bounds("org-scene-switch")
                .expect("there is a switch");
        s.cx.simulate_click(switch.center(), Modifiers::default());
        s.cx.run_until_parked();
        assert_eq!(
            s.textures(&images),
            0,
            "the pictures of {before} are given back"
        );
        let (name, picked) = s.house(|h| (h.name.unwrap(), h.picked.clone()));
        assert_ne!(name, before, "click {click}");
        let last = click == scenes.len();
        assert_eq!(picked.as_deref(), (!last).then_some(name));
        assert!(s.house(House::is_up) && s.ticks());
    }
    seen.sort_unstable();
    let mut all = scenes;
    all.sort_unstable();
    assert_eq!(seen, all, "each scene once");
}

/// The smallest stage that shows a picture shows its middle 480x330: with everybody, their marks and
/// names and the counts in there, nothing is cut at any size of the window.
#[test]
fn nobody_and_no_name_is_cut_at_the_edges_of_any_scene() {
    use crate::org::scene::FOLDERS;
    let org = Fixture::new("crowd", Instant::now()).look(Instant::now());
    for (name, files) in FOLDERS {
        let scene = Art::load(files, 2).unwrap_or_else(|e| panic!("{e}")).scene;
        let [w, h] = scene.size.map(|n| n as i32);
        let (left, top) = ((w - 480) / 2, (h - 330) / 2);
        let inside = |what: &str, x: i32, y: i32, w: i32, h: i32| {
            let ok = x >= left && y >= top && x + w <= left + 480 && y + h <= top + 330;
            assert!(ok, "{name}: {what} at {x}, {y}, {w}x{h}");
        };
        for p in &org.people {
            let g = &scene.groups[&p.id];
            let leads = g.leads.iter().map(|l| (l.seat, p.is_pair()));
            for (s, pair) in leads.chain(g.slots.iter().map(|s| (*s, false))) {
                inside(&p.id, s.hit.x, s.hit.y, s.hit.w, s.hit.h);
                inside("a mark", s.mark[0] - 6, s.mark[1] - 6, 12, 12);
                // Sideways a name is kept in by itself; above the names of a pair stands the pair's.
                let more = if pair { NAME + 1 } else { 0 };
                let [x, y] = over_mark(&s);
                inside("a name", x, y - NAME / 2 - more, 0, NAME + more);
            }
            inside(
                "a count",
                g.more[0] - HIT / 2,
                g.more[1] - HIT / 2,
                HIT,
                HIT,
            );
        }
    }
}
