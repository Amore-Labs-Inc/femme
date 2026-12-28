//! `diffs`: the button of the right strip that opens the code beside the chat (`code_dock.rs`), and a
//! card with the last few changes the session on show made to files, for a chat that works in no
//! repository: the code panel offers it then. The card grows out of the strip like btw's (no scrim,
//! no modality), newest change first.
//!
//! Nothing is asked of the box: an agent's `Edit`, `MultiEdit`, `Write`, `NotebookEdit` and
//! `apply_patch` calls are transcript items whose input holds what was replaced by what
//! ([`Transcript::edits`]), so the card diffs those. It is what the agent said it changed, not the
//! state of the files: a later edit by hand, or by a shell command, is not in it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, deferred, div, px, Bounds, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    MouseDownEvent, ParentElement as _, Pixels, Render, Rgba, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
};
use similar::{ChangeTag, TextDiff};

use super::ToggleCode;
use crate::motion;
use crate::theme::{
    self, bad, ink, muted, paper, success, BODY_SIZE, FONT_MONO, FONT_UI, META_SIZE,
};
use crate::transcript::items::FileEdit;
use crate::transcript::Transcript;
use crate::ui::{self, meta, Glyph};

/// How many changes the card shows.
const SHOWN: usize = 5;
/// Width of the card: a line of code wants more room than a btw answer.
const CARD_W: Pixels = px(560.);
/// Its tallest list; the rest scrolls.
const LIST_MAX: Pixels = px(520.);
/// The most lines one change shows; the rest is counted (`… 240 more lines`). A `Write` of a whole
/// file would otherwise push the other four out of sight.
const LINES_MAX: usize = 60;
/// Unchanged lines kept around a change.
const CONTEXT: usize = 2;

/// One line of a diff, as it is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    /// Unchanged, for context.
    Same(String),
    /// Taken out.
    Old(String),
    /// Put in.
    New(String),
    /// Lines left out between two changes, or past [`LINES_MAX`].
    Gap(String),
}

/// The lines of one change: each replaced text against its replacement, [`CONTEXT`] unchanged
/// lines around every change and a gap between far ones, at most [`LINES_MAX`] in all. A patch is
/// shown in its own notation.
pub(crate) fn lines(edit: &FileEdit) -> Vec<Line> {
    let mut out = Vec::new();
    if let Some(patch) = &edit.patch {
        out.extend(patch.lines().map(|l| match l.as_bytes().first() {
            Some(b'+') => Line::New(l[1..].to_owned()),
            Some(b'-') => Line::Old(l[1..].to_owned()),
            _ => Line::Same(l.trim_start_matches(' ').to_owned()),
        }));
    }
    for (i, (old, new)) in edit.hunks.iter().enumerate() {
        if i > 0 {
            out.push(Line::Gap("⋯".into()));
        }
        let diff = TextDiff::from_lines(old.as_str(), new.as_str());
        for (g, group) in diff.grouped_ops(CONTEXT).iter().enumerate() {
            if g > 0 {
                out.push(Line::Gap("⋯".into()));
            }
            for change in group.iter().flat_map(|op| diff.iter_changes(op)) {
                // a tab is drawn as nothing: four spaces keep the indentation readable
                let text = change
                    .value()
                    .trim_end_matches(['\n', '\r'])
                    .replace('\t', "    ");
                out.push(match change.tag() {
                    ChangeTag::Equal => Line::Same(text),
                    ChangeTag::Delete => Line::Old(text),
                    ChangeTag::Insert => Line::New(text),
                });
            }
        }
    }
    if out.len() > LINES_MAX {
        let more = out.len() - LINES_MAX;
        out.truncate(LINES_MAX);
        let s = if more == 1 { "" } else { "s" };
        out.push(Line::Gap(format!("… {more} more line{s}")));
    }
    out
}

