//! The team board's data and the rules the panel draws it by, with no gpui in them: reading the
//! board's JSON, picking a person's tasks, grouping and ordering them, the next status a tick gives,
//! the due-date words and the bodies sent back. The clock is passed in, so the tests do not depend
//! on when they run.

use std::cmp::Ordering;

use femme_proto::rpc::Resp;
use serde_json::{json, Value};

use crate::accounts::clock;

/// Where a task is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// Not started.
    Todo,
    /// Someone is on it.
    InProgress,
    /// Finished.
    Done,
}

impl Status {
    /// The board's word for it; anything it does not know reads as to do.
    pub(crate) fn parse(s: &str) -> Status {
        match s {
            "in_progress" => Status::InProgress,
            "done" => Status::Done,
            _ => Status::Todo,
        }
    }

    /// The word the board takes.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::InProgress => "in_progress",
            Status::Done => "done",
        }
    }
}

/// A member of the team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Person {
    /// The key tasks are assigned by (`cem`).
    pub(crate) key: String,
    /// The name shown (`Cem`).
    pub(crate) name: String,
}

/// A category a task can be filed under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Category {
    /// Its id, as a task's `category_id` names it.
    pub(crate) id: String,
    /// Its name, shown in the task's chip.
    pub(crate) name: String,
}

/// One task, with the fields the panel uses.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Task {
    /// The board's id.
    pub(crate) id: String,
    /// One line of what to do.
    pub(crate) title: String,
    /// Whose it is (a [`Person::key`]).
    pub(crate) assignee: String,
    /// Where it is.
    pub(crate) status: Status,
    /// `YYYY-MM-DD`, if it has a date.
    pub(crate) due_date: Option<String>,
    /// A link to what came out of it.
    pub(crate) output_url: Option<String>,
    /// It comes back daily or weekly.
    pub(crate) recurring: bool,
    /// The category it is filed under.
    pub(crate) category_id: Option<String>,
    /// A place set by hand, first in its group.
    pub(crate) sort_order: Option<f64>,
    /// When it was finished (an ISO timestamp).
    pub(crate) completed_at: Option<String>,
    /// Its notes (the board's `description`), empty when none.
    pub(crate) notes: String,
    /// Its comments, oldest first.
    pub(crate) comments: Vec<Comment>,
}

/// One comment under a task.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Comment {
    /// Who wrote it (a [`Person::key`]).
    pub(crate) author: String,
    /// What it says.
    pub(crate) body: String,
    /// When (an ISO timestamp).
    pub(crate) created_at: Option<String>,
}

fn comment(v: &Value) -> Option<Comment> {
    Some(Comment {
        author: text(v, "author").unwrap_or_default(),
        body: text(v, "body")?,
        created_at: text(v, "created_at"),
    })
}

/// The whole board as `GET /api/team/tasks` gives it.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Board {
    /// Who this machine's key belongs to.
    pub(crate) me: Option<Person>,
    /// Everyone on the team, me included.
    pub(crate) team: Vec<Person>,
    /// Every task.
    pub(crate) tasks: Vec<Task>,
    /// Every category.
    pub(crate) categories: Vec<Category>,
}

impl Board {
    /// My key, or empty when the board did not say.
    pub(crate) fn me_key(&self) -> &str {
        self.me.as_ref().map_or("", |p| p.key.as_str())
    }

    /// The name of the category `id`.
    pub(crate) fn category(&self, id: Option<&str>) -> Option<&str> {
        let id = id?;
        self.categories
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.as_str())
    }

    /// Puts `task` in place of the one with its id, or adds it. A PATCH's answer carries no
    /// comments, so an answer without any keeps the ones there were.
    pub(crate) fn put(&mut self, mut task: Task) {
        match self.tasks.iter_mut().find(|t| t.id == task.id) {
            Some(t) => {
                if task.comments.is_empty() {
                    task.comments = std::mem::take(&mut t.comments);
                }
                *t = task
            }
            None => self.tasks.push(task),
        }
    }
}

