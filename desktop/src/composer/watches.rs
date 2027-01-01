//! What the chat on show keeps an eye on (docs/org.md, "Watches"): a small chip for each watched
//! chat, in one row over the input. The daemon says what there is and how each stands; a chip that
//! does not fit stands behind a `+3`. With nothing watched there is no row at all.

use std::cell::Cell;
use std::rc::Rc;

use femme_proto::Sid;
use gpui::{
    canvas, div, prelude::FluentBuilder as _, px, relative, AnyElement, App, ClickEvent, Context,
    Div, Entity, EntityId, EventEmitter, Font, InteractiveElement as _, IntoElement,
    ParentElement as _, Rgba, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, TextRun, WeakEntity, Window,
};
use gpui_component::tooltip::Tooltip;

use super::Composer;
use crate::org::watched::{State, Watched};
use crate::org::Org;
use crate::theme::{
    bad, ink, muted, neon, panel, paper, warn_text, BODY_SIZE, FONT_MONO, META_SIZE, RULE,
};
use crate::ui::{dialog, ruled};

/// The gap between chips, and round what is in one.
const GAP: f32 = 6.;
/// The room a chip's `×` takes.
const CROSS: f32 = 20.;
/// The longest name on a chip, in characters: the tooltip has the whole.
const NAME_MAX: usize = 24;
/// What stands in front of the chips.
const LABEL: &str = "watching";

/// A chip was clicked: the chat it names is to be shown.
pub struct OpenWatched(pub Sid);

impl EventEmitter<OpenWatched> for Composer {}

/// What a composer keeps for its chips.
#[derive(Default)]
pub(super) struct Chips {
    org: Option<Entity<Org>>,
    _org: Option<Subscription>,
    /// What was last drawn: the org changes for many other reasons.
    shown: Vec<Watched>,
    /// How wide the row was last laid out.
    wide: Rc<Cell<f32>>,
}

/// A name as it stands on a chip.
fn short(name: &str) -> String {
    match name.char_indices().nth(NAME_MAX) {
        Some((at, _)) => format!("{}…", name[..at].trim_end()),
        None => name.to_owned(),
    }
}

/// What a chip says: the name and the state in words.
fn says(w: &Watched) -> String {
    match w.state.word() {
        "" => short(&w.name),
        word => format!("{} · {word}", short(&w.name)),
    }
}

fn color(state: State) -> Rgba {
    match state {
        State::Working | State::Idle | State::Unknown => muted(),
        State::Asks => warn_text(),
        State::Stopped | State::Out => bad(),
    }
}

/// Those that somebody should look at first: what does not fit is the quiet rest.
fn in_order(mut all: Vec<Watched>) -> Vec<Watched> {
    all.sort_by_key(|w| !w.state.is_trouble());
    all
}

/// How many chips of these widths fit into `room`, beside a `+3` of width `more` when not all do.
fn fits(widths: &[f32], more: f32, room: f32) -> usize {
    let upto = |room: f32| {
        let mut used = 0.;
        let ends = widths.iter().map(|w| {
            used += w + GAP;
            used - GAP
        });
        ends.take_while(|end| *end <= room).count()
    };
    match upto(room) {
        n if n == widths.len() => n,
        // one is always there, cut short by the row if it must be
        _ => upto(room - more - GAP).max(1),
    }
}

