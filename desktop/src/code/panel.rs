//! The code panel's state: which repository, range and file, the file's two versions, the user's
//! comments and the versions to step back to. While it is on screen one call waits at the daemon for
//! the repository to change; off screen nothing runs.

mod marking;
mod review;
mod stepping;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use femme_proto::Sid;
use gpui::{
    px, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, ListAlignment,
    ListOffset, ListState, SharedString, Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, TextareaState};
use sha2::{Digest as _, Sha256};

use super::comments::{self, Comment};
use super::diff::{Diff, Layout, RowKind, Which};
use super::model::{
    self, answer, short, Changes, Found, Log, Range, Repo, Repos, Sides, Watched, TOO_OLD,
};
use super::saved::{marks, Saved, Store};
use super::text::Text;
use super::versions::{Seen, Version};
use super::wire::Wire;
use crate::google::when;
use marking::{Drawn, Marking};
use review::{Draft, Pinned};

/// How long the panel waits before it asks again after the box did not answer, and the longest that
/// gets when it goes on not answering.
const AGAIN: Duration = Duration::from_secs(5);
const AGAIN_MAX: Duration = Duration::from_secs(60);
/// The commits of a file the version line goes back to.
const COMMITS: &str = "60";
/// Edits that follow each other this closely are one: an agent writes a file in several.
const TOGETHER: Duration = Duration::from_secs(15);

/// What the panel asks of the app.
pub(crate) enum ToApp {
    /// Put this text into the chat's message box.
    Message(Sid, String),
    /// The user closed it.
    Close,
    /// The user pressed the wide switch.
    Wide,
    /// There is no repository: the chat's own edits are asked for.
    Edits,
}

/// The file on show: its two versions and what is between them.
pub(super) struct Shown {
    pub old: Option<Arc<Text>>,
    pub new: Option<Arc<Text>>,
    pub diff: Diff,
    /// Why there are no lines: a picture, a file that is too large.
    pub why: Option<String>,
}

/// An edit that landed while the file was on show.
pub(super) struct Landed {
    /// The new version's lines it put in; an empty stretch where it only took lines out.
    pub lines: Vec<std::ops::Range<usize>>,
    /// Where the lines of the edits just before it are now: marked, and still.
    pub before: Vec<std::ops::Range<usize>>,
    pub add: usize,
    pub del: usize,
    pub at: Instant,
    /// The lines are on show. Otherwise the edit is on the disk and the user looks at a commit.
    pub here: bool,
}

/// A row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Code(RowKind),
    /// A comment, by its id, under its last line.
    Comment(u64),
    /// The box a comment is written in.
    Editor,
}

/// Lines the user picked to comment on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pick {
    pub which: Which,
    /// Where the press was, and where the pointer went.
    pub from: usize,
    pub to: usize,
}

impl Pick {
    pub(super) fn first(self) -> usize {
        self.from.min(self.to)
    }

    pub(super) fn last(self) -> usize {
        self.from.max(self.to)
    }
}

/// What opened below a button of the head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Menu {
    Repos,
    Versions,
}

/// Which file the panel is to show once its changes are there.
#[derive(Clone, Debug, Default)]
struct Wish {
    path: Option<String>,
    line: Option<usize>,
}

pub(crate) struct Panel {
    wire: Wire,
    /// The chat it is beside.
    pub(super) sid: Sid,
    /// On screen: only then the box is watched.
    on: bool,
    /// The app gave it the wide layout.
    pub(super) wide: bool,

    pub(super) repos: Vec<Repo>,
    /// The repositories were asked for once: an empty list then means there are none.
    pub(super) asked: bool,
    /// They were read since the panel came on the screen.
    listed: bool,
    pub(super) repo: Option<Repo>,
    pub(super) range: Range,
    /// The user chose the range, so it is not changed for them.
    chosen: bool,
    /// A link of a message chose what is on show since the repositories were asked for.
    led: bool,
    pub(super) changes: Option<Changes>,
    pub(super) path: Option<String>,
    pub(super) shown: Option<Shown>,
    /// Line of the file a link asked for, until it is on screen.
    goto: Option<usize>,
    pub(super) error: Option<SharedString>,
    /// Something to say for a while: a word that was not found, a version put back.
    pub(super) note: Option<SharedString>,

