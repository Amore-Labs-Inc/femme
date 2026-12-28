//! Picking lines, the box a comment is written in, and the comments that wait to go to the chat.

use super::*;

/// A comment and the text its line numbers count in.
#[derive(Clone)]
pub(super) struct Pinned {
    comment: Comment,
    /// The text its lines were last seen in.
    basis: Arc<str>,
    /// The text it was followed to, and the line there that it stands under.
    now: Arc<str>,
    under: usize,
}

impl Pinned {
    /// Goes with its lines to where they are in `text`. When they are gone it keeps what they were,
    /// and stands where they stood; when they come back so does it.
    fn follow(&mut self, text: &Arc<str>) {
        if self.now == *text {
            return;
        }
        let (was, is): (Vec<_>, Vec<_>) = (self.basis.lines().collect(), text.lines().collect());
        let diff = Diff::of(&was, &is);
        let c = &mut self.comment;
        match diff.follow(&was, &is, c.from, c.to) {
            Some((from, to)) => {
                (c.from, c.to, c.gone) = (from, to, false);
                // The message quotes what the lines are now, under the place they have now.
                c.quote = is[from..=to].iter().map(|l| (*l).to_owned()).collect();
                self.basis = text.clone();
                self.under = to;
            }
            None => {
                c.gone = true;
                self.under = diff.carry(c.to).min(is.len().saturating_sub(1));
            }
        }
        self.now = text.clone();
    }
}

/// A comment that is being written: the box and the lines it is about. It stays with its file when
/// the user goes elsewhere before it is done.
pub(in crate::code) struct Draft {
    pinned: Pinned,
    pub(in crate::code) editor: Entity<TextareaState>,
    /// The comment being changed; `None` for a new one.
    pub(in crate::code) editing: Option<u64>,
    _sub: Subscription,
}

impl Draft {
    pub(in crate::code) fn about(&self) -> &Comment {
        &self.pinned.comment
    }

    pub(in crate::code) fn text(&self, cx: &App) -> String {
        self.editor.read(cx).value().trim().to_owned()
    }
}

impl Panel {
    /// The comments on the file on show whose lines are of a version on show, each with the line it
    /// stands under.
    pub(in crate::code) fn comments_here(&self) -> impl Iterator<Item = (&Comment, usize)> {
        self.pinned
            .iter()
            .filter(|p| self.is_here(p))
            .map(|p| (&p.comment, p.under))
    }

    fn is_here(&self, p: &Pinned) -> bool {
        self.is_of_file(&p.comment)
            && self
                .side(p.comment.which)
                .is_some_and(|t| *t.text() == p.now)
    }

    fn is_of_file(&self, c: &Comment) -> bool {
        self.repo.as_ref().is_some_and(|r| r.root == c.root) && self.path.as_ref() == Some(&c.path)
    }

    pub(in crate::code) fn comment(&self, id: u64) -> Option<&Comment> {
        self.pinned.iter().map(|p| &p.comment).find(|c| c.id == id)
    }

    pub(in crate::code) fn comments(&self) -> Vec<Comment> {
        self.pinned.iter().map(|p| p.comment.clone()).collect()
    }

    pub(in crate::code) fn side(&self, which: Which) -> Option<&Arc<Text>> {
        let shown = self.shown.as_ref()?;
        match which {
            Which::Old => shown.old.as_ref(),
            Which::New => shown.new.as_ref(),
        }
    }

    /// Moves the comments of the file with their lines when its text changed under them, the
    /// unfinished ones too, and opens the box again of one that was left on what is on show now.
    pub(in crate::code) fn follow_comments(&mut self, cx: &App) {
        let new = self.side(Which::New).map(|t| t.text().clone());
        // A step back or a commit is another version, not an edit of this one.
        if let Some(text) = new.filter(|t| self.now_text.as_ref() == Some(t)) {
            let mut pinned = std::mem::take(&mut self.pinned);
            let mut kept = std::mem::take(&mut self.kept);
            let all = pinned.iter_mut();
            let all = all.chain(kept.iter_mut().map(|d| &mut d.pinned));
            for p in all.chain(self.draft.iter_mut().map(|d| &mut d.pinned)) {
                let c = &p.comment;
                let of_file = self.repo.as_ref().is_some_and(|r| r.root == c.root)
                    && self.path.as_ref() == Some(&c.path);
                if of_file && c.which == Which::New {
                    p.follow(&text);
                }
            }
            (self.pinned, self.kept) = (pinned, kept);
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|d| !self.is_here(&d.pinned))
        {
            self.put_away(cx);
        }
        if self.draft.is_none() {
            let here = self.kept.iter().position(|d| self.is_here(&d.pinned));
            self.draft = here.map(|i| self.kept.remove(i));
        }
        if let Some(d) = &self.draft {
            let (c, under) = (&d.pinned.comment, d.pinned.under);
            let (from, to) = if c.gone {
                (under, under)
            } else {
                (c.from, c.to)
            };
            self.pick = Some(Pick {
                which: c.which,
                from,
                to,
            });
        }
    }

