//! The `keys` tab: the flat key vault (`docs/keys.md`, `Req::Keys`). Each key's name and what it
//! is for; `eye` shows its value for 30 seconds (`POST /api/apps/vault/<NAME>/reveal`, answered
//! only to an enrolled device) with copy; `replace` puts a new value (and line) under the name;
//! `remove` asks on a second click; `+ add key` adds one. A typed value leaves memory with its
//! field once it is saved or given up.

use std::time::Instant;

use femme_proto::rpc::{KeyInfo, KeyOp};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AppContext as _, Context, Div, Entity, InteractiveElement as _, ParentElement as _,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::input::{Input, InputState};

use super::model;
use super::secret::Whose;
use super::{key_named, meta, sel, small_button, small_off, Apps, Note};
use crate::theme::{bad, ink, muted, panel, BODY_SIZE, FONT_MONO, META_SIZE};
use crate::ui;

/// What the keys tab holds.
#[derive(Default)]
pub(super) struct KeysTab {
    pub list: Option<Vec<KeyInfo>>,
    pub loading: bool,
    pub failed: Option<String>,
    pub edit: Option<KeyEdit>,
}

impl KeysTab {
    /// Drops the fields being typed in.
    pub(super) fn forget(&mut self) {
        self.edit = None;
    }
}

/// A key being added (`replacing: None`) or given a new value.
pub(super) struct KeyEdit {
    replacing: Option<String>,
    name: Entity<InputState>,
    about: Entity<InputState>,
    value: Entity<InputState>,
    saving: bool,
}