    /// Whole file instead of the diff; side by side instead of one under the other.
    pub(super) whole: bool,
    pub(super) split: bool,
    /// The list of changed files is folded.
    pub(super) folded: bool,
    open: HashSet<usize>,
    pub(super) rows: Vec<Row>,
    pub(super) list: ListState,
    pub(super) landed: Option<Landed>,
    pub(super) menu: Option<Menu>,

    seen: Seen,
    pub(super) versions: Vec<Version>,
    /// Which of `versions` is on show; 0 is now.
    pub(super) at: usize,
    commits: Vec<model::Commit>,
    /// The text of the version stepped back to, and of the file as it is now.
    version_text: Option<Arc<str>>,
    pub(super) now_text: Option<Arc<str>>,
    /// "Restore this version" was pressed and waits for the yes.
    pub(super) confirm: bool,
    pub(super) restoring: Option<Task<()>>,

    /// Text selected with the mouse, what of the last frame that needs, and what scrolls the list on
    /// while the pointer is held over its edge.
    marking: Option<Marking>,
    drawn: Drawn,
    pushing: Option<Task<()>>,

    pinned: Vec<Pinned>,
    next_id: u64,
    pub(super) pick: Option<Pick>,
    pub(super) dragging: bool,
    /// The comment being written, under the picked lines.
    pub(super) draft: Option<Draft>,
    /// Those the user left unfinished, on this file or another.
    kept: Vec<Draft>,
    /// Those an earlier run left, until there is a window to give them a box.
    asleep: Vec<(Pinned, Option<u64>)>,
    /// Where the comments that are not sent are kept between runs.
    store: Option<Store>,
    /// They were just given to the message box.
    handed: bool,
    _saves: Subscription,

    pub(super) focus: FocusHandle,
    listing: Option<Task<()>>,
    asking: Option<Task<()>>,
    reading: Option<Task<()>>,
    log: Option<Task<()>>,
    finding: Option<Task<()>>,
    watching: Option<Task<()>>,
    /// What waits to ask again after a call that failed, how long the next one waits, and what the
    /// failed one was to show.
    again: Option<Task<()>>,
    pause: Duration,
    unmet: Option<(Wish, bool)>,
    /// The version that was on show before the one being read.
    stepped_from: Option<Version>,
}

impl EventEmitter<ToApp> for Panel {}

/// What came of reading a file, made off the window's thread.
struct Read {
    shown: Shown,
    /// The file on the disk now, when it was read.
    now: Option<Arc<str>>,
    /// There is no such file on the disk.
    gone: bool,
    /// What changed on the disk since it was last read, against the text on show.
    since: Option<Diff>,
}

impl Panel {
    /// `drafts`: the folder of the chats' drafts, where comments that are not sent outlive the panel.
    pub(crate) fn new(wire: Wire, sid: Sid, drafts: Option<&Path>, cx: &mut Context<Self>) -> Self {
        let mut panel = Panel {
            wire,
            sid,
            on: false,
            wide: false,
            repos: Vec::new(),
            asked: false,
            listed: false,
            repo: None,
            range: Range::default(),
            chosen: false,
            led: false,
            changes: None,
            path: None,
            shown: None,
            goto: None,
            error: None,
            note: None,
            whole: false,
            split: false,
            folded: false,
            open: HashSet::new(),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            landed: None,
            menu: None,
            seen: Seen::default(),
            versions: vec![Version::Now],
            at: 0,
            commits: Vec::new(),
            version_text: None,
            now_text: None,
            confirm: false,
            restoring: None,
            marking: None,
            drawn: Drawn::default(),
            pushing: None,
            pinned: Vec::new(),
            next_id: 0,
            pick: None,
            dragging: false,
            draft: None,
            kept: Vec::new(),
            asleep: Vec::new(),
            store: drafts.map(|dir| Store::open(dir, sid)),
            handed: false,
            _saves: cx.observe_self(Self::save),
            focus: cx.focus_handle(),
            listing: None,
            asking: None,
            reading: None,
            log: None,
            finding: None,
            watching: None,
            again: None,
            pause: AGAIN,
            unmet: None,
            stepped_from: None,
        };
        panel.bring_back();
        panel
    }