/// The width of one letter of the chips' font.
fn letter(window: &Window) -> f32 {
    let run = TextRun {
        len: 10,
        font: Font {
            family: FONT_MONO.into(),
            ..gpui::font(FONT_MONO)
        },
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = window.text_system();
    let line = text.shape_line("watching77".into(), META_SIZE, &[run], None);
    f32::from(line.width) / 10.
}

/// The width of a chip with `text` on it.
fn width(text: &str, cross: bool, letter: f32) -> f32 {
    let rules = 2. * f32::from(RULE);
    let cross = if cross { CROSS } else { 0. };
    text.chars().count() as f32 * letter + 2. * GAP + rules + cross
}

/// What the pointer reads on a chip.
fn tip(w: &Watched) -> String {
    let why = match (w.note.trim(), w.wait) {
        ("", true) => "this chat waits for its answer",
        ("", false) => "this chat keeps an eye on it",
        (note, _) => note,
    };
    format!("{}: {why}", w.name)
}

/// The box a chip and the `+3` are drawn in.
fn small(id: String) -> Stateful<Div> {
    ruled(div().id(SharedString::from(id)))
        .flex()
        .items_center()
        .h(px(20.))
        .bg(paper())
        .cursor_pointer()
        .hover(|s| s.bg(panel()))
}

/// One watched chat: a click opens it, and the `×` of a lasting watch ends it.
fn chip(w: &Watched, by: Sid, this: &WeakEntity<Composer>, grows: bool) -> AnyElement {
    let (text, says_all) = (says(w), tip(w));
    let (open, end) = (this.clone(), this.clone());
    let (chat, id) = (w.chat(), w.id.clone());
    small(format!("c-watch-{}", w.id))
        .when(!grows, |d| d.flex_none())
        .min_w_0()
        .tooltip(move |window, cx| Tooltip::new(says_all.clone()).build(window, cx))
        .on_click(move |_, _, cx| {
            let Some(chat) = chat else { return };
            open.update(cx, |this, cx| {
                this.ctx.update(cx, |menu, cx| menu.close(cx));
                cx.emit(OpenWatched(chat));
            })
            .ok();
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .px(px(GAP))
                .text_color(color(w.state))
                .child(text),
        )
        .when(!w.wait, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("c-unwatch-{}", w.id)))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(CROSS))
                    .h_full()
                    .text_size(BODY_SIZE)
                    .line_height(relative(1.))
                    .text_color(muted())
                    .hover(|s| s.text_color(neon()))
                    .tooltip(|window, cx| Tooltip::new("end this watch").build(window, cx))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        end.update(cx, |this, cx| this.end_watch(by, &id, cx)).ok();
                    })
                    .child("×"),
            )
        })
        .into_any_element()
}

impl Composer {
    /// The chips follow `org` from now on.
    pub fn set_org(&mut self, org: Entity<Org>, cx: &mut Context<Self>) {
        self.watches._org = Some(cx.observe(&org, |this, _, cx| {
            if this.watched(cx) != this.watches.shown {
                cx.notify();
            }
        }));
        self.watches.org = Some(org);
        cx.notify();
    }

    fn watched(&self, cx: &App) -> Vec<Watched> {
        let (Some(org), Some(sid)) = (&self.watches.org, self.session) else {
            return Vec::new();
        };
        in_order(org.read(cx).watched_by(sid).to_vec())
    }

    fn end_watch(&mut self, by: Sid, id: &str, cx: &mut Context<Self>) {
        if let Some(org) = self.watches.org.clone() {
            crate::usage::used("watch: end", cx);
            org.update(cx, |o, cx| o.unwatch(by, id, cx));
        }
    }