/// A non-empty string field of `v`.
fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn person(v: &Value) -> Option<Person> {
    let key = text(v, "key")?;
    let name = text(v, "name").unwrap_or_else(|| key.clone());
    Some(Person { key, name })
}

/// One task from the board's JSON; `None` without an id or a title.
pub(crate) fn parse_task(v: &Value) -> Option<Task> {
    Some(Task {
        id: text(v, "id")?,
        title: text(v, "title")?,
        assignee: text(v, "assignee").unwrap_or_default(),
        status: Status::parse(v.get("status").and_then(Value::as_str).unwrap_or("")),
        due_date: text(v, "due_date"),
        output_url: text(v, "output_url"),
        recurring: text(v, "recurrence").is_some_and(|r| r != "none"),
        category_id: text(v, "category_id"),
        sort_order: v.get("sort_order").and_then(Value::as_f64),
        completed_at: text(v, "completed_at"),
        notes: v
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        comments: v
            .get("comments")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(comment).collect())
            .unwrap_or_default(),
    })
}

/// The board from the body of `GET /api/team/tasks`. Unknown fields are ignored and a task it
/// cannot read is left out; only a body that is not a JSON object is an error.
pub(crate) fn parse_board(body: &str) -> Result<Board, String> {
    let v: Value =
        serde_json::from_str(body).map_err(|_| "the board's answer is not JSON".to_owned())?;
    if !v.is_object() {
        return Err("the board's answer is not JSON".into());
    }
    let list = |key: &str| {
        v.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    Ok(Board {
        me: v.get("me").and_then(person),
        team: list("team").iter().filter_map(person).collect(),
        tasks: list("tasks").iter().filter_map(parse_task).collect(),
        categories: list("categories")
            .iter()
            .filter_map(|c| {
                Some(Category {
                    id: text(c, "id")?,
                    name: text(c, "name")?,
                })
            })
            .collect(),
    })
}

/// The task in a `{"task": …}` answer to a POST or PATCH.
pub(crate) fn parse_task_answer(body: &str) -> Option<Task> {
    let v: Value = serde_json::from_str(body).ok()?;
    parse_task(v.get("task")?)
}

/// Whose tasks the panel shows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) enum Filter {
    /// Mine.
    #[default]
    Mine,
    /// One other person's, by key.
    Person(String),
    /// Everyone's.
    All,
}

impl Filter {
    /// The chip's word for it.
    pub(crate) fn label(&self) -> &str {
        match self {
            Filter::Mine => "mine",
            Filter::Person(key) => key,
            Filter::All => "all",
        }
    }

    /// Who a task added under this filter is for: the person picked, else me.
    pub(crate) fn assignee<'a>(&'a self, me: &'a str) -> &'a str {
        match self {
            Filter::Person(key) => key,
            Filter::Mine | Filter::All => me,
        }
    }
}

/// The tasks `filter` lets through, `me` being my key.
pub(crate) fn shown<'a>(tasks: &'a [Task], filter: &Filter, me: &str) -> Vec<&'a Task> {
    tasks
        .iter()
        .filter(|t| match filter {
            Filter::Mine => t.assignee == me,
            Filter::Person(key) => &t.assignee == key,
            Filter::All => true,
        })
        .collect()
}

/// A group of the list, in the order drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    /// Started.
    InProgress,
    /// Not started.
    Todo,
    /// Finished in the last seven days.
    DoneThisWeek,
}

impl Group {
    /// The group's heading.
    pub(crate) fn heading(self) -> &'static str {
        match self {
            Group::InProgress => "IN PROGRESS",
            Group::Todo => "TO DO",
            Group::DoneThisWeek => "DONE THIS WEEK",
        }
    }
}

