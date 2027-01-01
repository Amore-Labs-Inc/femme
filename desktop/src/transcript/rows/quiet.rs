//! The row of a message that is not the user's ([`quiet`]): who says it and its first words, muted,
//! on one line; a click shows all of it.

use femme_proto::state::ItemStatus;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, relative, AnyElement, Context, Div, HighlightStyle, InteractiveElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _,
};

use super::super::attach;
use super::super::live::Transcript;
use super::super::quiet::{self, Quiet};
use super::super::select::{self, Sel, Selectable};
use super::{chevron, column, hhmm};
use crate::theme::{ink, muted, panel};
use crate::ui::meta;

impl Transcript {
    /// The message `seq` as such a row, when it is not the user's.
    pub(super) fn quiet_row(
        &mut self,
        seq: u64,
        sel: &Sel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (text, _) = self.text_of(seq);
        let e = self.items.get(seq)?;
        let mut q = quiet::of(&text, self.items.json(e))?;
        let at = q.at.unwrap_or(e.item.ts);
        let waits = e.item.status != ItemStatus::Completed;
        let (said, files) = attach::split(&q.text);
        q.text = said;
        let row = self.quiet_line(seq, &q, Some(at), sel, cx);
        let files = self.attached(seq, &files, cx);
        // that the agent read it is no news of a message the user did not send
        let state = self.delivery_line(seq, cx).filter(|_| waits);
        let under = !files.is_empty() || state.is_some();
        Some(column(row.when(under, |d| {
            d.child(
                div()
                    .pl(px(18.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(4.))
                    .children(files)
                    .children(state),
            )
        })))
    }

    /// The line of `q`, and all of it under the line while the row `seq` is open.
    pub(super) fn quiet_line(
        &self,
        seq: u64,
        q: &Quiet,
        at: Option<i64>,
        sel: &Sel,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.open.contains(&seq);
        let who = HighlightStyle {
            color: Some(ink().into()),
            ..HighlightStyle::default()
        };
        // closed, a copy of the line has the message, not its first words
        let says = match open && !q.short {
            true => q.who.clone(),
            false => format!("{} · {}", q.who, q.line),
        };
        let line = Selectable::new(sel.slot(), says)
            .highlights([(0..q.who.len(), who)])
            .when(!open, |l| l.stands_for(format!("{} · {}", q.who, q.text)));
        let head = div()
            .id(("quiet", seq))
            .flex()
            .items_center()
            .gap(px(6.))
            .py(px(1.))
            .cursor_pointer()
            .hover(|s| s.bg(panel()))
            .on_click(cx.listener(move |this, click, _, cx| {
                if select::plain_click(click) {
                    this.toggle(seq, cx);
                }
            }))
            .child(chevron(open))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // not `truncate`: a selection that begins in a clipped text ends in it
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.))
                    .text_color(muted())
                    .child(line),
            )
            .when_some(at, |d, at| d.child(meta(hhmm(at)).flex_none()));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(head)
            .when(open && !q.text.is_empty(), |d| {
                d.child(
                    div()
                        .pl(px(18.))
                        .pb(px(4.))
                        .text_size(px(13.))
                        .line_height(relative(1.45))
                        .text_color(ink())
                        .child(Selectable::new(sel.slot(), q.text.clone())),
                )
            })
    }
}
