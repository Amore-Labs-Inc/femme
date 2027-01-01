//! The archive in the list (docs/org.md): the chats a daemon puts away stand apart, under one quiet
//! row at the end of their person's that opens and closes them; those of nobody share one at the end
//! of the list. Which those are is the daemon's to say;
//! here is only where they stand. A chat on screen keeps its place while it is there.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, Context, Div, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _,
};

use super::{Group, Lane, Row, Sidebar, ROW_H};
use crate::theme::{ink, muted, BODY_SIZE};
use crate::ui::{icon, meta, row, Glyph};

/// The group of the chats put away that are nobody's: a row, or a heading, for each of their folders
/// would fill the list with what is meant to be out of sight.
pub(super) const REST: &str = "archive:";

/// The chats put away, and those that keep their place although they are.
#[derive(Debug, Default)]
pub(super) struct Away {
    /// The chats beside the selected one.
    beside: Vec<Sid>,
    /// The chats on screen that were on the list when they came there, or since.
    stays: HashSet<Sid>,
    /// The groups whose archive is open.
    open: BTreeSet<String>,
}

impl Away {
    /// As this machine left it.
    pub(super) fn load() -> Self {
        Self {
            open: path().map(|p| read_from(&p)).unwrap_or_default(),
            ..Self::default()
        }
    }

    pub(super) fn is_open(&self, group: &str) -> bool {
        self.open.contains(group)
    }

    fn turn(&mut self, group: &str) {
        if !self.open.remove(group) {
            self.open.insert(group.to_owned());
        }
        // A test must not change what the user has open.
        if !cfg!(test) {
            if let Some(path) = path() {
                let _ = write_to(&path, &self.open);
            }
        }
    }

    /// Takes in what is on screen and what the daemon puts away now.
    pub(super) fn settle(&mut self, selected: Option<Sid>, archive: &HashSet<Sid>) {
        let on_screen: HashSet<Sid> = self.beside.iter().copied().chain(selected).collect();
        self.stays.retain(|s| on_screen.contains(s));
        let listed = on_screen.into_iter().filter(|s| !archive.contains(s));
        self.stays.extend(listed);
    }

    /// Whether `r` stands in the archive. A row can be newer than the daemon's word on it: one that
    /// works or asks is not away.
    pub(super) fn holds(&self, r: &Row, archive: &HashSet<Sid>) -> bool {
        let at_work = matches!(r.lane, Lane::Working | Lane::Blocked);
        archive.contains(&r.sid) && !at_work && !self.stays.contains(&r.sid)
    }
}

/// The groups with the rows that are `away` apart from the others: a person's at the end of theirs,
/// those of the folders together in one last group ([`REST`]). A folder with no other row is gone.
pub(super) fn apart(groups: Vec<Group>, away: impl Fn(&Row) -> bool) -> Vec<Group> {
    let mut rest = Vec::new();
    let mut out = Vec::with_capacity(groups.len());
    for mut g in groups {
        let (gone, here) = std::mem::take(&mut g.rows).into_iter().partition(&away);
        g.rows = on_their_own(here);
        let mut gone = on_their_own(gone);
        if g.person.is_some() {
            g.away = gone;
            out.push(g);
            continue;
        }
        rest.append(&mut gone);
        if !g.rows.is_empty() {
            out.push(g);
        }
    }
    if !rest.is_empty() {
        out.push(Group {
            cwd: REST.to_owned(),
            name: String::new(),
            dir: String::new(),
            rows: Vec::new(),
            away: rest,
            person: None,
        });
    }
    out
}

/// A chat whose starter is not among `rows` stands on its own there, and a starter counts only
/// those that are.
fn on_their_own(mut rows: Vec<Row>) -> Vec<Row> {
    let here: HashSet<Sid> = rows.iter().map(|r| r.sid).collect();
    for r in &mut rows {
        r.under = r.under.filter(|top| here.contains(top));
    }
    let under: Vec<Sid> = rows.iter().filter_map(|r| r.under).collect();
    for r in &mut rows {
        r.kids = under.iter().filter(|top| **top == r.sid).count();
    }
    rows
}