    /// It came on the screen or left it. On the screen it reads again and watches; off it nothing runs.
    pub(crate) fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.on == on {
            return;
        }
        self.on = on;
        if on {
            self.read_repos(cx);
        } else {
            self.listing = None;
            self.asking = None;
            self.reading = None;
            self.log = None;
            self.watching = None;
            self.again = None;
            self.pause = AGAIN;
            self.menu = None;
        }
        cx.notify();
    }

    pub(crate) fn is_wide(&self) -> bool {
        self.wide
    }

    pub(crate) fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub(crate) fn take_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub(crate) fn set_wide(&mut self, wide: bool, cx: &mut Context<Self>) {
        if self.wide != wide {
            self.wide = wide;
            // Room for two columns: that is what the wide layout is for.
            if wide {
                self.split = true;
                self.lay_rows(cx);
            }
            cx.notify();
        }
    }

    /// Runs `call` and hands its answer over. The task is the caller's to keep.
    fn ask<T: serde::de::DeserializeOwned + 'static>(
        &self,
        call: String,
        then: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let said = self.wire.get(self.sid, call, cx);
        cx.spawn(async move |this, cx| {
            let said = answer::<T>(said.await);
            this.update(cx, |p, cx| {
                then(p, said, cx);
                cx.notify();
            })
            .ok();
        })
    }

    /// Says that a call failed, and asks again by itself: each time later than the last. What is on
    /// show stays, and so does what the user writes.
    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        let hopeless = why == TOO_OLD;
        self.error = Some(why.into());
        if !self.on || hopeless || self.again.is_some() {
            return;
        }
        let pause = self.pause;
        self.pause = (pause * 2).min(AGAIN_MAX);
        self.again = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            this.update(cx, |p, cx| {
                p.again = None;
                if p.listed {
                    p.changed(cx);
                } else {
                    p.read_repos(cx);
                }
            })
            .ok();
        }));
    }

    /// The box answered.
    fn well(&mut self) {
        self.error = None;
        self.again = None;
        self.pause = AGAIN;
    }

    // -----------------------------------------------------------------------------------------
    // Repository, range, file

    /// Reads which repositories the chat and its workers are in, then the changes of the one on show.
    fn read_repos(&mut self, cx: &mut Context<Self>) {
        let call = model::path("repos", &[("sid", &self.sid.to_string())]);
        self.led = false;
        self.listed = false;
        self.listing = Some(self.ask::<Repos>(
            call,
            |p, said, cx| {
                p.asked = true;
                match said {
                    Ok(said) => p.repos = said.repos,
                    Err(why) => return p.fail(why, cx),
                }
                p.well();
                p.listed = true;
                // The one on show stays, also when the list does not have it (a link named it):
                // another one's file by the same name would pass for it.
                let kept = p.repo.as_ref();
                let same = p
                    .repos
                    .iter()
                    .find(|r| kept.is_some_and(|k| k.root == r.root));
                p.repo = same.or(kept).or(p.repos.first()).cloned();
                // A link opened something meanwhile: that is what the user wants to see.
                if p.led {
                    return;
                }
                // Back on the screen: the file on show stays, even one a link opened.
                p.read_changes(Wish::default(), p.path.is_some(), cx);
                p.watch(cx);
            },
            cx,
        ));
    }

    /// Shows the repository at `root`, which may be one the list does not have (a link named it).
    pub(super) fn set_repo(&mut self, root: &str, cx: &mut Context<Self>) {
        if self.repo.as_ref().is_some_and(|r| r.root == root) {
            return;
        }
        self.leave_file(cx);
        let known = self.repos.iter().find(|r| r.root == root).cloned();
        self.repo = Some(known.unwrap_or_else(|| Repo {
            root: root.to_owned(),
            name: root.rsplit('/').next().unwrap_or(root).to_owned(),
            ..Repo::default()
        }));
        self.range = Range::default();
        self.chosen = false;
        self.changes = None;
        self.path = None;
        self.read_changes(Wish::default(), false, cx);
        self.watch(cx);
    }

    pub(super) fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.chosen = true;
        if self.range == range {
            return;
        }
        self.leave_file(cx);
        self.range = range;
        self.read_changes(Wish::default(), false, cx);
        cx.notify();
    }

    /// Reads the changes of the range, then the file: the wished one, else the one on show, else the
    /// first. `keep`: the one on show stays also when it is not among the changes (any more).
    fn read_changes(&mut self, wish: Wish, keep: bool, cx: &mut Context<Self>) {
        let Some(repo) = &self.repo else { return };
        let call = model::path(
            "changes",
            &[("root", &repo.root), ("range", self.range.query())],
        );
        self.asking = Some(self.ask::<Changes>(
            call,
            move |p, said, cx| {
                let changes = match said {
                    Ok(changes) => changes,
                    Err(why) => {
                        if p.shown.is_none() {
                            p.changes = None;
                        }
                        p.unmet = Some((wish, keep));
                        return p.fail(why, cx);
                    }
                };
                p.well();
                // Nothing is uncommitted when it is first looked at: the newest commit is what the
                // user came for.
                if changes.files.is_empty()
                    && !p.chosen
                    && wish.path.is_none()
                    && p.path.is_none()
                    && p.range == Range::Uncommitted
                {
                    p.range = Range::Last;
                    p.chosen = true;
                    return p.read_changes(wish, keep, cx);
                }
                let has = |path: &str| changes.files.iter().any(|f| f.path == path);
                let path = match (&wish.path, &p.path) {
                    (Some(path), _) => Some(path.clone()),
                    // An edit that was committed leaves the list; the file stays on show.
                    (None, Some(path)) if keep || has(path) => Some(path.clone()),
                    _ => changes.files.first().map(|f| f.path.clone()),
                };
                p.changes = Some(changes);
                if p.path != path {
                    p.leave_file(cx);
                }
                p.path = path;
                if wish.line.is_some() {
                    p.goto = wish.line;
                }
                p.read_file(cx);
                p.read_log(cx);
            },
            cx,
        ));
    }

    /// Shows the changed file `path`.
    pub(super) fn set_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.path.as_deref() == Some(path) {
            return;
        }
        self.leave_file(cx);
        self.path = Some(path.to_owned());
        self.read_file(cx);
        self.read_log(cx);
        cx.notify();
    }

    /// The file `by` places after the one on show in the list of changes.
    pub(super) fn step_file(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(changes) = &self.changes else { return };
        let at = changes
            .files
            .iter()
            .position(|f| Some(&f.path) == self.path.as_ref());
        let next = match at {
            Some(at) => at.checked_add_signed(by),
            None => Some(0),
        };
        if let Some(path) = next
            .and_then(|n| changes.files.get(n))
            .map(|f| f.path.clone())
        {
            self.set_path(&path, cx);
        }
    }

    /// Forgets the file on show, not the comments on it, nor one that is not finished.
    fn leave_file(&mut self, cx: &App) {
        self.put_away(cx);
        self.unmet = None;
        self.stepped_from = None;
        self.marking = None;
        self.pushing = None;
        self.shown = None;
        self.rows.clear();
        self.list.reset(0);
        self.open.clear();
        self.landed = None;
        self.at = 0;
        self.versions = vec![Version::Now];
        self.commits.clear();
        self.version_text = None;
        self.now_text = None;
        self.confirm = false;
        self.goto = None;
    }

    /// The file's whole path, which its snapshots are kept under.
    fn whole_path(&self) -> Option<String> {
        Some(format!(
            "{}/{}",
            self.repo.as_ref()?.root,
            self.path.as_ref()?
        ))
    }

    /// Reads the file on show again: the two sides of the range, or the version stepped back to
    /// against the file as it is now.
    fn read_file(&mut self, cx: &mut Context<Self>) {
        let (Some(repo), Some(path), Some(changes)) = (&self.repo, &self.path, &self.changes)
        else {
            return;
        };
        let change = changes.files.iter().find(|f| f.path == *path);
        let version = self.versions.get(self.at).cloned().unwrap_or(Version::Now);
        // Both sides of the range, or of the step back; `none` where the text is here already.
        let (from, to, old_name) = match &version {
            Version::Now => (
                changes.from.clone().unwrap_or("none".into()),
                changes.to.clone(),
                change.and_then(|c| c.old.clone()),
            ),
            Version::Before(_) => ("none".into(), "work".into(), None),
            Version::Commit(c) => (c.hash.clone(), "work".into(), c.path.clone()),
        };
        let mut query = vec![
            ("root", repo.root.as_str()),
            ("path", path.as_str()),
            ("from", from.as_str()),
            ("to", to.as_str()),
        ];
        if let Some(old) = &old_name {
            query.push(("old", old.as_str()));
        }
        let sides = self.wire.get(self.sid, model::path("file", &query), cx);
        // What is on the disk: a commit on show does not say, and an edit is to be seen all the same.
        let disk = (to != "work").then(|| {
            let query = [
                ("root", repo.root.as_str()),
                ("path", path),
                ("from", "none"),
                ("to", "work"),
            ];
            self.wire.get(self.sid, model::path("file", &query), cx)
        });
        let kept = match &version {
            Version::Before(s) => Some(s.text.clone()),
            _ => None,
        };
        let last = self
            .whole_path()
            .and_then(|file| self.seen.last(&file).cloned());
        let (name, whole) = (path.clone(), self.whole);
        let stepped = self.at > 0;
        self.reading = Some(cx.spawn(async move |this, cx| {
            let sides = answer::<Sides>(sides.await);
            let disk = match disk {
                Some(disk) => Some(answer::<Sides>(disk.await).ok()),
                None => None,
            };
            let read = match sides {
                Ok(sides) => {
                    let work =
                        async move { build(&name, sides, disk, kept, stepped && whole, last) };
                    Ok(cx.background_executor().spawn(work).await)
                }
                Err(why) => Err(why),
            };
            this.update(cx, |p, cx| {
                match read {
                    Ok(read) => p.take(read, cx),
                    Err(why) => p.not_read(why, cx),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The file did not read. The lines on show are of the version before the step, so that one is
    /// the one that is named.
    fn not_read(&mut self, why: String, cx: &mut Context<Self>) {
        if let Some(from) = self.stepped_from.take() {
            let was = self.versions.iter().position(|v| v.key() == from.key());
            self.at = was.unwrap_or(0);
            self.follow_comments(cx);
            self.lay_rows(cx);
        }
        self.fail(why, cx);
    }

    /// Takes in what was read: the scroll stays where it is, the comments follow their lines, and an
    /// edit that landed since the last look is marked.
    fn take(&mut self, read: Read, cx: &mut Context<Self>) {
        self.well();
        self.stepped_from = None;
        let top = self.top_line();
        let before = self.shown.replace(read.shown);
        if self.at > 0 {
            let shown = self.shown.as_ref();
            let side = shown.and_then(|s| s.old.as_ref().or(s.new.as_ref()));
            self.version_text = side.map(|t| t.text().clone());
        }
        if let (Some(file), Some(now)) = (self.whole_path(), &read.now) {
            let counts = |_: &str, _: &str| read.since.as_ref().map_or((0, 0), Diff::counts);
            let had = self.seen.last(&file).cloned();
            self.seen.read(&file, now, when::now_ms(), counts);
            // Only an edit of a file that was on show: one that is opened now has nothing to pulse.
            if let (Some(_), Some(had), Some(since)) = (&before, had, &read.since) {
                if had != *now {
                    let (mut add, mut del) = since.counts();
                    let mut earlier = Vec::new();
                    let last = self.landed.take();
                    if let Some(last) = last.filter(|l| l.at.elapsed() < TOGETHER) {
                        (add, del) = (add + last.add, del + last.del);
                        let moved = |r: &std::ops::Range<usize>| {
                            let to = since.carry(r.end.max(r.start + 1) - 1) + 1;
                            since.carry(r.start)..to
                        };
                        let lines = last.lines.iter().chain(&last.before);
                        earlier.extend(lines.filter(|r| !r.is_empty()).map(moved));
                    }
                    let on_show = self.shown.as_ref().and_then(|s| s.new.as_ref());
                    self.landed = Some(Landed {
                        lines: since.fresh(),
                        before: earlier,
                        add,
                        del,
                        at: Instant::now(),
                        here: on_show.is_some_and(|t| t.text() == now),
                    });
                }
            }
        }
        if let Some(file) = self.whole_path().filter(|_| read.gone) {
            self.seen.gone(&file, when::now_ms());
        }
        // The yes that is waited for was asked about another text.
        if self.now_text != read.now {
            self.confirm = false;
        }
        self.now_text = read.now;
        self.list_versions();
        self.follow_comments(cx);
        self.follow_marking(before.as_ref());
        // An edit above the lines on screen must not move them.
        let moved = before
            .as_ref()
            .zip(top)
            .and_then(|(before, (which, line, into))| {
                let shown = self.shown.as_ref()?;
                let (was, is) = match which {
                    Which::Old => (before.old.as_ref()?, shown.old.as_ref()?),
                    Which::New => (before.new.as_ref()?, shown.new.as_ref()?),
                };
                let line = if was.text() == is.text() {
                    line
                } else {
                    Diff::of(&was.all(), &is.all()).carry(line)
                };
                Some((which, line, into))
            });
        if before.is_none() {
            self.open.clear();
        }
        self.lay_rows(cx);
        if let Some(line) = self.goto.take() {
            self.show_line(Which::New, line, cx);
        } else if let Some((which, line, into)) = moved {
            if let Some(ix) = self.row_of(which, line) {
                self.list.scroll_to(ListOffset {
                    item_ix: ix,
                    offset_in_item: into,
                });
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Following the box

    /// Waits at the daemon for the repository to change, and reads again each time it did.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .repo
            .as_ref()
            .map(|r| r.root.clone())
            .filter(|_| self.on)
        else {
            self.watching = None;
            return;
        };
        self.watching = Some(cx.spawn(async move |this, cx| {
            let mut pause = AGAIN;
            // The stamp and the file it was made with: one for another file says nothing.
            let mut stamp: Option<(Option<String>, String)> = None;
            loop {
                let Ok((path, said)) = this.update(cx, |p, cx| {
                    let path = p.path.clone();
                    let mut query = vec![("root", root.as_str())];
                    if let Some(path) = &path {
                        query.push(("path", path));
                    }
                    if let Some((_, stamp)) = stamp.as_ref().filter(|(of, _)| *of == path) {
                        query.push(("stamp", stamp));
                    }
                    (
                        path.clone(),
                        p.wire.get(p.sid, model::path("watch", &query), cx),
                    )
                }) else {
                    return;
                };
                match answer::<Watched>(said.await) {
                    Ok(said) => {
                        pause = AGAIN;
                        stamp = Some((path, said.stamp));
                        if said.changed && this.update(cx, |p, cx| p.changed(cx)).is_err() {
                            return;
                        }
                    }
                    Err(why) if why == TOO_OLD => return,
                    Err(_) => {
                        cx.background_executor().timer(pause).await;
                        pause = (pause * 2).min(AGAIN_MAX);
                    }
                }
            }
        }));
    }

    /// Something changed on the box.
    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        let (wish, keep) = self.unmet.take().unwrap_or((Wish::default(), true));
        self.read_changes(wish, keep, cx);
    }

    // -----------------------------------------------------------------------------------------
    // Rows

    pub(super) fn layout(&self) -> Layout {
        match (self.whole, self.split) {
            (true, _) => Layout::File,
            (false, true) => Layout::Split,
            (false, false) => Layout::Unified,
        }
    }

    pub(super) fn set_whole(&mut self, whole: bool, cx: &mut Context<Self>) {
        if self.whole != whole {
            let top = self.top_line();
            self.whole = whole;
            // A step back shows the version itself as a file, and what came since as a diff.
            if self.at > 0 {
                self.read_file(cx);
            }
            self.lay_again(top, cx);
        }
    }

    pub(super) fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.split != split {
            let top = self.top_line();
            self.split = split;
            self.lay_again(top, cx);
        }
    }

    pub(super) fn unfold(&mut self, new: usize, cx: &mut Context<Self>) {
        self.open.insert(new);
        let top = self.top_line();
        self.lay_again(top, cx);
    }

    /// Makes the rows again and keeps the line that was at the top there.
    fn lay_again(&mut self, top: Option<(Which, usize, gpui::Pixels)>, cx: &mut Context<Self>) {
        self.lay_rows(cx);
        if let Some((ix, into)) = top.and_then(|(w, l, into)| Some((self.row_of(w, l)?, into))) {
            self.list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: into,
            });
        }
        cx.notify();
    }

    /// Makes the rows: the code, each comment under its last line, the editor under the picked ones.
    pub(super) fn lay_rows(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else {
            self.rows.clear();
            self.list.reset(0);
            return cx.notify();
        };
        let code = shown.diff.rows(self.layout(), &self.open);
        let mut rows = Vec::with_capacity(code.len() + 4);
        let mut under: Vec<(Which, usize, Row)> = self
            .comments_here()
            .filter(|(c, _)| Some(c.id) != self.draft.as_ref().and_then(|d| d.editing))
            .map(|(c, under)| (c.which, under, Row::Comment(c.id)))
            .collect();
        if let (Some(pick), true) = (self.pick, self.draft.is_some()) {
            under.push((pick.which, pick.last(), Row::Editor));
        }
        for row in code {
            let at = [Which::Old, Which::New].map(|w| (w, line_of(&row, w)));
            rows.push(Row::Code(row));
            under.retain(|(which, line, row)| {
                let here = at.contains(&(*which, Some(*line)));
                if here {
                    rows.push(row.clone());
                }
                !here
            });
        }
        // Their line is folded away or gone: they stand at the end rather than nowhere.
        rows.extend(under.into_iter().map(|(_, _, row)| row));
        if rows != self.rows || self.list.item_count() != rows.len() {
            let top = self.list.logical_scroll_top();
            self.rows = rows;
            self.list.reset(self.rows.len());
            self.list.scroll_to(top);
        } else {
            self.list.remeasure();
        }
        cx.notify();
    }

    /// The first line on screen, and how far it is scrolled over the top; `None` at the very top, which
    /// stays the top.
    fn top_line(&self) -> Option<(Which, usize, gpui::Pixels)> {
        let top = self.list.logical_scroll_top();
        if top.item_ix == 0 && top.offset_in_item <= px(0.) {
            return None;
        }
        self.rows[top.item_ix.min(self.rows.len())..]
            .iter()
            .enumerate()
            .find_map(|(k, row)| {
                let Row::Code(row) = row else { return None };
                let (which, line) = [Which::New, Which::Old]
                    .into_iter()
                    .find_map(|w| Some((w, line_of(row, w)?)))?;
                let into = if k == 0 { top.offset_in_item } else { px(0.) };
                Some((which, line, into))
            })
    }

    /// The row of a line, or the fold it is in.
    fn row_of(&self, which: Which, line: usize) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::Code(RowKind::Fold { old, new, len }) => {
                let from = match which {
                    Which::Old => *old,
                    Which::New => *new,
                };
                (from..from + len).contains(&line)
            }
            Row::Code(row) => line_of(row, which) == Some(line),
            _ => false,
        })
    }

    /// Scrolls so that the line is on screen with some lines above it, opening the fold it is in.
    pub(super) fn show_line(&mut self, which: Which, line: usize, cx: &mut Context<Self>) {
        let Some(mut ix) = self.row_of(which, line) else {
            return;
        };
        if let Row::Code(RowKind::Fold { new, .. }) = self.rows[ix] {
            self.open.insert(new);
            self.lay_rows(cx);
            ix = self.row_of(which, line).unwrap_or(ix);
        }
        self.list.scroll_to(ListOffset {
            item_ix: ix.saturating_sub(6),
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    /// To the edit that landed; while a commit is on show, to what is not committed yet.
    pub(super) fn show_landed(&mut self, cx: &mut Context<Self>) {
        let Some(landed) = self.landed.take() else {
            return;
        };
        let line = landed.lines.first().map(|l| l.start);
        if !landed.here {
            self.set_range(Range::Uncommitted, cx);
            self.goto = line;
        } else if let Some(line) = line {
            self.show_line(Which::New, line, cx);
        }
        // It pulses again where the user comes to look at it.
        self.landed = Some(Landed {
            at: Instant::now(),
            here: true,
            ..landed
        });
    }

    // -----------------------------------------------------------------------------------------
    // Words of a message

    /// Opens what a clicked word of a message names: a file at its line, or a commit.
    pub(crate) fn find(&mut self, word: &str, cx: &mut Context<Self>) {
        let call = model::path("find", &[("sid", &self.sid.to_string()), ("text", word)]);
        self.note = Some(format!("looking for {word}…").into());
        let word = word.to_owned();
        self.finding = Some(self.ask::<Found>(
            call,
            move |p, said, cx| match said {
                Ok(found) => {
                    p.note = None;
                    p.go_to(found, cx);
                }
                Err(why) => p.note = Some(format!("{word}: {why}").into()),
            },
            cx,
        ));
        cx.notify();
    }

    fn go_to(&mut self, found: Found, cx: &mut Context<Self>) {
        let root = match &found {
            Found::File { root, .. } | Found::Commit { root, .. } => root.clone(),
        };
        self.set_repo(&root, cx);
        self.chosen = true;
        self.led = true;
        if self.watching.is_none() {
            self.watch(cx);
        }
        match found {
            Found::Commit { hash, .. } => self.set_range(Range::Commit(hash), cx),
            Found::File { path, line, .. } => {
                let line = line.map(|l| l.saturating_sub(1));
                if self.path.as_ref() == Some(&path) && self.shown.is_some() && self.at == 0 {
                    if let Some(line) = line {
                        self.show_line(Which::New, line, cx);
                    }
                    return;
                }
                // A commit on show may not have the file: what is there now is what the word means.
                if matches!(self.range, Range::Commit(_) | Range::Last) {
                    self.range = Range::Uncommitted;
                }
                self.leave_file(cx);
                let wish = Wish {
                    path: Some(path),
                    line,
                };
                self.read_changes(wish, false, cx);
            }
        }
        cx.notify();
    }
}

/// The line of version `which` a row shows.
pub(super) fn line_of(row: &RowKind, which: Which) -> Option<usize> {
    match (row, which) {
        (RowKind::Line { old, .. } | RowKind::Pair { old, .. }, Which::Old) => *old,
        (RowKind::Line { new, .. } | RowKind::Pair { new, .. }, Which::New) => *new,
        (RowKind::Fold { .. }, _) => None,
    }
}

/// A version in the words of the version line and of a message.
/// `15:20:41`, local: an agent's edits come seconds apart.
pub(super) fn to_the_second(ms: i64) -> String {
    let clock = when::clock(ms, when::offset_at(ms));
    format!("{clock}:{:02}", ms.div_euclid(1000).rem_euclid(60))
}

pub(super) fn version_name(v: &Version) -> String {
    match v {
        Version::Now => "now".to_owned(),
        Version::Before(s) => {
            format!("before the edit at {}", to_the_second(s.until))
        }
        Version::Commit(c) => format!("as of {} {}", c.short(), c.subject),
    }
}

/// Makes the two texts and the diff between them. `kept` is the text of the version stepped back to
/// when the panel has it itself; `alone`: that version is shown as a file, not against now. `last` is
/// the file on the disk as it was last read.
fn build(
    name: &str,
    sides: Sides,
    disk: Option<Option<Sides>>,
    kept: Option<Arc<str>>,
    alone: bool,
    last: Option<Arc<str>>,
) -> Read {
    let why = |s: &Option<model::Side>| s.as_ref().and_then(|s| s.why.clone());
    let refused = why(&sides.new).or(why(&sides.old));
    let text = |s: Option<model::Side>| s.and_then(|s| s.text).map(Arc::<str>::from);
    let absent = sides.new.is_none();
    let (old, new) = (kept.or(text(sides.old)), text(sides.new));
    let (gone, now) = match disk {
        Some(Some(disk)) => (disk.new.is_none(), text(disk.new)),
        // not known: neither there nor gone
        Some(None) => (false, None),
        None => (absent, new.clone()),
    };
    let since = match (&last, &now) {
        (Some(last), Some(now)) if last != now => Some(Diff::of(
            &last.lines().collect::<Vec<_>>(),
            &now.lines().collect::<Vec<_>>(),
        )),
        _ => None,
    };
    let of = |t: Arc<str>| Arc::new(Text::of(name, t));
    let (old, new) = if alone {
        let version = old.map(of);
        (version.clone(), version)
    } else {
        (old.map(of), new.map(of))
    };
    let diff = if refused.is_some() {
        Diff::default()
    } else {
        let lines = |t| Option::<&Arc<Text>>::map_or(t, Vec::new(), |t| t.all());
        Diff::of(&lines(old.as_ref()), &lines(new.as_ref()))
    };
    let why = refused.map(|why| match why.as_str() {
        "binary" => "not a text file".to_owned(),
        "big" => "too large to show here (over 2 MB)".to_owned(),
        "secret" => "a file that holds keys or passwords is not shown".to_owned(),
        "ignored" => "git ignores this file, so it is not shown".to_owned(),
        _ => why,
    });
    Read {
        shown: Shown {
            old,
            new,
            diff,
            why,
        },
        now,
        gone,
        since,
    }
}
