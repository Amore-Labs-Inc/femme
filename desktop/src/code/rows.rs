//! One row of the code list: a line with its number, two lines side by side, a fold, a comment, or the
//! box a comment is written in. Long lines wrap: there is no sideways scroll.

use std::ops::Range;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, ClipboardItem, Context, Div, HighlightStyle, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, Rgba,
    SharedString, StatefulInteractiveElement as _, Styled, StyledText, Window,
};
use gpui_component::input::Textarea;

use super::comments::{place, Comment, GONE};
use super::diff::{changed_part, Mark, RowKind, Which};
use super::panel::{Panel, Pick, Row};
use crate::theme::{
    accent_soft, accent_text, bad, ink, muted, neon, panel, paper, success, BODY_SIZE, FONT_MONO,
    FONT_UI, META_SIZE,
};
use crate::transcript::select;
use crate::ui::{button_box, ruled};
use crate::viewer::text::layout_line;

/// Text size and the height of a line that does not wrap.
const SIZE: f32 = 12.5;
const LINE: f32 = 18.;
/// The hover group of a line: its gutter offers a comment while the pointer is on it.
const LINE_GROUP: &str = "code-line";
/// How long an edit that landed glows before it settles to its mark.
const PULSE: Duration = Duration::from_millis(1800);

fn tint(c: Rgba, a: f32) -> Rgba {
    Rgba { a, ..c }
}

/// How strong an edit that landed is drawn `t` of the way through its pulse: bright at once, then
/// easing out to a mark that stays.
fn glow(t: f32) -> f32 {
    let left = 1. - t.clamp(0., 1.);
    0.10 + 0.45 * left * left
}

/// How a line stands out from the paper.
#[derive(Clone, Copy, Default)]
struct Look {
    mark: Option<Mark>,
    picked: bool,
    /// The strength of an edit that just landed here.
    fresh: Option<f32>,
}

impl Panel {
    /// The element of row `ix` of the list.
    pub(super) fn row(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        match row {
            Row::Code(RowKind::Fold { new, len, .. }) => self.fold(ix, new, len, cx),
            Row::Code(RowKind::Line { old, new, mark }) => {
                let (which, line) = match (old, new) {
                    (_, Some(new)) => (Which::New, new),
                    (Some(old), None) => (Which::Old, old),
                    (None, None) => return div().into_any_element(),
                };
                let both = !self.whole;
                let numbers = |n: Option<usize>| n.map(|n| (n + 1).to_string()).unwrap_or_default();
                let mut gutter = div().flex_none().flex().text_color(muted());
                if both {
                    gutter = gutter.child(number(numbers(old), self.digits(Which::Old)));
                }
                gutter = gutter.child(number(numbers(new), self.digits(Which::New)));
                self.cell(ix, which, line, mark, gutter, window, cx)
                    .into_any_element()
            }
            Row::Code(RowKind::Pair { old, new, same }) => {
                let half = |p: &Self,
                            which: Which,
                            line: Option<usize>,
                            window: &mut Window,
                            cx: &mut Context<Self>| {
                    let cell = match line {
                        Some(line) => {
                            let mark = match (same, which) {
                                (true, _) => Mark::Same,
                                (false, Which::Old) => Mark::Old,
                                (false, Which::New) => Mark::New,
                            };
                            let n = number((line + 1).to_string(), p.digits(which));
                            let gutter = div().flex_none().text_color(muted()).child(n);
                            p.cell(ix, which, line, mark, gutter, window, cx)
                                .into_any_element()
                        }
                        None => div().size_full().bg(panel()).into_any_element(),
                    };
                    // `w_0` and `flex_1`: both halves are as wide, whatever is in them.
                    div().flex_1().w_0().min_w_0().flex().child(cell)
                };
                let left = half(self, Which::Old, old, window, cx);
                let right = half(self, Which::New, new, window, cx);
                div()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .child(left)
                    .child(div().flex_none().w(px(1.)).bg(tint(ink(), 0.35)))
                    .child(right)
                    .into_any_element()
            }
            Row::Comment(id) => self.comment_row(id, cx),
            Row::Editor => self.editor_row(cx),
        }
    }

    /// How many digits the line numbers of a version take.
    fn digits(&self, which: Which) -> usize {
        let n = self.side(which).map_or(0, |t| t.len());
        (n.max(1).ilog10() as usize + 1).max(2)
    }