impl Apps {
    /// Sends `op` to the vault; the list it answers with is shown.
    fn keys_op(
        &mut self,
        op: KeyOp,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<(), String>) + 'static,
    ) {
        let sent = self.source.keys(op, cx);
        self.keys.loading = true;
        cx.spawn_in(window, async move |this, cx| {
            let got = sent.await;
            this.update(cx, |this, cx| {
                this.keys.loading = false;
                match got {
                    Ok(list) => {
                        this.keys.list = Some(list);
                        this.keys.failed = None;
                        done(this, Ok(()));
                    }
                    Err(why) => done(this, Err(why)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn load_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.loading {
            return;
        }
        self.keys_op(KeyOp::List, window, cx, |this, r| {
            if let Err(why) = r {
                this.keys.failed = Some(why);
            }
        });
    }

    fn reveal_key(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = format!("{}/vault/{}/reveal", model::PATH, model::seg(&name));
        self.call(
            "POST",
            path,
            String::new(),
            window,
            cx,
            move |this, answer, window, cx| match answer
                .map_err(|f| f.why)
                .and_then(|b| model::parse_revealed(&b))
            {
                Ok(value) => {
                    this.reveals.put(Whose::Key(name), value, Instant::now());
                    this.tick_reveals(window, cx);
                }
                Err(why) => this.note = Some(Note::Failed(format!("{name}: {why}"))),
            },
        );
    }

    /// Opens the fields to add a key, or to replace `replacing`'s value.
    fn edit_key(&mut self, replacing: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let about_now = replacing
            .as_deref()
            .and_then(|n| key_named(self.keys.list.as_deref().unwrap_or(&[]), n))
            .map(|k| k.about.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("NAME");
            if let Some(n) = &replacing {
                s.set_value(n.clone(), window, cx);
            }
            s
        });
        let about = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("what it is for");
            s.set_value(about_now, window, cx);
            s
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("value")
                .masked(true)
        });
        let first = if replacing.is_some() { &value } else { &name };
        first.update(cx, |f, cx| f.focus(window, cx));
        self.armed = None;
        self.keys.edit = Some(KeyEdit {
            replacing,
            name,
            about,
            value,
            saving: false,
        });
        cx.notify();
    }

    fn save_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.keys.edit.as_mut() else {
            return;
        };
        if e.saving {
            return;
        }
        let name = e.name.read(cx).value().trim().to_owned();
        let about = e.about.read(cx).value().trim().to_owned();
        let value = e.value.read(cx).value().to_string();
        let why = if !model::valid_name(&name) {
            Some("a name is capitals, digits and _, not starting with a digit")
        } else if value.is_empty() {
            Some("type or paste the value")
        } else {
            None
        };
        if let Some(why) = why {
            self.note = Some(Note::Failed(why.into()));
            cx.notify();
            return;
        }
        e.saving = true;
        self.reveals.hide(&Whose::Key(name.clone()));
        self.keys_op(
            KeyOp::Put {
                name: name.clone(),
                about,
                value,
            },
            window,
            cx,
            move |this, r| match r {
                Ok(()) => {
                    // The value leaves memory with its field.
                    this.keys.edit = None;
                    this.note = Some(Note::Said(format!("{name}: saved")));
                }
                Err(why) => {
                    if let Some(e) = this.keys.edit.as_mut() {
                        e.saving = false;
                    }
                    this.note = Some(Note::Failed(format!("{name}: {why}")));
                }
            },
        );
    }

    fn remove_key(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.second_click(&format!("rm-key:{name}")) {
            cx.notify();
            return;
        }
        self.reveals.hide(&Whose::Key(name.clone()));
        self.keys_op(
            KeyOp::Remove { name: name.clone() },
            window,
            cx,
            move |this, r| {
                this.note = Some(match r {
                    Ok(()) => Note::Said(format!("{name}: removed")),
                    Err(why) => Note::Failed(format!("{name}: {why}")),
                })
            },
        );
    }

    /// The fields of the key being added or replaced.
    fn key_fields(&self, e: &KeyEdit, cx: &mut Context<Self>) -> Div {
        let field = |state: &Entity<InputState>| {
            ui::ruled(div()).px(px(4.)).border_color(ink()).child(
                Input::new(state)
                    .appearance(false)
                    .bordered(false)
                    .text_size(BODY_SIZE),
            )
        };
        let title = match &e.replacing {
            Some(n) => format!("a new value for {n}"),
            None => "a new key".to_owned(),
        };
        let buttons = if e.saving {
            div().flex().child(small_off("key-saving", "saving…"))
        } else {
            div()
                .flex()
                .gap(px(4.))
                .child(
                    small_button("key-save", "save")
                        .on_click(cx.listener(|this, _, window, cx| this.save_key(window, cx))),
                )
                .child(small_button("key-cancel", "cancel").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.keys.edit = None;
                        cx.notify();
                    },
                )))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .mx(px(6.))
            .my(px(6.))
            .p(px(6.))
            .bg(panel())
            .child(meta(title))
            .when(e.replacing.is_none(), |d| d.child(field(&e.name)))
            .child(field(&e.about))
            .child(field(&e.value))
            .child(buttons)
    }

    /// One key: its name and what it is for, the value while it shows, and its buttons.
    fn key_row(&self, k: &KeyInfo, now: Instant, cx: &mut Context<Self>) -> Div {
        let whose = Whose::Key(k.name.clone());
        let shown = self.reveals.get(&whose, now).map(str::to_owned);
        let mut buttons = div().flex().flex_none().items_center().gap(px(4.));
        if shown.is_some() {
            let left = self.reveals.left(&whose, now).unwrap_or(0);
            let (w1, w2) = (whose.clone(), whose.clone());
            buttons = buttons
                .child(meta(format!("{left}s")))
                .child(
                    small_button(format!("key-copy-{}", k.name), "copy")
                        .on_click(cx.listener(move |this, _, _, cx| this.copy_shown(&w1, cx))),
                )
                .child(
                    small_button(format!("key-hide-{}", k.name), "hide").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.reveals.hide(&w2);
                            cx.notify();
                        },
                    )),
                );
        } else {
            let name = k.name.clone();
            buttons = buttons.child(
                small_button(format!("key-eye-{}", k.name), "eye")
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("show for 30 seconds")
                            .build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.reveal_key(name.clone(), window, cx)
                    })),
            );
        }
        let (n1, n2) = (k.name.clone(), k.name.clone());
        let armed = self.armed.as_deref() == Some(format!("rm-key:{}", k.name).as_str());
        buttons = buttons
            .child(
                small_button(format!("key-replace-{}", k.name), "replace").on_click(cx.listener(
                    move |this, _, window, cx| this.edit_key(Some(n1.clone()), window, cx),
                )),
            )
            .child(
                small_button(
                    format!("key-remove-{}", k.name),
                    if armed {
                        "remove? click again"
                    } else {
                        "remove"
                    },
                )
                .when(armed, |b| b.text_color(bad()))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.remove_key(n2.clone(), window, cx)),
                ),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(6.))
            .py(px(4.))
            .border_b_1()
            .border_color(crate::theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .font_family(FONT_MONO)
                            .text_size(META_SIZE)
                            .child(sel(format!("key-name-{}", k.name), k.name.clone())),
                    )
                    .child(buttons),
            )
            .when(!k.about.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(muted())
                        .child(sel(format!("key-about-{}", k.name), k.about.clone())),
                )
            })
            .when_some(shown, |d, v| {
                d.child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(META_SIZE)
                        .child(sel(format!("key-value-{}", k.name), v)),
                )
            })
    }

    /// The keys tab.
    pub(super) fn keys_view(&self, _window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let body = div()
            .id("keys-list")
            .flex()
            .flex_col()
            .px(px(4.))
            .pb(px(8.));
        let mut body = body.child(Self::heading(
            format!(
                "key vault{}",
                self.keys
                    .list
                    .as_ref()
                    .map_or(String::new(), |l| format!(" {}", l.len()))
            ),
            None,
        ));
        body = body.child(
            div()
                .px(px(6.))
                .pb(px(4.))
                .child(meta("agents see a key's name and line, never its value")),
        );
        if let Some(why) = &self.keys.failed {
            body = body.child(
                div()
                    .px(px(6.))
                    .text_color(bad())
                    .child(sel("keys-failed", why.clone())),
            );
        }
        match &self.keys.list {
            None if self.keys.failed.is_none() => {
                body = body.child(div().px(px(6.)).child(meta("asking the daemon…")))
            }
            None => {}
            Some(list) if list.is_empty() => {
                body = body.child(div().px(px(6.)).child(meta("no keys yet")))
            }
            Some(list) => {
                let now = Instant::now();
                let mut list: Vec<&KeyInfo> = list.iter().collect();
                list.sort_by(|a, b| a.name.cmp(&b.name));
                for k in list {
                    body = body.child(self.key_row(k, now, cx));
                    if let Some(e) = self
                        .keys
                        .edit
                        .as_ref()
                        .filter(|e| e.replacing.as_deref() == Some(k.name.as_str()))
                    {
                        body = body.child(self.key_fields(e, cx));
                    }
                }
            }
        }
        match self.keys.edit.as_ref().filter(|e| e.replacing.is_none()) {
            Some(e) => body.child(self.key_fields(e, cx)),
            None => {
                body.child(div().flex().px(px(6.)).pt(px(6.)).child(
                    small_button("key-add", "+ add key").on_click(
                        cx.listener(|this, _, window, cx| this.edit_key(None, window, cx)),
                    ),
                ))
            }
        }
    }
}