/// A path cut to its last three parts (`…/src/app/diffs.rs`): the card is narrow and the file's
/// name is what tells the changes apart.
pub(crate) fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 3 {
        return path.to_owned();
    }
    format!("…/{}", parts[parts.len() - 3..].join("/"))
}

/// The diffs button and its card.
pub(crate) struct Diffs {
    transcript: Entity<Transcript>,
    open: bool,
    /// The button's bounds, measured each frame, so a press on it does not count as "outside".
    button: Rc<Cell<Bounds<Pixels>>>,
    _subs: Vec<Subscription>,
}

/// The button was pressed with the card closed: the code is asked for.
pub(super) struct Pressed;

impl EventEmitter<Pressed> for Diffs {}

impl Diffs {
    /// A closed card for `transcript`'s session.
    pub(crate) fn new(transcript: Entity<Transcript>, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        // The changes are items: while the card is open a new one shows as it lands, and a long
        // one's input is fetched.
        subs.push(cx.observe(&transcript, |this, _, cx| {
            if this.open {
                this.fetch(cx);
                cx.notify();
            }
        }));
        // Esc closes it wherever the keyboard is; the card takes nothing else.
        let this = cx.weak_entity();
        subs.push(cx.intercept_keystrokes(move |ev, _, cx| {
            if ev.keystroke.key != "escape" {
                return;
            }
            this.update(cx, |this, cx| {
                if this.open {
                    this.close(cx);
                    cx.stop_propagation();
                }
            })
            .ok();
        }));
        Diffs {
            transcript,
            open: false,
            button: Rc::new(Cell::new(Bounds::default())),
            _subs: subs,
        }
    }

    /// Asks the transcript for the inputs it has not fetched (the long ones), off this update: the
    /// transcript may be the one telling us it changed.
    fn fetch(&self, cx: &mut Context<Self>) {
        let transcript = self.transcript.clone();
        cx.defer(move |cx| transcript.update(cx, |t, cx| t.fetch_edits(SHOWN, cx)));
    }

    pub(super) fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.fetch(cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    /// The button: pink while the card is open, occluding the strip under it like the board's.
    fn button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = if self.open {
            ui::icon_button_on("diffs", Glyph::Diff)
        } else {
            ui::icon_button("diffs", Glyph::Diff)
        };
        button
            .occlude()
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("code: diffs and files beside the chat")
                    .action(&ToggleCode, None)
                    .build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.open {
                    this.close(cx)
                } else {
                    cx.emit(Pressed);
                }
            }))
    }

    /// One change: its file, then its lines.
    fn change(ix: usize, edit: &FileEdit) -> Div {
        let head = div()
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .text_color(ink())
            .truncate()
            .child(if edit.loading {
                format!("{} · loading…", short_path(&edit.path))
            } else {
                short_path(&edit.path)
            });
        let line = |sign: &'static str, text: &str, color: Rgba, tint: Option<Rgba>| {
            div()
                .flex()
                .gap(px(6.))
                .px(px(4.))
                .when_some(tint, |d, tint| d.bg(tint))
                .text_color(color)
                .child(div().flex_none().w(px(8.)).child(sign))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(text.to_owned()),
                )
        };
        let tint = |c: Rgba| Some(Rgba { a: 0.14, ..c });
        let body = ui::ruled(
            div()
                .id(("diff-body", ix))
                .flex()
                .flex_col()
                .py(px(3.))
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
                .line_height(px(17.))
                .children(lines(edit).iter().map(|l| match l {
                    Line::Same(t) => line(" ", t, muted(), None),
                    Line::Old(t) => line("-", t, bad(), tint(bad())),
                    Line::New(t) => line("+", t, success(), tint(success())),
                    Line::Gap(t) => line(" ", t, muted(), None),
                })),
        );
        div().flex().flex_col().gap(px(3.)).child(head).child(body)
    }

    /// The card: a title bar and the changes, newest first.
    fn card(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let edits = self.transcript.read(cx).edits(SHOWN);
        let list = if edits.is_empty() {
            div()
                .id("diffs-empty")
                .py(px(8.))
                .child(meta("no file changes in this chat yet"))
        } else {
            div()
                .id("diffs-list")
                .flex()
                .flex_col()
                .gap(px(10.))
                .max_h(LIST_MAX)
                .overflow_y_scroll()
                .children(edits.iter().enumerate().map(|(i, e)| Self::change(i, e)))
        };
        let button = self.button.clone();
        let mut card = ui::ruled(
            div()
                .id("diffs-card")
                .occlude()
                .flex()
                .flex_col()
                .w(CARD_W)
                .bg(paper())
                .font_family(FONT_UI)
                .text_size(BODY_SIZE)
                .text_color(ink()),
        );
        card.style().box_shadow = Some(theme::hard_shadow());
        card.on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            // A press on the button is its own: it toggles, and must not read as "outside".
            if !button.get().contains(&ev.position) {
                this.close(cx);
            }
        }))
        .child(ui::tb("latest diffs"))
        .child(div().p(px(8.)).child(list))
    }
}

