//! How the code panel is drawn: the bar with the repository, the row of ranges and layouts, the
//! changed files, the file's own row with its versions, the lines, and the comments that wait.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, deferred, div, list, px, relative, AnyElement, App, ClickEvent, Context, Div,
    ElementId, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::input::Copy as CopyAction;
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;

use super::comments::{place, summary};
use super::model::{short, FileChange, Range, Repo};
use super::panel::{to_the_second, version_name, Menu, Panel, ToApp};
use super::rows::{name_of, small};
use super::versions::Version;
use crate::google::when;
use crate::theme::{
    accent_soft, bad, bar_dim, goal_met, ink, muted, panel, paper, warn_text, BODY_SIZE, FONT_MONO,
    FONT_UI, META_SIZE,
};
use crate::transcript::select::input_has_selection;
use crate::ui::{
    button_box, button_dark, button_held, icon, menu, menu_item, name_bar, ruled_sides, win, Glyph,
};

/// The height of the buttons on the panel's bars.
const BUTTON: f32 = 24.;
/// The file list: its width beside the code in the wide layout, its height above it otherwise.
const FILES_W: f32 = 230.;
const FILES_H: f32 = 116.;

/// A button that is held while what it names is on show.
fn tab(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let b = if on { button_held(id) } else { button_box(id) };
    b.h(px(BUTTON)).px(px(7.)).child(label.into())
}

fn tip(
    b: Stateful<Div>,
    words: impl Into<SharedString>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let words = words.into();
    b
        // The press leaves the keyboard where it is: in a message box, or in the panel.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
        .on_click(click)
}

/// `+24 −3`, each in its colour.
fn counts(add: usize, del: usize) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(5.))
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .child(div().text_color(goal_met()).child(format!("+{add}")))
        .child(div().text_color(bad()).child(format!("−{del}")))
}

/// A line of words in the middle of the panel.
fn middle(words: impl Into<SharedString>) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .p(px(16.))
        .text_color(muted())
        .child(div().max_w(px(420.)).text_center().child(words.into()))
}

/// Where there is no repository to read: what the chat itself says it changed.
fn edits(cx: &mut Context<Panel>) -> Stateful<Div> {
    tab("code-edits", "the chat's latest edits", false)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(ToApp::Edits)))
}

/// A strip across the panel, ruled below.
fn strip() -> Div {
    ruled_sides(
        div()
            .flex_none()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(5.))
            .bg(panel()),
        px(0.),
        px(0.),
        px(1.),
        px(0.),
    )
}