    /// The box closes because the user goes elsewhere. What is written in it is kept for when its
    /// lines are on show again.
    pub(in crate::code) fn put_away(&mut self, cx: &App) {
        if let Some(d) = self.draft.take().filter(|d| !d.text(cx).is_empty()) {
            self.kept.push(d);
        }
        self.drop_editor();
    }

    /// The comments that were begun and are not finished, but for the one that is open.
    pub(in crate::code) fn unfinished(&self) -> impl Iterator<Item = &Comment> {
        self.kept.iter().map(Draft::about)
    }

    /// Takes the unfinished comments as they are.
    pub(in crate::code) fn finish_kept(&mut self, cx: &mut Context<Self>) {
        for d in std::mem::take(&mut self.kept) {
            let text = d.text(cx);
            self.keep(d, text);
        }
        self.lay_rows(cx);
    }

    /// The picked lines, as a comment without its words.
    fn aimed(&self) -> Option<Pinned> {
        let (pick, repo) = (self.pick?, self.repo.as_ref()?);
        let side = self.side(pick.which)?;
        let (from, to) = (pick.first(), pick.last());
        Some(Pinned {
            comment: Comment {
                id: 0,
                root: repo.root.clone(),
                repo: repo.name.clone(),
                shown: self.shown_as(),
                path: self.path.clone()?,
                which: pick.which,
                from,
                to,
                quote: (from..=to).map(|i| side.line(i).to_owned()).collect(),
                text: String::new(),
                gone: false,
            },
            basis: side.text().clone(),
            now: side.text().clone(),
            under: to,
        })
    }

    /// Picks `pick`; a box that is open is about those lines now.
    fn aim(&mut self, pick: Pick) {
        self.pick = Some(pick);
        if let (Some(pinned), Some(d)) = (self.aimed(), &mut self.draft) {
            d.pinned = pinned;
        }
    }

    /// A press on a line's number: it is picked; with shift the lines from the picked one on are.
    pub(in crate::code) fn press_line(
        &mut self,
        which: Which,
        line: usize,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        match self.pick {
            // What is written stays where it is until it is added or thrown away.
            Some(pick) if shift && pick.which == which => self.aim(Pick { to: line, ..pick }),
            _ if self.written(cx) => return,
            _ => {
                self.drop_editor();
                self.pick = Some(Pick {
                    which,
                    from: line,
                    to: line,
                });
            }
        }
        self.dragging = true;
        cx.notify();
    }

    /// The pointer went over a line while the button was held.
    pub(in crate::code) fn drag_line(&mut self, which: Which, line: usize, cx: &mut Context<Self>) {
        if let Some(pick) = self.pick.filter(|p| p.which == which && p.to != line) {
            self.aim(Pick { to: line, ..pick });
            cx.notify();
        }
    }

