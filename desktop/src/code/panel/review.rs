//! Picking lines, the box a comment is written in, and the comments that wait to go to the chat.

use super::*;

/// A comment and the text its line numbers count in.
#[derive(Clone)]
pub(super) struct Pinned {
    comment: Comment,
    /// The marks of the text its lines were last seen in.
    marks: Arc<str>,
    /// The text it was followed to, and the line there that it stands under.
    /// `None`: it comes from an earlier run and its file was not on show since.
    now: Option<Arc<str>>,
    under: usize,
}

impl Pinned {
    fn back(s: &Saved) -> Self {
        Pinned {
            comment: s.comment.clone(),
            marks: s.marks.clone(),
            now: None,
            under: s.comment.to,
        }
    }

    /// Goes with its lines to where they are in `text`. When they are gone it keeps what they were,
    /// and stands where they stood; when they come back so does it.
    fn follow(&mut self, text: &Arc<str>, marks: &Arc<str>) {
        let diff = {
            let (was, is): (Vec<_>, Vec<_>) =
                (self.marks.lines().collect(), marks.lines().collect());
            Diff::of(&was, &is)
        };
        let c = &mut self.comment;
        // Of the lines before only its own are known, and only they are asked for.
        let mut was = vec![""; self.marks.lines().count()];
        for (line, quoted) in was.iter_mut().skip(c.from).zip(&c.quote) {
            *line = quoted;
        }
        let is: Vec<_> = text.lines().collect();
        match diff.follow(&was, &is, c.from, c.to) {
            Some((from, to)) => {
                (c.from, c.to, c.gone) = (from, to, false);
                // The message quotes what the lines are now, under the place they have now.
                c.quote = is[from..=to].iter().map(|l| (*l).to_owned()).collect();
                self.marks = marks.clone();
                self.under = to;
            }
            None => {
                c.gone = true;
                self.under = diff.carry(c.to).min(is.len().saturating_sub(1));
            }
        }
        self.now = Some(text.clone());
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
                .is_some_and(|t| Some(t.text()) == p.now.as_ref())
    }

    /// The marks of `text`: those of a comment that counts in it, or new ones.
    fn marks_of(&self, text: &Arc<str>) -> Arc<str> {
        let boxes = self.draft.iter().chain(&self.kept).map(|d| &d.pinned);
        let mut all = self.pinned.iter().chain(boxes);
        let known = all.find(|p| !p.comment.gone && p.now.as_ref() == Some(text));
        known.map_or_else(|| marks(text), |p| p.marks.clone())
    }