impl Panel {
    /// The bar: which repository, whose, on which branch; the wide switch and close.
    fn head(&self, cx: &mut Context<Self>) -> Div {
        let name = self
            .repo
            .as_ref()
            .map_or("code".to_owned(), |r| r.name.clone());
        let mut head = name_bar(name).pr(px(4.));
        if let Some(repo) = &self.repo {
            let branch = repo.branch.clone().unwrap_or_else(|| "no branch".into());
            let whose = repo.chat.as_ref().filter(|_| !repo.own);
            let words = match whose {
                Some(chat) => format!("{branch} · {chat}"),
                None => branch,
            };
            head = head.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(FONT_UI)
                    .text_size(META_SIZE)
                    .text_color(bar_dim())
                    .child(words),
            );
        }
        // Also when the one on show is none of them: the way back to those.
        let other = |r: &Repo| self.repo.as_ref().is_some_and(|now| now.root != r.root);
        if self.repos.iter().any(other) {
            let n = self.repos.len();
            head = head.child(
                self.dropdown(
                    tip(
                        tab(
                            "code-repos",
                            format!("{n} repo{}", if n == 1 { "" } else { "s" }),
                            self.menu == Some(Menu::Repos),
                        )
                        .child(icon(Glyph::Down)),
                        "the repositories this chat and its workers are in",
                        cx.listener(|p, _, _, cx| p.toggle_menu(Menu::Repos, cx)),
                    ),
                    Menu::Repos,
                    cx,
                ),
            );
        }
        let words = if self.wide {
            "back to the chat's width"
        } else {
            "coding mode: the sidebar folds and the code gets the room"
        };
        head.child(tip(
            tab("code-wide", "coding mode", self.wide),
            words,
            cx.listener(|_, _, _, cx| cx.emit(ToApp::Wide)),
        ))
        .child(tip(
            tab("code-close", "", false)
                .gap(px(2.))
                .child(icon(Glyph::Close))
                .child("close"),
            "close the code (Esc)",
            cx.listener(|_, _, _, cx| cx.emit(ToApp::Close)),
        ))
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = (self.menu != Some(menu)).then_some(menu);
        cx.notify();
    }

    /// `button` with its menu under it while that is open.
    fn dropdown(&self, button: Stateful<Div>, which: Menu, cx: &mut Context<Self>) -> Div {
        let open = self.menu == Some(which);
        div().relative().flex_none().child(button).when(open, |d| {
            let mut rows = menu()
                .id("code-menu")
                .occlude()
                .w(px(380.))
                .max_h(px(420.))
                .overflow_y_scroll()
                .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                    p.menu = None;
                    cx.notify();
                }));
            rows = match which {
                Menu::Repos => rows.children(self.repo_rows(cx)),
                Menu::Versions => rows.children(self.version_rows(cx)),
            };
            d.child(deferred(
                div().absolute().top(px(BUTTON + 4.)).right_0().child(rows),
            ))
        })
    }

    fn repo_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let row = |(i, r): (usize, &Repo)| {
            let on = self.repo.as_ref().is_some_and(|now| now.root == r.root);
            let whose = match (&r.chat, r.own) {
                (_, true) | (None, _) => "this chat".to_owned(),
                (Some(chat), false) => chat.clone(),
            };
            let root = r.root.clone();
            menu_item(("code-repo", i))
                .h(px(42.))
                .when(on, |d| d.bg(accent_soft()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(format!(
                            "{} · {}",
                            r.name,
                            r.branch.as_deref().unwrap_or("no branch")
                        )))
                        .child(
                            div()
                                .truncate()
                                .text_size(META_SIZE)
                                .text_color(muted())
                                .child(whose),
                        ),
                )
                .when(r.dirty > 0, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(META_SIZE)
                            .text_color(muted())
                            .child(format!("{} changed", r.dirty)),
                    )
                })
                .on_click(cx.listener(move |p, _, _, cx| {
                    p.menu = None;
                    p.set_repo(&root, cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        self.repos.iter().enumerate().map(row).collect()
    }

    /// What the newest stop of the version line is called: a commit on show is not the file now.
    fn now_word(&self) -> String {
        let commit = self.changes.as_ref().and_then(|c| c.commit.as_ref());
        match commit.filter(|_| matches!(self.range, Range::Last | Range::Commit(_))) {
            Some(c) => c.short().to_owned(),
            None => "now".to_owned(),
        }
    }

    fn version_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = when::now_ms();
        let row = |(i, v): (usize, &Version)| {
            let (words, meta) = match v {
                Version::Now => (self.now_word(), String::new()),
                Version::Before(s) => (version_name(v), format!("the edit: +{} −{}", s.add, s.del)),
                Version::Commit(c) => (
                    format!("{} {}", c.short(), c.subject),
                    when::mail_date(c.at, now, when::offset_at(c.at)),
                ),
            };
            menu_item(("code-version", i))
                .when(i == self.at, |d| d.bg(accent_soft()))
                .child(div().flex_1().min_w_0().truncate().child(words))
                .child(
                    div()
                        .flex_none()
                        .text_size(META_SIZE)
                        .text_color(muted())
                        .child(meta),
                )
                .on_click(cx.listener(move |p, _, _, cx| p.set_version(i, cx)))
                .into_any_element()
        };
        self.versions.iter().enumerate().map(row).collect()
    }

    /// Which changes, and how they are laid out.
    fn ranges(&self, cx: &mut Context<Self>) -> Div {
        let base = self
            .repo
            .as_ref()
            .and_then(|r| r.base.clone())
            .unwrap_or_else(|| "main".into());
        let base = base.trim_start_matches("origin/").to_owned();
        let range = |id: &'static str, label: String, words: String, to: Range| {
            tip(
                tab(id, label, self.range == to),
                words,
                cx.listener(move |p, _, _, cx| p.set_range(to.clone(), cx)),
            )
        };
        let mut row = strip()
            .child(range(
                "code-uncommitted",
                "uncommitted".into(),
                "what is changed and not committed yet".into(),
                Range::Uncommitted,
            ))
            .child(range(
                "code-last",
                "last commit".into(),
                "what the newest commit changed".into(),
                Range::Last,
            ))
            .child(range(
                "code-branch",
                format!("vs {base}"),
                format!("everything since the branch left {base}"),
                Range::Branch,
            ));
        if let Range::Commit(hash) = &self.range {
            row = row.child(tab("code-commit", short(hash).to_owned(), true));
        }
        let mut layouts = div()
            .flex()
            .flex_none()
            .gap(px(4.))
            .child(tip(
                tab("code-diff", "diff", !self.whole),
                "only what changed, and the lines around it",
                cx.listener(|p, _, _, cx| p.set_whole(false, cx)),
            ))
            .child(tip(
                tab("code-file", "file", self.whole),
                "the whole file",
                cx.listener(|p, _, _, cx| p.set_whole(true, cx)),
            ));
        if !self.whole {
            layouts = layouts
                .child(div().w(px(6.)))
                .child(tip(
                    tab("code-unified", "unified", !self.split),
                    "what went above what came",
                    cx.listener(|p, _, _, cx| p.set_split(false, cx)),
                ))
                .child(tip(
                    tab("code-split", "split", self.split),
                    "before and after side by side",
                    cx.listener(|p, _, _, cx| p.set_split(true, cx)),
                ));
        }
        row.child(div().flex_1()).child(layouts)
    }

    /// The commit on show: its subject, who and when.
    fn commit_line(&self) -> Option<Div> {
        let c = self.changes.as_ref()?.commit.as_ref()?;
        if !matches!(self.range, Range::Last | Range::Commit(_)) {
            return None;
        }
        let at = when::mail_date(c.at, when::now_ms(), when::offset_at(c.at));
        Some(
            strip()
                .bg(paper())
                .flex_nowrap()
                .child(
                    div()
                        .flex_none()
                        .font_family(FONT_MONO)
                        .text_size(META_SIZE)
                        .child(c.short().to_owned()),
                )
                .child(div().flex_1().min_w_0().truncate().child(c.subject.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_size(META_SIZE)
                        .text_color(muted())
                        .child(format!("{} · {at}", c.author)),
                ),
        )
    }

    fn file_row(&self, i: usize, f: &FileChange, cx: &mut Context<Self>) -> AnyElement {
        let on = self.path.as_ref() == Some(&f.path);
        let (folder, name) = match f.path.rsplit_once('/') {
            Some((folder, name)) => (format!("{folder}/"), name.to_owned()),
            None => (String::new(), f.path.clone()),
        };
        let (sign, color) = match f.status.as_str() {
            "A" | "?" => ("+", goal_met()),
            "D" => ("−", bad()),
            "R" => ("→", muted()),
            _ => ("•", warn_text()),
        };
        let comments = self.comments();
        let root = self.repo.as_ref().map(|r| r.root.as_str());
        let n = comments
            .iter()
            .filter(|c| c.path == f.path && Some(c.root.as_str()) == root)
            .count();
        let path = f.path.clone();
        div()
            .id(("code-path", i))
            .flex_none()
            .h(px(22.))
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .cursor_pointer()
            .when(on, |d| d.bg(accent_soft()))
            .hover(|s| s.bg(accent_soft()))
            .child(div().flex_none().w(px(10.)).text_color(color).child(sign))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .child(
                        div()
                            .flex_initial()
                            .min_w_0()
                            .truncate()
                            .text_color(muted())
                            .child(folder),
                    )
                    .child(div().flex_none().child(name)),
            )
            .when(n > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(META_SIZE)
                        .text_color(muted())
                        .child(format!("{n} ✎")),
                )
            })
            .child(if f.bin {
                div()
                    .flex_none()
                    .text_size(META_SIZE)
                    .text_color(muted())
                    .child("binary")
            } else {
                counts(f.add, f.del)
            })
            .on_click(cx.listener(move |p, _, _, cx| p.set_path(&path, cx)))
            .into_any_element()
    }

    /// The changed files: a column beside the code in the wide layout, else a short list above it.
    fn files(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let changes = self.changes.as_ref().filter(|c| !c.files.is_empty())?;
        let (add, del) = changes
            .files
            .iter()
            .fold((0, 0), |(a, d), f| (a + f.add, d + f.del));
        let n = changes.files.len() + changes.more;
        let s = if n == 1 { "" } else { "s" };
        let title = div()
            .id("code-files-fold")
            .flex_none()
            .h(px(24.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .text_size(META_SIZE)
            .text_color(muted())
            .cursor_pointer()
            .child(icon(if self.folded {
                Glyph::Right
            } else {
                Glyph::Down
            }))
            .child(div().flex_1().child(format!("{n} file{s} changed")))
            .child(counts(add, del))
            .on_click(cx.listener(|p, _, _, cx| {
                p.folded = !p.folded;
                cx.notify();
            }));
        let rows: Vec<_> = changes
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| self.file_row(i, f, cx))
            .collect();
        let more = (changes.more > 0).then(|| {
            div()
                .px(px(8.))
                .text_size(META_SIZE)
                .text_color(muted())
                .child(format!("and {} more", changes.more))
        });
        let list = div()
            .id("code-files")
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(rows)
            .children(more);
        let (rule_right, rule_below) = if self.wide { (1., 0.) } else { (0., 1.) };
        let mut all = ruled_sides(
            div().flex_none().flex().flex_col().bg(paper()),
            px(0.),
            px(rule_right),
            px(rule_below),
            px(0.),
        )
        .text_size(px(13.))
        .child(title);
        all = match (self.wide, self.folded) {
            (true, false) => all.w(px(FILES_W)).h_full().child(list.flex_1().min_h_0()),
            (false, false) => all.w_full().child(list.max_h(px(FILES_H))),
            // Folded beside the code it still says how much there is.
            (true, true) => all.w(px(FILES_W)).h_full(),
            (false, true) => all.w_full(),
        };
        Some(all.into_any_element())
    }

    /// The file on show: its name, the edit that just landed, and the versions to step to.
    fn file_head(&self, cx: &mut Context<Self>) -> Option<Div> {
        let path = self.path.clone()?;
        let (add, del) = self.shown.as_ref().map_or((0, 0), |s| s.diff.counts());
        let mut row = strip().child(
            div()
                .flex_1()
                .min_w(px(120.))
                .truncate()
                .font_family(FONT_MONO)
                .text_size(px(12.5))
                .child(path),
        );
        if let Some(landed) = &self.landed {
            let words = if landed.here {
                format!("updated · +{} −{}", landed.add, landed.del)
            } else {
                format!("changed since · +{} −{}", landed.add, landed.del)
            };
            row = row.child(tip(
                button_dark("code-landed", words)
                    .h(px(BUTTON))
                    .child(icon(Glyph::Download)),
                "go to the change",
                cx.listener(|p, _, _, cx| p.show_landed(cx)),
            ));
        } else if !self.whole && self.shown.is_some() {
            row = row.child(counts(add, del));
        }
        if self.versions.len() > 1 {
            let (at, last) = (self.at, self.versions.len() - 1);
            let step = |id: &'static str, glyph, words: &'static str, to: Option<usize>| {
                let b = tab(id, "", false).px(px(3.)).child(icon(glyph));
                match to {
                    Some(to) => tip(
                        b,
                        words,
                        cx.listener(move |p, _, _, cx| p.set_version(to, cx)),
                    ),
                    None => b.opacity(0.35).cursor_default(),
                }
            };
            let words = match &self.versions[at] {
                Version::Now => self.now_word(),
                Version::Before(s) => {
                    format!("before {}", to_the_second(s.until))
                }
                Version::Commit(c) => c.short().to_owned(),
            };
            let older = step(
                "code-older",
                Glyph::Back,
                "a version back ( [ )",
                (at < last).then_some(at + 1),
            );
            let newer = step(
                "code-newer",
                Glyph::Forward,
                "a version forward ( ] )",
                at.checked_sub(1),
            );
            let button = tip(
                // One width: the arrows beside it stay under the pointer from step to step.
                tab("code-versions", words, self.menu == Some(Menu::Versions))
                    .w(px(156.))
                    .justify_between()
                    .child(icon(Glyph::Down)),
                "every version of this file",
                cx.listener(|p, _, _, cx| p.toggle_menu(Menu::Versions, cx)),
            );
            row = row.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .child(older)
                    .child(self.dropdown(button, Menu::Versions, cx))
                    .child(newer),
            );
        }
        Some(row)
    }

    /// While an older version is on show: what the two sides are, and putting it back.
    fn version_line(&self, cx: &mut Context<Self>) -> Option<Div> {
        let v = self.versions.get(self.at).filter(|_| self.at > 0)?;
        let words = if self.whole {
            format!("the file {}", version_name(v))
        } else {
            format!("{} → now", version_name(v))
        };
        let row = strip().bg(accent_soft());
        if self.confirm {
            let name = name_of(self.path.as_deref().unwrap_or_default()).to_owned();
            return Some(
                row.child(div().flex_1().min_w(px(200.)).child(format!(
                    "Put {name} back as it was {}? What is there now is kept as a version.",
                    match v {
                        Version::Commit(c) => format!("in {}", c.short()),
                        _ => version_name(v),
                    }
                )))
                .child(
                    button_dark("code-restore-yes", "yes, put it back")
                        .h(px(BUTTON))
                        .on_click(cx.listener(|p, _, _, cx| p.restore(cx))),
                )
                .child(
                    tab("code-restore-no", "no", false).on_click(cx.listener(|p, _, _, cx| {
                        p.confirm = false;
                        cx.notify();
                    })),
                ),
            );
        }
        let mut row = row.child(div().flex_1().min_w_0().truncate().child(words));
        if self.restoring.is_some() {
            row = row.child(small("code-restoring", "putting it back…"));
        } else if self.can_restore() {
            row = row.child(tip(
                tab("code-restore", "restore this version", false),
                "asks first",
                cx.listener(|p, _, _, cx| {
                    p.confirm = true;
                    cx.notify();
                }),
            ));
        }
        Some(
            row.child(
                tab("code-now", "back to now", false)
                    .on_click(cx.listener(|p, _, _, cx| p.set_version(0, cx))),
            ),
        )
    }

    /// The comments that wait, those that were begun and left, and the way to the chat.
    fn waiting(&self, cx: &mut Context<Self>) -> Option<Div> {
        let all = self.comments();
        let left: Vec<_> = self
            .unfinished()
            .map(|c| place(name_of(&c.path), c.from, c.to))
            .collect();
        if all.is_empty() && left.is_empty() {
            return None;
        }
        let mut row = ruled_sides(strip(), px(1.), px(0.), px(0.), px(0.));
        if !left.is_empty() {
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("not finished: {}", left.join(", "))),
                )
                .child(tip(
                    tab("code-finish", "add as it is", false),
                    "what you were writing there becomes a comment; it also opens again when you go back",
                    cx.listener(|p, _, _, cx| p.finish_kept(cx)),
                ));
        }
        if !all.is_empty() {
            row = row
                .child(div().flex_1().min_w_0().truncate().child(summary(&all)))
                .child(tip(
                    button_dark("code-to-chat", "put in the message").h(px(BUTTON)),
                    "all of them as one message in the chat's box; nothing is sent yet",
                    cx.listener(|p, _, _, cx| p.hand_over(cx)),
                ));
        }
        Some(row)
    }

    /// Why the lines on show may not be the newest.
    fn trouble(&self) -> Option<Div> {
        let why = self.error.as_ref().filter(|_| self.shown.is_some())?;
        Some(
            strip().bg(paper()).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(bad())
                    .child(format!("not read again: {why}")),
            ),
        )
    }

    /// The lines, or why there are none.
    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // With lines on show they stay, and `trouble` says it above them.
        if let Some(why) = self.error.as_ref().filter(|_| self.shown.is_none()) {
            return middle(why.clone())
                .text_color(bad())
                .when(self.repo.is_none(), |d| d.child(edits(cx)))
                .into_any_element();
        }
        if self.repo.is_none() {
            let words = if self.asked {
                "no git repository here: this chat and its workers have not worked in one yet"
            } else {
                "looking for the code…"
            };
            return middle(words)
                .when(self.asked, |d| d.child(edits(cx)))
                .into_any_element();
        }
        let Some(changes) = &self.changes else {
            return middle("reading the changes…").into_any_element();
        };
        if self.path.is_none() {
            let words = match self.range {
                Range::Uncommitted => "nothing is changed that is not committed",
                Range::Branch => "the branch has nothing that main does not have",
                _ if changes.commit.is_some() => "this commit changes no file",
                _ => "nothing here",
            };
            return middle(words)
                .when(self.range == Range::Uncommitted, |d| {
                    d.child(
                        tab("code-show-last", "show the last commit", false)
                            .on_click(cx.listener(|p, _, _, cx| p.set_range(Range::Last, cx))),
                    )
                })
                .into_any_element();
        }
        let Some(shown) = &self.shown else {
            return middle("reading the file…").into_any_element();
        };
        if let Some(why) = &shown.why {
            return middle(why.clone()).into_any_element();
        }
        if self.rows.is_empty() {
            let words = match (&shown.old, &shown.new) {
                (None, None) => "there is no such file in this version",
                _ => "an empty file",
            };
            return middle(words).into_any_element();
        }
        div()
            .size_full()
            .relative()
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|p, ix, window, cx| p.row(ix, window, cx)),
                )
                .size_full()
                .pb(px(12.)),
            )
            .child(Scrollbar::vertical(&self.list))
            // The pointer of a drag is followed wherever it goes, over the edge of the list too.
            .child(
                canvas(|_, _, _| (), {
                    let panel = cx.entity();
                    move |_, _, window, _| {
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                            if phase.bubble() && ev.pressed_button == Some(MouseButton::Left) {
                                panel.update(cx, |p, cx| p.drag_text(ev.position, cx));
                            }
                        });
                    }
                })
                .absolute()
                .size_0(),
            )
            .into_any_element()
    }

    fn let_go(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_text();
        self.drop_line(window, cx);
    }

    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        let writing = self.draft.as_ref().is_some_and(|d| {
            gpui::Focusable::focus_handle(d.editor.read(cx), cx).contains_focused(window, cx)
        });
        match ev.keystroke.key.as_str() {
            // One thing at a time: the menu, the question, selected text, the comment box, the panel.
            "escape" => {
                if self.menu.take().is_some() || std::mem::take(&mut self.confirm) {
                    cx.notify();
                } else if self.unmark(cx) {
                    cx.stop_propagation();
                } else if self.pick.is_some() {
                    self.cancel(window, cx);
                } else {
                    cx.emit(ToApp::Close);
                }
            }
            _ if writing || m.control || m.alt || m.platform => return,
            "[" => self.set_version(self.at + 1, cx),
            "]" => {
                if let Some(to) = self.at.checked_sub(1) {
                    self.set_version(to, cx);
                }
            }
            "j" => self.step_file(1, cx),
            "k" => self.step_file(-1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.wake(window, cx);
        self.begin_frame();
        let files = self.files(cx);
        let (beside, above) = if self.wide {
            (files, None)
        } else {
            (None, files)
        };
        let note = self.note.clone().map(|note| {
            strip()
                .flex_nowrap()
                .bg(paper())
                .child(div().flex_1().min_w_0().child(note))
                .child(
                    small("code-note", "ok").on_click(cx.listener(|p, _, _, cx| {
                        p.note = None;
                        cx.notify();
                    })),
                )
        });
        let has_repo = self.repo.is_some();
        let code = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .children(self.file_head(cx))
            .children(self.version_line(cx))
            .children(self.trouble())
            .child(div().flex_1().min_h_0().child(self.body(cx)));
        win()
            .size_full()
            .overflow_hidden()
            .id("code-panel")
            .track_focus(&self.focus)
            .font_family(FONT_UI)
            .text_size(BODY_SIZE)
            .line_height(relative(1.3))
            .text_color(ink())
            .on_key_down(cx.listener(Self::key))
            // As over a transcript: ctrl-c copies what is selected.
            .capture_action(cx.listener(|p, _: &CopyAction, window, cx| {
                if !input_has_selection(window, cx) && p.copy_marked(cx) {
                    cx.stop_propagation();
                }
            }))
            // A press elsewhere in the window selects there.
            .on_mouse_down_out(cx.listener(|p, _, _, cx| {
                p.unmark(cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::let_go))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::let_go))
            .on_mouse_move(cx.listener(|p, ev: &MouseMoveEvent, window, cx| {
                // Let go outside the window: no release came.
                if ev.pressed_button.is_none() {
                    p.drop_text();
                    if p.dragging {
                        p.drop_line(window, cx);
                    }
                }
            }))
            .child(self.head(cx))
            .when(has_repo, |d| d.child(self.ranges(cx)))
            .children(self.commit_line())
            .children(note)
            .children(above)
            .child(div().flex_1().min_h_0().flex().children(beside).child(code))
            .children(self.waiting(cx))
    }
}