    /// The strength of an edit that landed on this line; asks for the next frame while it fades.
    fn fresh(
        &self,
        which: Which,
        line: usize,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<f32> {
        let landed = self.landed.as_ref().filter(|l| l.here)?;
        let of = |all: &[std::ops::Range<usize>]| all.iter().any(|r| r.contains(&line));
        if which != Which::New {
            return None;
        }
        if !of(&landed.lines) {
            return of(&landed.before).then(|| glow(1.));
        }
        // It stands still with reduced motion and in low power: the mark is there at once.
        if cx.reduce_motion() || crate::power::low() {
            return Some(glow(1.));
        }
        let t = landed.at.elapsed().as_secs_f32() / PULSE.as_secs_f32();
        if t < 1. {
            window.request_animation_frame();
        }
        Some(glow(t))
    }

    /// One line of code: its gutter and its text. A press on the gutter picks it for a comment, a drag
    /// along the gutter its neighbours too; the text is the mouse's to select, as in the transcript.
    #[allow(clippy::too_many_arguments)]
    fn cell(
        &self,
        ix: usize,
        which: Which,
        line: usize,
        mark: Mark,
        gutter: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let picked = |p: Pick| p.which == which && (p.first()..=p.last()).contains(&line);
        let look = Look {
            mark: Some(mark),
            // the lines a comment was on are not those that stand there now
            picked: self.pick.is_some_and(picked)
                && !self.draft.as_ref().is_some_and(|d| d.about().gone),
            fresh: self.fresh(which, line, window, cx),
        };
        let sign = match mark {
            Mark::Same => " ",
            Mark::Old => "−",
            Mark::New => "+",
        };
        let commented = self
            .comments_here()
            .any(|(c, _)| c.which == which && !c.gone && (c.from..=c.to).contains(&line));
        let key = line * 2 + usize::from(which == Which::New);
        let marked = self.marked(ix, which);
        let sign = div()
            .relative()
            .flex_none()
            .w(px(14.))
            .text_center()
            .text_color(match mark {
                Mark::Old => bad(),
                Mark::New => success(),
                Mark::Same => muted(),
            })
            .child(sign)
            // over the sign while the pointer is on the line: here a comment begins
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .h(px(LINE))
                    .bg(ink())
                    .text_color(paper())
                    .child("+")
                    .invisible()
                    .group_hover(LINE_GROUP, |s| s.visible()),
            );
        let handle = div()
            .id(("code-gutter", key))
            .debug_selector(move || format!("gutter-{key}"))
            .flex_none()
            .flex()
            .cursor_pointer()
            .hover(|s| s.bg(accent_soft()))
            // The edge: an edit that just landed, else a line with a comment.
            .child(
                div()
                    .flex_none()
                    .w(px(3.))
                    .min_h(px(LINE))
                    .h_full()
                    .when(commented, |d| d.bg(accent_text()))
                    .when(look.fresh.is_some(), |d| d.bg(neon())),
            )
            .child(gutter)
            .child(sign)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, ev: &MouseDownEvent, window, cx| {
                    // Not the start of a selection.
                    cx.stop_propagation();
                    window.prevent_default();
                    p.unmark(cx);
                    if !p.written(cx) {
                        p.take_keyboard(window, cx);
                    }
                    p.press_line(which, line, ev.modifiers.shift, cx);
                }),
            );
        shaded(
            div()
                .id(("code-line", key))
                .group(LINE_GROUP)
                .w_full()
                .flex()
                .items_stretch()
                .min_h(px(LINE))
                .font_family(FONT_MONO)
                .text_size(px(SIZE))
                .line_height(px(LINE))
                .text_color(ink()),
            look,
        )
        .child(handle)
        .child(
            div()
                .id(("code-text", key))
                .debug_selector(move || format!("text-{key}"))
                .flex_1()
                .min_w_0()
                .pr(px(8.))
                .cursor_text()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |p, ev: &MouseDownEvent, window, cx| {
                        // The panel selects its own text (`panel/marking.rs`), not the window.
                        cx.stop_propagation();
                        window.prevent_default();
                        if !p.has_keyboard(window, cx) {
                            p.take_keyboard(window, cx);
                        }
                        let shift = ev.modifiers.shift;
                        p.press_text(which, ev.position, ev.click_count, shift, cx);
                    }),
                )
                .child(self.code(which, line, mark, marked)),
        )
        .on_mouse_move(cx.listener(move |p, ev: &MouseMoveEvent, _, cx| {
            if p.dragging && ev.pressed_button == Some(MouseButton::Left) {
                p.drag_line(which, line, cx);
            }
        }))
    }

    /// The text of a line in its colours; of a replaced line the part that changed is marked.
    fn code(
        &self,
        which: Which,
        line: usize,
        mark: Mark,
        marked: Option<Range<usize>>,
    ) -> AnyElement {
        let Some(side) = self.side(which) else {
            return div().into_any_element();
        };
        let (text, mut runs) = layout_line(side.line(line), side.spans(line));
        let shown = self.shown.as_ref();
        let other = match which {
            Which::Old => Which::New,
            Which::New => Which::Old,
        };
        // Tabs widen a line as it is drawn: the part is only right where there are none before it.
        let part = shown
            .filter(|_| mark != Mark::Same && !self.whole)
            .and_then(|s| s.diff.partner(which, line))
            .zip(self.side(other))
            .and_then(|(at, other)| {
                let (theirs, _) = layout_line(other.line(at), &[]);
                changed_part(&text, &theirs)
            });
        if let Some(part) = part {
            let bg = match which {
                Which::Old => tint(bad(), 0.30),
                Which::New => tint(success(), 0.34),
            };
            runs = with_ground(&runs, part, bg);
        }
        let blank = text.is_empty();
        if let Some(part) = &marked {
            let part = part.start.min(text.len())..part.end.min(text.len());
            if !part.is_empty() {
                runs = with_ground(&runs, part, select::selection());
            }
        }
        let text = StyledText::new(text).with_highlights(runs);
        self.drew(which, line, text.layout().clone());
        if blank && marked.is_some() {
            // A blank line among the selected ones shows that it is one of them.
            let mark = div().w(px(5.)).h(px(LINE)).bg(select::selection());
            return mark.child(text).into_any_element();
        }
        text.into_any_element()
    }

    /// Unchanged lines left out: a click shows them.
    fn fold(&self, ix: usize, new: usize, len: usize, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(("code-fold", ix))
            .w_full()
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .bg(panel())
            .text_size(META_SIZE)
            .text_color(muted())
            .cursor_pointer()
            .hover(|s| s.bg(accent_soft()).text_color(ink()))
            .child(format!("⋯ {len} unchanged lines"))
            .on_click(cx.listener(move |p, _, _, cx| p.unfold(new, cx)))
            .into_any_element()
    }

    fn comment_row(&self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let Some(c) = self.comment(id) else {
            return div().into_any_element();
        };
        let at = about(c);
        boxed()
            .child(
                ruled(
                    div()
                        .w_full()
                        .max_w(px(640.))
                        .bg(paper())
                        .px(px(10.))
                        .py(px(6.)),
                )
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(META_SIZE)
                        .text_color(muted())
                        .child(div().flex_1().min_w_0().truncate().child(at))
                        .child(small(("comment-edit", id as usize), "change").on_click(
                            cx.listener(move |p, _, window, cx| p.edit_comment(id, window, cx)),
                        ))
                        .child(
                            small(("comment-remove", id as usize), "remove")
                                .on_click(cx.listener(move |p, _, _, cx| p.remove_comment(id, cx))),
                        ),
                )
                .children(were(c))
                .child(div().text_size(BODY_SIZE).child(c.text.clone())),
            )
            .into_any_element()
    }

    fn editor_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = &self.draft else {
            return div().into_any_element();
        };
        let (editor, on) = (&draft.editor, draft.about());
        let empty = editor.read(cx).value().trim().is_empty();
        let add = if empty {
            crate::ui::button_disabled("comment-add", "add comment")
        } else {
            crate::ui::button_dark("comment-add", "add comment")
                .on_click(cx.listener(|p, _, window, cx| p.add_comment(window, cx)))
        };
        boxed()
            .child(
                ruled(div().w_full().max_w(px(640.)).bg(paper()).p(px(8.)))
                    .border_color(neon())
                    // A press beside the text leaves the keyboard in it.
                    .on_mouse_down(MouseButton::Left, {
                        let editor = editor.clone();
                        move |_, window, cx| {
                            window.prevent_default();
                            editor.update(cx, |e, cx| e.focus(window, cx));
                        }
                    })
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(META_SIZE)
                            .text_color(muted())
                            .child(about(on)),
                    )
                    .children(were(on))
                    .child(
                        Textarea::new(editor)
                            .appearance(false)
                            .bordered(false)
                            .text_size(BODY_SIZE),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(add.h(px(24.)))
                            .child(
                                button_box("comment-cancel")
                                    .h(px(24.))
                                    .child("cancel")
                                    .on_click(cx.listener(|p, _, window, cx| p.cancel(window, cx))),
                            )
                            .child(div().flex_1())
                            .child(small("comment-copy", "copy lines").on_click(cx.listener(
                                |p, _, _, cx| {
                                    if let Some(d) = &p.draft {
                                        let text = d.about().quote.join("\n");
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }
                                },
                            ))),
                    ),
            )
            .into_any_element()
    }
}