    pub(in crate::code) fn on_editor(
        &mut self,
        _: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // Shift-Enter has inserted its newline already.
            InputEvent::PressEnter { shift: false, .. } => self.add_comment(window, cx),
            // The box grows with its text.
            InputEvent::Change => {
                self.list.remeasure();
                cx.notify();
            }
            _ => {}
        }
    }

    /// The button was let go: the comment box opens under the picked lines.
    pub(in crate::code) fn drop_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.dragging) || self.pick.is_none() {
            return;
        }
        if self.draft.is_none() {
            if let Some(pinned) = self.aimed() {
                self.open_editor(pinned, None, window, cx);
            }
        }
        self.lay_rows(cx);
    }

    pub(in crate::code) fn written(&self, cx: &App) -> bool {
        self.draft.as_ref().is_some_and(|d| !d.text(cx).is_empty())
    }

    /// The comment box for `pinned`, holding its words, with the keyboard in it.
    fn open_editor(
        &mut self,
        pinned: Pinned,
        editing: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true)
                .placeholder("what should change here?")
        });
        let text = pinned.comment.text.clone();
        editor.update(cx, |e, cx| {
            if !text.is_empty() {
                e.set_value(text, window, cx);
            }
            e.focus(window, cx);
        });
        self.draft = Some(Draft {
            pinned,
            _sub: cx.subscribe_in(&editor, window, Self::on_editor),
            editor,
            editing,
        });
    }

    /// Changes the comment `id`: its text goes back into the box.
    pub(in crate::code) fn edit_comment(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.pinned.iter().find(|p| p.comment.id == id).cloned();
        let Some(pinned) = found.filter(|_| !self.written(cx)) else {
            return;
        };
        self.drop_editor();
        let (c, under) = (&pinned.comment, pinned.under);
        let (from, to) = if c.gone {
            (under, under)
        } else {
            (c.from, c.to)
        };
        self.pick = Some(Pick {
            which: c.which,
            from,
            to,
        });
        self.open_editor(pinned, Some(id), window, cx);
        self.lay_rows(cx);
    }

    pub(in crate::code) fn remove_comment(&mut self, id: u64, cx: &mut Context<Self>) {
        self.pinned.retain(|p| p.comment.id != id);
        self.lay_rows(cx);
    }

    /// Closes the comment box and lets the picked lines go. What was written is gone.
    pub(in crate::code) fn drop_editor(&mut self) {
        self.pick = None;
        self.dragging = false;
        self.draft = None;
    }

    pub(in crate::code) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_editor();
        self.lay_rows(cx);
        window.focus(&self.focus, cx);
    }

    /// Keeps what is in the box as a comment on the picked lines.
    pub(in crate::code) fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.written(cx) {
            return;
        }
        if let Some(d) = self.draft.take() {
            let text = d.text(cx);
            self.keep(d, text);
        }
        self.cancel(window, cx);
    }

    fn keep(&mut self, draft: Draft, text: String) {
        let mut pinned = draft.pinned;
        pinned.comment.text = text;
        let old = self.pinned.iter_mut();
        let old = old
            .filter(|p| Some(p.comment.id) == draft.editing)
            .find(|p| p.comment.root == pinned.comment.root);
        match old {
            Some(old) => {
                pinned.comment.id = old.comment.id;
                *old = pinned;
            }
            None => {
                pinned.comment.id = self.next_id;
                self.next_id += 1;
                self.pinned.push(pinned);
            }
        }
    }

    /// What of the repository is on show, in a few words for the message.
    pub(in crate::code) fn shown_as(&self) -> String {
        let branch = self.repo.as_ref().and_then(|r| r.branch.clone());
        let branch = branch.unwrap_or_else(|| "no branch".to_owned());
        if let Some(v) = self.versions.get(self.at).filter(|_| self.at > 0) {
            return format!("{branch}, {}", version_name(v));
        }
        let commit = self.changes.as_ref().and_then(|c| c.commit.as_ref());
        match (&self.range, commit) {
            (Range::Uncommitted, _) => format!("{branch}, not committed"),
            (Range::Branch, _) => format!("the whole of {branch}"),
            (Range::Last, Some(c)) => format!("{branch}, commit {}", c.short()),
            (Range::Last, None) => format!("{branch}, last commit"),
            (Range::Commit(hash), _) => format!("commit {}", short(hash)),
        }
    }

    /// All comments as one message into the chat's message box; they leave the panel.
    pub(in crate::code) fn hand_over(&mut self, cx: &mut Context<Self>) {
        if self.pinned.is_empty() {
            return;
        }
        // One that is open for a change goes as it reads in the box now.
        if self.draft.as_ref().is_some_and(|d| d.editing.is_some()) {
            self.put_away(cx);
        }
        let (changed, new) = std::mem::take(&mut self.kept)
            .into_iter()
            .partition(|d| d.editing.is_some());
        self.kept = new;
        for d in Vec::<Draft>::from(changed) {
            let text = d.text(cx);
            self.keep(d, text);
        }
        let text = comments::message(&self.comments());
        self.pinned.clear();
        self.lay_rows(cx);
        cx.emit(ToApp::Message(self.sid, text));
    }
}