impl Sidebar {
    /// The chats beside the selected one on screen.
    pub(crate) fn set_beside(&mut self, sids: Vec<Sid>, cx: &mut Context<Self>) {
        if self.away.beside != sids {
            self.away.beside = sids;
            self.away.settle(self.selected, &self.shown.archive);
            cx.notify();
        }
    }

    /// The row that opens and closes the archive of `g`. Closed, it is marked when the chat on show
    /// is in it.
    pub(super) fn archive_row(&self, g: &Group, cx: &Context<Self>) -> Stateful<Div> {
        let open = self.away.is_open(&g.cwd);
        let on = !open && g.away.iter().any(|r| self.is_selected(r.sid));
        let group = g.cwd.clone();
        row(SharedString::from(format!("sba-{group}")), on)
            .flex_none()
            .gap(px(9.))
            .w_full()
            .h(px(ROW_H))
            .pl(px(13.))
            .pr(px(8.))
            // at the end of the list it belongs to no group above it
            .when(group == REST, |d| d.mt(px(6.)).pl(px(8.)))
            .on_hover(cx.listener(Self::hover_changed))
            .on_click(cx.listener(move |t, _, _, cx| {
                t.away.turn(&group);
                cx.notify();
            }))
            .child(icon(if open { Glyph::Down } else { Glyph::Right }))
            .child(
                div()
                    .flex_1()
                    .text_size(BODY_SIZE)
                    .line_height(px(20.))
                    .when(!on, |d| d.text_color(muted()))
                    .child("Archive"),
            )
            .child(meta(g.away.len().to_string()).when(on, |d| d.text_color(ink())))
    }
}

/// Where the open ones are kept: beside the other things this machine remembers of the app.
fn path() -> Option<PathBuf> {
    let var = |name| env::var_os(name).map(PathBuf::from);
    let state = var("XDG_STATE_HOME").filter(|p| p.is_absolute());
    let base = state.or_else(|| Some(var("HOME")?.join(".local/state")))?;
    Some(base.join("femme/archive-open"))
}

fn read_from(path: &Path) -> BTreeSet<String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let lines = text.lines().filter(|l| !l.is_empty());
    lines.map(str::to_owned).collect()
}