/// Where a comment's lines are, or that they are gone.
fn about(c: &Comment) -> String {
    let at = place(name_of(&c.path), c.from, c.to);
    if c.gone {
        format!("{at} · {GONE}")
    } else {
        at
    }
}

/// The lines a comment was on, when they are not there any more to be seen.
fn were(c: &Comment) -> Option<Div> {
    c.gone.then(|| {
        let mut lines: Vec<String> = c
            .quote
            .iter()
            .take(4)
            .map(|l| layout_line(l, &[]).0.into())
            .collect();
        if c.quote.len() > 4 {
            lines.push("…".into());
        }
        div()
            .px(px(6.))
            .py(px(3.))
            .bg(panel())
            .font_family(FONT_MONO)
            .text_size(px(SIZE))
            .text_color(muted())
            .children(lines)
    })
}

/// The room a comment stands in, between the lines.
fn boxed() -> Div {
    div()
        .w_full()
        .bg(panel())
        .px(px(12.))
        .py(px(8.))
        .font_family(FONT_UI)
        .text_color(ink())
}

/// A word that acts: quiet until the pointer is on it.
pub(super) fn small(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .text_size(META_SIZE)
        .text_color(muted())
        .cursor_pointer()
        .hover(|s| s.text_color(accent_text()))
        .child(label.into())
}

