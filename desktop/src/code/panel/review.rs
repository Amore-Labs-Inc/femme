//! Picking lines, the box a comment is written in, and the comments that wait to go to the chat.

use super::*;

impl Panel {
    /// The comments on the file on show whose lines are of a version on show.
    pub(in crate::code) fn comments_here(&self) -> impl Iterator<Item = &Comment> {
        let (root, path) = (self.repo.as_ref().map(|r| &r.root), self.path.as_ref());
        self.pinned
            .iter()
            .filter(move |p| Some(&p.comment.root) == root && Some(&p.comment.path) == path)
            .filter(|p| {
                self.side(p.comment.which)
                    .is_some_and(|t| *t.text() == p.basis)
            })
            .map(|p| &p.comment)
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

    /// Moves the comments of the file with their lines when its text changed under them.
    pub(in crate::code) fn follow_comments(&mut self) {
        let (Some(root), Some(path)) = (
            self.repo.as_ref().map(|r| r.root.clone()),
            self.path.clone(),
        ) else {
            return;
        };
        let new = self.side(Which::New).map(|t| (t.text().clone(), t.len()));
        let Some((text, len)) = new else { return };
        // A step back or a commit is another version, not an edit of this one.
        let now = self.now_text.as_ref() == Some(&text);
        for p in &mut self.pinned {
            let c = &mut p.comment;
            if !now || c.which != Which::New || c.root != root || c.path != path || p.basis == text
            {
                continue;
            }
            let (was, is): (Vec<_>, Vec<_>) = (p.basis.lines().collect(), text.lines().collect());
            let d = Diff::of(&was, &is);
            let last = len.saturating_sub(1);
            c.from = d.carry(c.from).min(last);
            c.to = d.carry(c.to).clamp(c.from, last.max(c.from));
            // The message quotes what the lines are now, under the place they have now.
            c.quote = (c.from..=c.to)
                .filter_map(|i| is.get(i).map(|l| (*l).to_owned()))
                .collect();
            p.basis = text.clone();
        }
        // An open editor moves the same way, through the comment-to-be's own lines.
        if let Some(pick) = self.pick.filter(|p| p.which == Which::New && now) {
            if let Some((was, is)) = self.picked_in.take().map(|was| (was, text.clone())) {
                if was != is {
                    let d = Diff::of(
                        &was.lines().collect::<Vec<_>>(),
                        &is.lines().collect::<Vec<_>>(),
                    );
                    self.pick = Some(Pick {
                        which: Which::New,
                        from: d.carry(pick.from),
                        to: d.carry(pick.to),
                    });
                }
                self.picked_in = Some(is);
            }
        }
    }

    /// A press on a line: it is picked; with shift the lines from the picked one on are.
    pub(in crate::code) fn press_line(
        &mut self,
        which: Which,
        line: usize,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let writing = self.written(cx);
        match self.pick {
            // What is written stays where it is until it is added or thrown away.
            Some(pick) if shift && pick.which == which => {
                self.pick = Some(Pick { to: line, ..pick });
            }
            _ if writing => return,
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
        if let Some(pick) = self
            .pick
            .as_mut()
            .filter(|p| p.which == which && p.to != line)
        {
            pick.to = line;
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
        if self.editor.is_none() {
            self.open_editor("", window, cx);
        }
        self.lay_rows(cx);
    }

    pub(in crate::code) fn written(&self, cx: &Context<Self>) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|e| !e.read(cx).value().trim().is_empty())
    }

    /// The comment box, holding `text`, with the keyboard in it.
    pub(in crate::code) fn open_editor(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true)
                .placeholder("what should change here?")
        });
        editor.update(cx, |e, cx| {
            if !text.is_empty() {
                e.set_value(text.to_owned(), window, cx);
            }
            e.focus(window, cx);
        });
        self._editor = Some(cx.subscribe_in(&editor, window, Self::on_editor));
        self.picked_in = self
            .pick
            .and_then(|p| self.side(p.which))
            .map(|t| t.text().clone());
        self.editor = Some(editor);
    }

    /// Changes the comment `id`: its text goes back into the box.
    pub(in crate::code) fn edit_comment(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.comment(id).cloned().filter(|_| !self.written(cx)) else {
            return;
        };
        self.drop_editor();
        self.pick = Some(Pick {
            which: c.which,
            from: c.from,
            to: c.to,
        });
        self.editing = Some(id);
        self.open_editor(&c.text, window, cx);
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
        self.editor = None;
        self.editing = None;
        self.picked_in = None;
        self._editor = None;
    }

    pub(in crate::code) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_editor();
        self.lay_rows(cx);
        window.focus(&self.focus, cx);
    }

    /// Keeps what is in the box as a comment on the picked lines.
    pub(in crate::code) fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editor), Some(pick), Some(repo), Some(path)) =
            (&self.editor, self.pick, &self.repo, &self.path)
        else {
            return;
        };
        let text = editor.read(cx).value().trim().to_owned();
        let Some(side) = self.side(pick.which).filter(|_| !text.is_empty()).cloned() else {
            return;
        };
        let comment = Comment {
            id: self.editing.unwrap_or(self.next_id),
            root: repo.root.clone(),
            repo: repo.name.clone(),
            shown: self.shown_as(),
            path: path.clone(),
            which: pick.which,
            from: pick.first(),
            to: pick.last(),
            quote: (pick.first()..=pick.last())
                .map(|i| side.line(i).to_owned())
                .collect(),
            text,
            gone: false,
        };
        let pinned = Pinned {
            comment,
            basis: side.text().clone(),
        };
        match self
            .pinned
            .iter_mut()
            .find(|p| Some(p.comment.id) == self.editing)
        {
            Some(old) => *old = pinned,
            None => {
                self.next_id += 1;
                self.pinned.push(pinned);
            }
        }
        self.cancel(window, cx);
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
        let text = comments::message(&self.comments());
        self.pinned.clear();
        self.lay_rows(cx);
        cx.emit(ToApp::Message(self.sid, text));
    }
}
