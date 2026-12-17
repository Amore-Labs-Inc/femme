//! `delete…` at the bottom of an opened app, apart from its other buttons, and the typed
//! confirmation it opens: what goes (`delete.what`), a box for the data (volumes) when there is
//! any, and a field the sentence is typed into. The delete button works only once the typed text
//! is the sentence exactly; nothing is filled in for the user and there is no paste button.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};

use super::detail::Opened;
use super::model::{self, Detail};
use super::{meta, sel, small_button, small_off, Apps, Note};
use crate::theme::{bad, ink, muted, BODY_SIZE, FONT_MONO, META_SIZE};
use crate::ui;

/// The typed confirmation, open.
pub(super) struct Sheet {
    typed: Entity<InputState>,
    volumes: bool,
    sending: bool,
    _change: Subscription,
}

impl Apps {
    fn open_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = cx.new(|cx| InputState::new(window, cx));
        typed.update(cx, |t, cx| t.focus(window, cx));
        // Each key typed decides again whether the button works.
        let change = cx.subscribe_in(&typed, window, |_, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                cx.notify();
            }
        });
        self.armed = None;
        if let Some(o) = self.opened.as_mut() {
            o.delete = Some(Sheet {
                typed,
                volumes: false,
                sending: false,
                _change: change,
            });
        }
        cx.notify();
    }

    fn send_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let Some(Ok(d)) = o.detail.as_ref() else {
            return;
        };
        let Some(plan) = d.delete.clone() else { return };
        let Some(sheet) = o.delete.as_mut() else {
            return;
        };
        let typed = sheet.typed.read(cx).value().to_string();
        if sheet.sending || !model::may_delete(&typed, &plan) {
            return;
        }
        sheet.sending = true;
        let id = o.id.clone();
        let body = model::delete_body(&typed, plan.volumes && sheet.volumes);
        self.call(
            "POST",
            model::app_path(&id, "/delete"),
            body,
            window,
            cx,
            move |this, answer, window, cx| match answer {
                Ok(body) => {
                    this.note = Some(Note::Said(model::parse_done(&body)));
                    if this.opened.as_ref().is_some_and(|o| o.id == id) {
                        this.back(cx);
                    }
                    this.load_list(false, window, cx);
                }
                Err(f) => {
                    if let Some(s) = this.opened_as(&id).and_then(|o| o.delete.as_mut()) {
                        s.sending = false;
                    }
                    this.note = Some(Note::Failed(format!("delete: {}", f.why)));
                }
            },
        );
        cx.notify();
    }

    /// The bottom of the opened app: `delete…`, or the confirmation. Nothing for an app FEMME
    /// cannot delete.
    pub(super) fn delete_part(
        &self,
        o: &Opened,
        d: &Detail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let plan = d.delete.as_ref()?;
        let gap = div().h(px(28.));
        let Some(sheet) = &o.delete else {
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .child(gap)
                    .child(div().h(px(1.)).bg(muted()))
                    .child(
                        div().flex().px(px(6.)).pt(px(8.)).child(
                            small_button("app-delete", "delete…")
                                .text_color(bad())
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.open_delete(window, cx)),
                                ),
                        ),
                    )
                    .into_any_element(),
            );
        };
        let typed = sheet.typed.read(cx).value().to_string();
        let ok = model::may_delete(&typed, plan);
        let volumes = sheet.volumes;
        let what = plan
            .what
            .iter()
            .map(|w| format!("· {w}"))
            .collect::<Vec<_>>()
            .join("\n");
        let button = if sheet.sending {
            small_off("app-delete-go", "deleting…")
        } else if ok {
            small_button("app-delete-go", "delete")
                .text_color(bad())
                .border_color(bad())
                .on_click(cx.listener(|this, _, window, cx| this.send_delete(window, cx)))
        } else {
            small_off("app-delete-go", "delete")
        };
        Some(
            div()
                .flex()
                .flex_col()
                .child(gap)
                .child(
                    ui::ruled(div())
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .mx(px(6.))
                        .p(px(8.))
                        .border_color(bad())
                        .child(div().text_color(bad()).child("delete this app for good"))
                        .child(meta("this takes away:"))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(META_SIZE)
                                .child(sel("app-delete-what", what)),
                        )
                        .when(plan.volumes, |d| {
                            d.child(
                                div().flex().child(
                                    small_button(
                                        "app-delete-volumes",
                                        if volumes {
                                            "[x] also delete its data (volumes)"
                                        } else {
                                            "[ ] also delete its data (volumes)"
                                        },
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(s) =
                                                this.opened.as_mut().and_then(|o| o.delete.as_mut())
                                            {
                                                s.volumes = !s.volumes;
                                            }
                                            cx.notify();
                                        },
                                    )),
                                ),
                            )
                        })
                        .child(meta("type this sentence to delete:"))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(META_SIZE)
                                .child(sel("app-delete-sentence", plan.sentence.clone())),
                        )
                        .child(
                            ui::ruled(div()).px(px(4.)).border_color(ink()).child(
                                Input::new(&sheet.typed)
                                    .appearance(false)
                                    .bordered(false)
                                    .text_size(BODY_SIZE),
                            ),
                        )
                        .child(div().flex().gap(px(4.)).child(button).child(
                            small_button("app-delete-cancel", "cancel").on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(o) = this.opened.as_mut() {
                                        o.delete = None;
                                    }
                                    cx.notify();
                                },
                            )),
                        )),
                )
                .into_any_element(),
        )
    }
}