    /// The row over the input; nothing when nothing is watched.
    pub(super) fn watches(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let all = self.watched(cx);
        self.watches.shown = all.clone();
        let by = self.session.filter(|_| !all.is_empty())?;
        let letter = letter(window);
        let widths: Vec<f32> = all
            .iter()
            .map(|w| width(&says(w), !w.wait, letter))
            .collect();
        let label = LABEL.len() as f32 * letter + GAP;
        let more = width(&format!("+{}", all.len()), false, letter);
        let wide = self.watches.wide.clone();
        let n = match wide.get() {
            // not laid out yet: the next frame knows
            w if w <= 0. => 1,
            w => fits(&widths, more, w - label),
        };
        let this = cx.weak_entity();
        let rest = &all[n..];
        let more = (!rest.is_empty()).then(|| {
            let lines: Vec<String> = rest.iter().map(says).collect();
            let ids: Vec<String> = rest.iter().map(|w| w.id.clone()).collect();
            small("c-watch-more".into())
                .flex_none()
                .px(px(GAP))
                .text_color(muted())
                .tooltip(move |window, cx| {
                    let lines = lines.clone();
                    Tooltip::element(move |_, _| div().flex().flex_col().children(lines.clone()))
                        .build(window, cx)
                })
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                    this.more_watches(by, ids.clone(), ev, cx);
                }))
                .child(format!("+{}", rest.len()))
        });
        let one = n == 1;
        Some(
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(GAP))
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
                .whitespace_nowrap()
                .child(div().flex_none().text_color(muted()).child(LABEL))
                .children(all[..n].iter().map(|w| chip(w, by, &this, one)))
                .children(more)
                .child(measure(wide, cx.entity_id())),
        )
    }

    /// The chips behind the `+3`, in a card that stays until it is dismissed.
    fn more_watches(&mut self, by: Sid, ids: Vec<String>, ev: &ClickEvent, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let card = move |_: &mut Window, cx: &mut App| {
            let all = this.read_with(cx, |c, cx| c.watched(cx));
            let all = all.unwrap_or_default();
            let chips: Vec<_> = all.iter().filter(|w| ids.contains(&w.id)).collect();
            // the last one of them was ended
            if chips.is_empty() {
                return div().into_any_element();
            }
            dialog()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(GAP))
                .p(px(GAP))
                .bg(paper())
                .text_color(ink())
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
                .whitespace_nowrap()
                .children(chips.into_iter().map(|w| chip(w, by, &this, false)))
                .into_any_element()
        };
        let at = ev.position();
        self.ctx.update(cx, |menu, cx| menu.pin(at, card, cx));
    }
}

/// Notes how wide the row is, and has it drawn again when that changed.
fn measure(wide: Rc<Cell<f32>>, view: EntityId) -> impl IntoElement {
    canvas(
        move |bounds, _, cx: &mut App| {
            let now = f32::from(bounds.size.width);
            if (wide.replace(now) - now).abs() > 0.5 {
                cx.defer(move |cx| cx.notify(view));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watched(id: &str, name: &str, state: State) -> Watched {
        Watched {
            id: id.into(),
            name: name.into(),
            state,
            ..Watched::default()
        }
    }

    #[test]
    fn a_chip_says_the_state_in_words() {
        let says = |state| says(&watched("1", "Tide", state));
        assert_eq!(says(State::Working), "Tide · working");
        assert_eq!(says(State::Out), "Tide · out of tokens");
        assert_eq!(says(State::Unknown), "Tide");
        let long = short("The one that counts all boats of the harbour");
        assert_eq!(long, "The one that counts all…");
    }

    #[test]
    fn what_needs_a_look_comes_first_and_the_rest_keeps_its_place() {
        let all = [
            watched("1", "Tide", State::Working),
            watched("2", "Reef", State::Idle),
            watched("3", "Foam", State::Out),
            watched("4", "Kelp", State::Asks),
        ];
        let ids: Vec<String> = in_order(all.into()).into_iter().map(|w| w.id).collect();
        assert_eq!(ids, ["3", "4", "1", "2"]);
    }

    #[test]
    fn what_does_not_fit_makes_room_for_the_rest_sign() {
        let w = [100., 100., 100.];
        assert_eq!(fits(&w, 30., 312.), 3);
        assert_eq!(fits(&w, 30., 311.), 2);
        // two alone would fit, but not beside the sign
        assert_eq!(fits(&w, 30., 210.), 1);
        assert_eq!(fits(&w, 30., 20.), 1, "never none");
        assert_eq!(fits(&[], 30., 20.), 0);
    }

    #[test]
    fn the_note_is_on_the_tooltip() {
        let mut w = watched("1", "Tide", State::Idle);
        assert_eq!(tip(&w), "Tide: this chat keeps an eye on it");
        w.note = "take over if it runs out".into();
        assert_eq!(tip(&w), "Tide: take over if it runs out");
    }
}