/// The last part of a path.
pub(super) fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn number(n: String, digits: usize) -> Div {
    div()
        .flex_none()
        // a digit of the mono font is 0.6 of its size wide
        .w(px(digits as f32 * SIZE * 0.6 + 8.))
        .pr(px(6.))
        .text_right()
        .child(n)
}

/// The ground of a line: what happened to it, an edit that just landed over that, the user's pick over
/// all.
fn shaded<E: Styled>(el: E, look: Look) -> E {
    let ground = match look.mark {
        Some(Mark::Old) => Some(tint(bad(), 0.12)),
        Some(Mark::New) => Some(tint(success(), 0.14)),
        _ => None,
    };
    let ground = look.fresh.map(|a| tint(neon(), a)).or(ground);
    let ground = if look.picked {
        Some(accent_soft())
    } else {
        ground
    };
    match ground {
        Some(ground) => el.bg(ground),
        None => el,
    }
}

/// `runs` with a background on `part`: the runs are cut at its edges, and the gaps in it filled.
fn with_ground(
    runs: &[(Range<usize>, HighlightStyle)],
    part: Range<usize>,
    bg: Rgba,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let on = |style: HighlightStyle| HighlightStyle {
        background_color: Some(bg.into()),
        ..style
    };
    let mut out = Vec::with_capacity(runs.len() + 4);
    let mut at = part.start;
    for (r, style) in runs {
        let inside = r.start.max(part.start)..r.end.min(part.end);
        if inside.is_empty() {
            if r.start >= part.end && at < part.end {
                out.push((at..part.end, on(HighlightStyle::default())));
                at = part.end;
            }
            out.push((r.clone(), *style));
            continue;
        }
        if r.start < inside.start {
            out.push((r.start..inside.start, *style));
        }
        if at < inside.start {
            out.push((at..inside.start, on(HighlightStyle::default())));
        }
        out.push((inside.clone(), on(*style)));
        at = inside.end;
        if inside.end < r.end {
            out.push((inside.end..r.end, *style));
        }
    }
    if at < part.end {
        out.push((at..part.end, on(HighlightStyle::default())));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marked_part_cuts_the_colours_and_fills_the_gaps() {
        let red = HighlightStyle {
            color: Some(gpui::red()),
            ..HighlightStyle::default()
        };
        let runs = [(0..4, red), (8..12, red), (14..16, red)];
        let out = with_ground(&runs, 2..10, neon());
        let seen: Vec<_> = out
            .iter()
            .map(|(r, s)| (r.clone(), s.color.is_some(), s.background_color.is_some()))
            .collect();
        assert_eq!(
            seen,
            [
                (0..2, true, false),
                (2..4, true, true),
                (4..8, false, true),
                (8..10, true, true),
                (10..12, true, false),
                (14..16, true, false),
            ]
        );
        // no colours at all, and a part between two of them
        assert_eq!(with_ground(&[], 1..3, neon()).len(), 1);
        let between = with_ground(&runs, 5..7, neon());
        assert_eq!(between[1].0, 5..7);
        assert!(between.windows(2).all(|w| w[0].0.end <= w[1].0.start));
    }

    #[test]
    fn an_edit_glows_and_settles_to_a_mark() {
        assert!(glow(0.) > glow(0.3) && glow(0.3) > glow(1.));
        assert_eq!(glow(1.), glow(5.));
        assert!(glow(1.) > 0.);
    }
}