/// Whether a task finished at `completed_at` is still shown at `now` (unix seconds): within the
/// last seven days, or always when the board did not say when (or said it in a way not read).
pub(crate) fn done_this_week(completed_at: Option<&str>, now: i64) -> bool {
    match completed_at.and_then(clock::parse_iso) {
        Some(at) => now - at <= 7 * 86_400,
        None => true,
    }
}

/// The order within a group: a place set by hand first (by it), then by due date (dated before
/// undated), then by title.
pub(crate) fn order(a: &Task, b: &Task) -> Ordering {
    let by_place = match (a.sort_order, b.sort_order) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    let by_date = match (&a.due_date, &b.due_date) {
        (Some(x), Some(y)) => x.cmp(y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    by_place
        .then(by_date)
        .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
}

/// `tasks` in their groups, each ordered by [`order`]; an empty group is left out, and a done task
/// finished more than a week before `now` (unix seconds) is not shown.
pub(crate) fn grouped(tasks: Vec<&Task>, now: i64) -> Vec<(Group, Vec<&Task>)> {
    [Group::InProgress, Group::Todo, Group::DoneThisWeek]
        .into_iter()
        .filter_map(|g| {
            let mut in_g: Vec<&Task> = tasks
                .iter()
                .copied()
                .filter(|t| match g {
                    Group::InProgress => t.status == Status::InProgress,
                    Group::Todo => t.status == Status::Todo,
                    Group::DoneThisWeek => {
                        t.status == Status::Done && done_this_week(t.completed_at.as_deref(), now)
                    }
                })
                .collect();
            in_g.sort_by(|a, b| order(a, b));
            (!in_g.is_empty()).then_some((g, in_g))
        })
        .collect()
}

/// How a due date is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Past due.
    Overdue,
    /// Due today.
    Today,
    /// Due later.
    Later,
    /// No date.
    Undated,
}

/// The day number (days since 1970-01-01) of local time `now` (unix seconds) in a zone `offset`
/// seconds east of UTC.
pub(crate) fn today(now: i64, offset: i64) -> i64 {
    (now + offset).div_euclid(86_400)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Weekday names from 1970-01-01, a Thursday.
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];

/// The words for a due date `due` (`YYYY-MM-DD`) seen on day `today` (see [`today`]): `today`,
/// `tomorrow`, `yesterday`, a weekday within the next six days, else `22 Dec`; `no date` without
/// one. A date it cannot read is shown as given.
pub(crate) fn due_label(due: Option<&str>, today: i64) -> (String, Tone) {
    let Some(due) = due else {
        return ("no date".into(), Tone::Undated);
    };
    let day = due
        .get(..10)
        .and_then(|d| clock::parse_iso(&format!("{d}T00:00:00Z")))
        .map(|s| s.div_euclid(86_400));
    let Some(day) = day else {
        return (due.to_owned(), Tone::Later);
    };
    let diff = day - today;
    let tone = match diff {
        ..=-1 => Tone::Overdue,
        0 => Tone::Today,
        _ => Tone::Later,
    };
    let words = match diff {
        0 => "today".to_owned(),
        1 => "tomorrow".to_owned(),
        -1 => "yesterday".to_owned(),
        2..=6 => WEEKDAYS[day.rem_euclid(7) as usize].to_owned(),
        _ => {
            let month: usize = due[5..7].parse().unwrap_or(1);
            let d: u32 = due[8..10].parse().unwrap_or(1);
            format!("{d} {}", MONTHS[month.clamp(1, 12) - 1])
        }
    };
    (words, tone)
}

/// The body of `POST /api/team/tasks` for a new task.
pub(crate) fn create_body(title: &str, assignee: &str) -> String {
    json!({ "title": title, "assignee": assignee }).to_string()
}

/// The body of `PATCH /api/team/tasks/<id>` that sets a task's notes.
pub(crate) fn notes_body(notes: &str) -> String {
    json!({ "description": notes }).to_string()
}

/// The body of `POST /api/team/tasks/<id>/comments`.
pub(crate) fn comment_body(body: &str) -> String {
    json!({ "body": body }).to_string()
}

/// The comment in a `{"comment": …}` answer to a comment's POST.
pub(crate) fn parse_comment_answer(body: &str) -> Option<Comment> {
    let v: Value = serde_json::from_str(body).ok()?;
    comment(v.get("comment")?)
}

/// The body of `PATCH /api/team/tasks/<id>` that moves a task to `status`.
pub(crate) fn status_body(status: Status) -> String {
    json!({ "status": status.as_str() }).to_string()
}

/// What a non-2xx answer says went wrong: its `error`, else its text, else the status.
pub(crate) fn error_text(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let said = match v.get("error").and_then(Value::as_str) {
        Some(e) => e.trim(),
        None if v.is_null() => body.trim(),
        None => "",
    };
    if said.is_empty() {
        format!("HTTP {status}")
    } else {
        said.to_owned()
    }
}

/// The body of a board call that went through, else why it did not: the board's own words for an
/// error status, the daemon's for a request that never got an answer.
pub(crate) fn answer_body(answer: Result<Resp, String>) -> Result<String, String> {
    match answer {
        Ok(Resp::BoardApi { status, body }) if (200..300).contains(&status) => Ok(body),
        Ok(Resp::BoardApi { status, body }) => Err(error_text(status, &body)),
        Ok(_) => Err("the daemon answered something else than the board".into()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r##"{
        "me": {"key": "cem", "name": "Cem"},
        "team": [{"key": "onur", "name": "Onur", "avatar_url": null}, {"key": "cem"}, {"name": "x"}],
        "tasks": [
            {"id": "1", "title": "Pricing page", "assignee": "cem", "status": "in_progress",
             "due_date": "2026-12-14", "recurrence": "none", "category_id": "c1", "extra": 4},
            {"id": "2", "title": "Weekly numbers", "assignee": "onur", "status": "todo",
             "recurrence": "weekly", "sort_order": 2, "description": null},
            {"id": "3", "title": "Landing hero", "assignee": "cem", "status": "done",
             "output_url": "https://x.y", "completed_at": "2026-12-12T10:00:00Z"},
            {"id": "4", "assignee": "cem"},
            {"id": "5", "title": "Odd", "status": "blocked", "due_date": null}
        ],
        "categories": [{"id": "c1", "owner": "cem", "name": "site", "color": "#f0f", "position": 1}]
    }"##;

    fn task(id: &str, status: Status) -> Task {
        Task {
            id: id.into(),
            title: id.into(),
            assignee: "cem".into(),
            status,
            due_date: None,
            output_url: None,
            recurring: false,
            category_id: None,
            sort_order: None,
            completed_at: None,
            notes: String::new(),
            comments: Vec::new(),
        }
    }

    #[test]
    fn notes_and_comments_are_read_and_kept_over_a_patch() {
        let v = json!({"id": "a", "title": "T", "description": "see doc",
            "comments": [{"author": "onur", "body": "on it", "created_at": "2026-12-01T10:00:00Z"},
                         {"author": "cem", "body": "  "}]});
        let t = parse_task(&v).unwrap();
        assert_eq!(t.notes, "see doc");
        assert_eq!(t.comments.len(), 1, "an empty comment is left out");
        assert_eq!(t.comments[0].author, "onur");
        let mut b = Board {
            tasks: vec![t],
            ..Board::default()
        };
        let patched =
            parse_task_answer(r#"{"task": {"id": "a", "title": "T", "description": "new"}}"#)
                .unwrap();
        b.put(patched);
        assert_eq!(b.tasks[0].notes, "new");
        assert_eq!(
            b.tasks[0].comments.len(),
            1,
            "the PATCH answer has no comments"
        );
        let c = parse_comment_answer(r#"{"comment": {"author": "cem", "body": "hi"}}"#).unwrap();
        assert_eq!(c.body, "hi");
        assert_eq!(notes_body("x"), r#"{"description":"x"}"#);
        assert_eq!(comment_body("y"), r#"{"body":"y"}"#);
    }

    #[test]
    fn the_board_is_read_leniently() {
        let b = parse_board(BODY).unwrap();
        assert_eq!(b.me_key(), "cem");
        assert_eq!(b.team.len(), 2, "a member without a key is left out");
        assert_eq!(
            b.team[1].name, "cem",
            "a member without a name goes by the key"
        );
        assert_eq!(b.tasks.len(), 4, "a task without a title is left out");
        let t = &b.tasks[0];
        assert_eq!(t.status, Status::InProgress);
        assert_eq!(t.due_date.as_deref(), Some("2026-12-14"));
        assert!(!t.recurring);
        assert_eq!(b.category(t.category_id.as_deref()), Some("site"));
        assert!(b.tasks[1].recurring);
        assert_eq!(b.tasks[1].sort_order, Some(2.));
        assert_eq!(b.tasks[2].output_url.as_deref(), Some("https://x.y"));
        assert_eq!(
            b.tasks[3].status,
            Status::Todo,
            "an unknown status reads as to do"
        );
        assert_eq!(b.tasks[3].assignee, "");
        assert!(parse_board("[]").is_err());
        assert!(parse_board("<html>").is_err());
        assert_eq!(parse_board("{}").unwrap(), Board::default());
    }

    #[test]
    fn a_post_or_patch_answer_gives_its_task() {
        let t = parse_task_answer(r#"{"task": {"id": "9", "title": "New", "status": "todo"}}"#);
        assert_eq!(t.map(|t| t.id), Some("9".into()));
        assert_eq!(parse_task_answer(r#"{"ok": true}"#), None);
    }

    #[test]
    fn a_filter_picks_whose_tasks() {
        let b = parse_board(BODY).unwrap();
        let ids = |f: &Filter| -> Vec<String> {
            shown(&b.tasks, f, "cem")
                .iter()
                .map(|t| t.id.clone())
                .collect()
        };
        assert_eq!(ids(&Filter::Mine), ["1", "3"]);
        assert_eq!(ids(&Filter::Person("onur".into())), ["2"]);
        assert_eq!(ids(&Filter::All).len(), 4);
        assert_eq!(Filter::Mine.assignee("cem"), "cem");
        assert_eq!(Filter::All.assignee("cem"), "cem");
        assert_eq!(Filter::Person("dora".into()).assignee("cem"), "dora");
        assert_eq!(Filter::Person("dora".into()).label(), "dora");
    }

    #[test]
    fn groups_come_in_order_and_empty_ones_are_left_out() {
        let now = clock::parse_iso("2026-12-14T12:00:00Z").unwrap();
        let mut old = task("old", Status::Done);
        old.completed_at = Some("2026-12-01T00:00:00Z".into());
        let mut recent = task("recent", Status::Done);
        recent.completed_at = Some("2026-12-10T00:00:00Z".into());
        let undated_done = task("undated", Status::Done);
        let todo = task("todo", Status::Todo);
        let tasks = [old, recent, undated_done, todo];
        let got = grouped(tasks.iter().collect(), now);
        let names: Vec<_> = got
            .iter()
            .map(|(g, ts)| (*g, ts.iter().map(|t| t.id.as_str()).collect::<Vec<_>>()))
            .collect();
        assert_eq!(
            names,
            [
                (Group::Todo, vec!["todo"]),
                (Group::DoneThisWeek, vec!["recent", "undated"]),
            ]
        );
        assert!(grouped(Vec::new(), now).is_empty());
    }

    #[test]
    fn within_a_group_place_then_date_then_title() {
        let a = task("Banana", Status::Todo);
        let b = task("apple", Status::Todo);
        let mut c = task("Cherry", Status::Todo);
        let mut d = task("dated late", Status::Todo);
        let mut e = task("dated soon", Status::Todo);
        let mut f = task("Zed placed", Status::Todo);
        d.due_date = Some("2026-12-20".into());
        e.due_date = Some("2026-12-15".into());
        f.sort_order = Some(1.);
        c.sort_order = Some(0.5);
        let tasks = [a, b, c, d, e, f];
        let got = grouped(tasks.iter().collect(), 0);
        let order: Vec<_> = got[0].1.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            order,
            [
                "Cherry",
                "Zed placed",
                "dated soon",
                "dated late",
                "apple",
                "Banana"
            ]
        );
    }

    #[test]
    fn a_tick_goes_round() {
        for s in [Status::Todo, Status::InProgress, Status::Done] {
            assert_eq!(Status::parse(s.as_str()), s);
        }
    }

    #[test]
    fn due_dates_read_as_words() {
        // 2026-12-14 is a Monday.
        let day = today(clock::parse_iso("2026-12-14T23:30:00Z").unwrap(), 0);
        let label = |d: &str| due_label(Some(d), day);
        assert_eq!(label("2026-12-14"), ("today".into(), Tone::Today));
        assert_eq!(label("2026-12-15"), ("tomorrow".into(), Tone::Later));
        assert_eq!(label("2026-12-13"), ("yesterday".into(), Tone::Overdue));
        assert_eq!(label("2026-12-16"), ("Wed".into(), Tone::Later));
        assert_eq!(label("2026-12-20"), ("Sun".into(), Tone::Later));
        assert_eq!(label("2026-12-21"), ("21 Dec".into(), Tone::Later));
        assert_eq!(label("2026-12-01"), ("1 Dec".into(), Tone::Overdue));
        assert_eq!(label("2027-01-05"), ("5 Jan".into(), Tone::Later));
        assert_eq!(label("soon"), ("soon".into(), Tone::Later));
        assert_eq!(due_label(None, day), ("no date".into(), Tone::Undated));
        // An hour east of UTC, 23:30 UTC is already the next day.
        assert_eq!(
            today(clock::parse_iso("2026-12-14T23:30:00Z").unwrap(), 3600),
            day + 1
        );
    }

    #[test]
    fn done_is_kept_for_a_week() {
        let now = clock::parse_iso("2026-12-14T12:00:00Z").unwrap();
        assert!(done_this_week(Some("2026-12-08T12:00:00Z"), now));
        assert!(!done_this_week(Some("2026-12-07T11:59:59Z"), now));
        assert!(done_this_week(None, now));
        assert!(done_this_week(Some("whenever"), now));
    }

    #[test]
    fn bodies_are_json() {
        let v: Value = serde_json::from_str(&create_body("Say \"hi\"", "onur")).unwrap();
        assert_eq!(v, json!({"title": "Say \"hi\"", "assignee": "onur"}));
        let v: Value = serde_json::from_str(&status_body(Status::InProgress)).unwrap();
        assert_eq!(v, json!({"status": "in_progress"}));
    }

    #[test]
    fn an_error_answer_says_why() {
        assert_eq!(
            error_text(503, r#"{"error": "no board key on this machine"}"#),
            "no board key on this machine"
        );
        assert_eq!(error_text(502, "bad gateway"), "bad gateway");
        assert_eq!(error_text(500, r#"{"other": 1}"#), "HTTP 500");
        assert_eq!(error_text(500, ""), "HTTP 500");
        let ok = Resp::BoardApi {
            status: 201,
            body: "{}".into(),
        };
        assert_eq!(answer_body(Ok(ok)), Ok("{}".into()));
        let bad = Resp::BoardApi {
            status: 404,
            body: r#"{"error": "no such task"}"#.into(),
        };
        assert_eq!(answer_body(Ok(bad)), Err("no such task".into()));
        assert_eq!(answer_body(Err("down".into())), Err("down".into()));
    }
}