    /// The comments of an earlier run that count in a text on show, on either side, stand in it again.
    fn recognise(&mut self) {
        let of_file = |p: &Pinned| {
            let new = p.now.is_none() && !p.comment.gone;
            new && self.is_of_file(&p.comment)
        };
        let boxes = self.draft.iter().chain(&self.kept).map(|d| &d.pinned);
        if !self.pinned.iter().chain(boxes).any(of_file) {
            return;
        }
        let texts = [Which::Old, Which::New].map(|w| {
            let text = self.side(w)?.text().clone();
            let marks = self.marks_of(&text);
            Some((w, text, marks))
        });
        let at = self.repo.as_ref().map(|r| r.root.clone());
        let at = at.zip(self.path.clone());
        let boxes = self.draft.iter_mut().chain(&mut self.kept);
        for p in (self.pinned.iter_mut()).chain(boxes.map(|d| &mut d.pinned)) {
            let c = &p.comment;
            let here = at
                .as_ref()
                .is_some_and(|(r, f)| *r == c.root && *f == c.path);
            for (w, text, marks) in texts.iter().flatten() {
                let same = || {
                    let lines = text.lines().skip(c.from);
                    *marks == p.marks && lines.take(c.quote.len()).eq(c.quote.iter())
                };
                if here && p.now.is_none() && !c.gone && *w == c.which && same() {
                    (p.now, p.marks) = (Some(text.clone()), marks.clone());
                }
            }
        }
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
        self.recognise();
        let new = self.side(Which::New).map(|t| t.text().clone());
        // A step back or a commit is another version, not an edit of this one.
        if let Some(text) = new.filter(|t| self.now_text.as_ref() == Some(t)) {
            let mut marked = None;
            let mut pinned = std::mem::take(&mut self.pinned);
            let mut kept = std::mem::take(&mut self.kept);
            let all = pinned.iter_mut();
            let all = all.chain(kept.iter_mut().map(|d| &mut d.pinned));
            for p in all.chain(self.draft.iter_mut().map(|d| &mut d.pinned)) {
                let c = &p.comment;
                let of_file = self.repo.as_ref().is_some_and(|r| r.root == c.root)
                    && self.path.as_ref() == Some(&c.path);
                if of_file && c.which == Which::New && p.now.as_ref() != Some(&text) {
                    p.follow(&text, marked.get_or_insert_with(|| marks(&text)));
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
            marks: self.marks_of(side.text()),
            now: Some(side.text().clone()),
            under: to,
        })
    }

    /// Picks `pick`; a box that is open is about those lines now.
    fn aim(&mut self, pick: Pick) {
        self.pick = Some(pick);
        if self.draft.is_none() {
            return;
        }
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
        let draft = Self::write(pinned, editing, window, cx);
        draft.editor.update(cx, |e, cx| e.focus(window, cx));
        self.draft = Some(draft);
    }

    /// A box with the words of `pinned` in it. The keyboard stays where it is.
    fn write(
        pinned: Pinned,
        editing: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Draft {
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true)
                .placeholder("what should change here?")
        });
        let text = pinned.comment.text.clone();
        if !text.is_empty() {
            editor.update(cx, |e, cx| e.set_value(text, window, cx));
        }
        Draft {
            pinned,
            _sub: cx.subscribe_in(&editor, window, Self::on_editor),
            editor,
            editing,
        }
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
        let (changed, new): (Vec<Draft>, _) = std::mem::take(&mut self.kept)
            .into_iter()
            .partition(|d| d.editing.is_some());
        self.kept = new;
        for d in changed {
            let text = d.text(cx);
            self.keep(d, text);
        }
        let text = comments::message(&self.comments());
        self.pinned.clear();
        self.handed = true;
        self.lay_rows(cx);
        cx.emit(ToApp::Message(self.sid, text));
    }

    /// The comments an earlier run left, for a panel that is made.
    pub(super) fn bring_back(&mut self) {
        let all = self.store.as_ref().map_or(&[][..], Store::all);
        self.next_id = all.iter().map(|s| s.comment.id + 1).max().unwrap_or(0);
        let (begun, done): (Vec<&Saved>, _) = all.iter().partition(|s| s.unfinished);
        self.pinned = done.into_iter().map(Pinned::back).collect();
        let begun = begun.into_iter().map(|s| (Pinned::back(s), s.editing));
        self.asleep = begun.collect();
    }

    /// Gives the half-written ones of an earlier run their boxes, which only a window can.
    pub(in crate::code) fn wake(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asleep.is_empty() {
            return;
        }
        for (pinned, editing) in std::mem::take(&mut self.asleep) {
            let draft = Self::write(pinned, editing, window, cx);
            self.kept.push(draft);
        }
        self.follow_comments(cx);
        self.lay_rows(cx);
    }

    /// Something of the panel changed: the comments that are not sent are on the disk as they are now.
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        if self.store.is_none() {
            return;
        }
        // The message box has them on the disk only after this: until then they stay here.
        if std::mem::take(&mut self.handed) {
            cx.spawn(async move |this, cx| this.update(cx, |p, cx| p.save(cx)).ok())
                .detach();
            return;
        }
        let now = self.unsent(cx);
        let kept = self.store.as_mut().map(|s| s.keep(now));
        // As with a message's draft: lost only when the app ends, and not worth a notice.
        if let Some(Err(e)) = kept {
            eprintln!(
                "femme-desktop: code comments of {} not saved: {e}",
                self.sid
            );
        }
    }

    fn unsent(&self, cx: &App) -> Vec<Saved> {
        let saved = |p: &Pinned, unfinished, editing| Saved {
            comment: p.comment.clone(),
            marks: p.marks.clone(),
            unfinished,
            editing,
        };
        let done = self.pinned.iter().map(|p| saved(p, false, None));
        let asleep = self.asleep.iter().map(|(p, e)| saved(p, true, *e));
        let boxes = self.draft.iter().chain(&self.kept);
        let begun = boxes.filter_map(|d| {
            let text = d.editor.read(cx).value().to_string();
            // opened for a change and nothing changed yet
            let of = d.editing.and_then(|id| self.comment(id));
            let same = of.is_some_and(|c| c.text == text);
            let mut s = saved(&d.pinned, true, d.editing);
            s.comment.text = text;
            (!same && !s.comment.text.trim().is_empty()).then_some(s)
        });
        done.chain(asleep).chain(begun).collect()
    }
}