fn write_to(path: &Path, open: &BTreeSet<String>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(
        path,
        open.iter().flat_map(|g| [g, "\n"]).collect::<String>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidebar::{groups, nest, tests::session};
    use femme_proto::Id;

    fn row(n: u128, cwd: &str, parent: Option<u128>) -> Row {
        let mut s = session(n, 0);
        (s.cwd, s.parent) = (cwd.to_owned(), parent.map(Id));
        Row::of(&s)
    }

    fn sids(rows: &[Row]) -> Vec<u128> {
        rows.iter().map(|r| r.sid.0).collect()
    }

    fn put(away: &[u128], rows: Vec<Row>) -> Vec<Group> {
        apart(groups(&nest(rows)), |r| away.contains(&r.sid.0))
    }

    /// The same rows, all of them one person's.
    fn persons(away: &[u128], rows: Vec<Row>) -> Vec<Group> {
        let mut all = groups(&nest(rows));
        all.truncate(1);
        all[0].person = Some(Default::default());
        apart(all, |r| away.contains(&r.sid.0))
    }

    #[test]
    fn a_persons_chats_put_away_stand_apart_in_their_group() {
        let rows = vec![row(4, "/a", None), row(3, "/a", None)];
        let all = persons(&[4], rows.clone());
        assert_eq!(all.len(), 1);
        assert_eq!((sids(&all[0].rows), sids(&all[0].away)), (vec![3], vec![4]));
        // one with all of them away is there all the same
        let all = persons(&[4, 3], rows);
        assert_eq!((all.len(), all[0].away.len()), (1, 2));
    }

    #[test]
    fn nobodys_share_one_archive_at_the_end() {
        let rows = vec![
            row(5, "/a", None),
            row(4, "/a", None),
            row(3, "/b", None),
            row(2, "/c", None),
        ];
        let all = put(&[4, 3], rows.clone());
        let names: Vec<&str> = all.iter().map(|g| &*g.cwd).collect();
        assert_eq!(names, ["/a", "/c", REST]);
        assert_eq!(sids(&all[0].rows), [5]);
        assert!(all[0].away.is_empty() && all[1].away.is_empty());
        assert_eq!(
            (sids(&all[2].rows), sids(&all[2].away)),
            (vec![], vec![4, 3])
        );
        // nothing away: the list as it was
        assert_eq!(put(&[], rows.clone()), groups(&nest(rows)));
    }

    #[test]
    fn a_spawned_chat_is_indented_only_under_a_chat_that_is_there() {
        let chats = || {
            vec![
                row(1, "/a", None),
                row(2, "/a", Some(1)),
                row(3, "/a", Some(1)),
            ]
        };
        // one of its two is away: the count is of what is there
        let all = persons(&[3], chats());
        assert_eq!(
            (all[0].rows[0].kids, all[0].rows[1].under),
            (1, Some(Id(1)))
        );
        assert_eq!(all[0].away[0].under, None);
        // the starter is away, one it started is not
        let all = persons(&[1, 3], chats());
        assert_eq!(all[0].rows[0].under, None);
        assert_eq!(
            (all[0].away[0].kids, all[0].away[1].under),
            (1, Some(Id(1)))
        );
    }

    #[test]
    fn a_chat_on_screen_keeps_its_place_until_it_is_left() {
        let (one, two) = (row(1, "/a", None), row(2, "/a", None));
        let none = HashSet::new();
        let both = HashSet::from([Id(1), Id(2)]);
        let mut a = Away::default();
        a.settle(Some(Id(1)), &none);
        a.settle(Some(Id(1)), &both);
        assert!(!a.holds(&one, &both) && a.holds(&two, &both));
        // so does one beside it
        a.beside = vec![Id(1)];
        a.settle(Some(Id(2)), &both);
        assert!(!a.holds(&one, &both));
        // one opened out of the archive stays in there, until the daemon takes it out
        assert!(a.holds(&two, &both));
        a.settle(Some(Id(2)), &none);
        a.settle(Some(Id(2)), &both);
        assert!(!a.holds(&two, &both));
        // and once it is left, it goes
        a.beside.clear();
        a.settle(None, &both);
        assert!(a.holds(&one, &both) && a.holds(&two, &both));
    }

    #[test]
    fn a_chat_that_works_or_asks_is_not_away_whatever_was_said_before() {
        let archive = HashSet::from([Id(1)]);
        let a = Away::default();
        for (lane, away) in [
            (Lane::Working, false),
            (Lane::Blocked, false),
            (Lane::Idle, true),
            (Lane::Failed, true),
        ] {
            let r = Row {
                lane,
                ..row(1, "/a", None)
            };
            assert_eq!(a.holds(&r, &archive), away, "{lane:?}");
        }
    }

    #[test]
    fn what_was_open_is_open_the_next_time() {
        let dir = env::temp_dir().join(format!("femme-archive-{}", std::process::id()));
        let path = dir.join("femme/archive-open");
        assert!(read_from(&path).is_empty());
        let mut a = Away::default();
        a.turn("org:desk");
        a.turn("/a b");
        write_to(&path, &a.open).unwrap();
        assert_eq!(read_from(&path), a.open);
        fs::remove_dir_all(&dir).unwrap();
        a.turn("org:desk");
        assert!(!a.is_open("org:desk") && a.is_open("/a b"));
    }
}