impl Render for Diffs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = motion::appear("diffs-card", self.open, window, cx);
        let measured = self.button.clone();
        div()
            .id("diffs")
            .relative()
            .flex_none()
            .child(self.button(cx))
            .child(
                canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            // It grows out of the strip to the left of the button, fading up, and goes the same way.
            .when_some(a, |d, a| {
                d.child(deferred(
                    div()
                        .absolute()
                        .top_0()
                        .left(-CARD_W - px(10.))
                        .opacity(a.opacity())
                        .child(self.card(cx)),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(hunks: &[(&str, &str)]) -> FileEdit {
        FileEdit {
            seq: 1,
            path: "/w/a.rs".into(),
            hunks: hunks
                .iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect(),
            patch: None,
            loading: false,
        }
    }

    #[test]
    fn a_change_is_its_old_and_new_lines_with_context() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nb\nc\nd\nE\nf\ng\nh\n";
        let same = |t: &str| Line::Same(t.into());
        assert_eq!(
            lines(&edit(&[(old, new)])),
            [
                same("c"),
                same("d"),
                Line::Old("e".into()),
                Line::New("E".into()),
                same("f"),
                same("g"),
            ]
        );
        // A new file is all additions; a tab keeps its width.
        assert_eq!(
            lines(&edit(&[("", "x\n\ty\n")])),
            [Line::New("x".into()), Line::New("    y".into())]
        );
        // Two replacements of one call are set apart.
        assert_eq!(
            lines(&edit(&[("a", "b"), ("c", "d")])),
            [
                Line::Old("a".into()),
                Line::New("b".into()),
                Line::Gap("⋯".into()),
                Line::Old("c".into()),
                Line::New("d".into()),
            ]
        );
    }

    #[test]
    fn a_long_change_is_cut_and_says_how_much_is_left() {
        let big: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let got = lines(&edit(&[("", &big)]));
        assert_eq!(got.len(), LINES_MAX + 1);
        assert_eq!(got.last(), Some(&Line::Gap("… 40 more lines".into())));
    }

    #[test]
    fn a_patch_reads_in_its_own_signs() {
        let mut e = edit(&[]);
        e.patch = Some("*** Update File: a.rs\n@@\n-old\n+new\n same\n".into());
        assert_eq!(
            lines(&e)[2..],
            [
                Line::Old("old".into()),
                Line::New("new".into()),
                Line::Same("same".into())
            ]
        );
    }

    #[test]
    fn a_long_path_keeps_its_last_three_parts() {
        assert_eq!(
            short_path("/home/cem/femme/desktop/src/app/diffs.rs"),
            "…/src/app/diffs.rs"
        );
        assert_eq!(short_path("src/a.rs"), "src/a.rs");
    }
}
