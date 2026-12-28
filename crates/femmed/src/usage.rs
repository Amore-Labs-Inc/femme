//! How much each feature is used: one line a use in `<state>/usage.tsv`, and the table
//! `femmed usage` makes of it.
//!
//! A use is a request somebody made on purpose: a message sent, a model switched, a terminal
//! opened, a pull request merged ([`features`]). What a client asks by itself (subscriptions,
//! pages, thumbnails, lists it reads again and again) is not one and is not written: a table full
//! of polling would say nothing about the person. A message that is a `/` command is counted
//! under the command's word; no other part of any message is written.
//!
//! A line is `<unix seconds>\t<who>\t<feature>`. `who` is the enrolled device's name (`femmed
//! devices`: the laptop, the phone), or [`BOX`] for a call made on the daemon's own machine (an
//! agent's `femmed show` or `spawn`, the SSH fallback), so a person's uses and the agents' are
//! told apart.
//!
//! What only a client knows (a switch in its menu, a panel opened) the client reports itself: a
//! `BoardApi` POST to [`REPORT_PATH`] with the feature's name as the body ([`reported`]). It
//! travels as a request every daemon already knows, so an app newer than its daemon is refused
//! the path and nothing more (a request the daemon could not decode would end the connection).
//! The front answers it itself; the board never hears of it.

// ponytail: an append-only file that is never trimmed, about 40 bytes a use: a few MB a year.
// Start a new file by year if it ever matters.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use femme_proto::rpc::{PromptHow, Req};

use crate::config::Config;

/// The log's name in the state dir.
pub(crate) const FILE: &str = "usage.tsv";
/// `who` for a call made on the daemon's own machine.
pub(crate) const BOX: &str = "box";
/// Where a client reports a use of its own: `Req::BoardApi`, POST, the name as the body.
pub(crate) const REPORT_PATH: &str = "/api/usage";
/// The most characters of a reported name that are written.
const NAME_MAX: usize = 60;
/// The days of the table's short column.
const RECENT_DAYS: i64 = 7;
const DAY: i64 = 86_400;

/// The command a message is, when it is one: `/model opus` is `/model`. A path (`/tmp/x is
/// full`) is not: a command's word has no second slash and no dot.
fn slash(text: &str) -> Option<String> {
    let word = text.trim_start().strip_prefix('/')?;
    let word = word.split(char::is_whitespace).next()?;
    let ok = !word.is_empty()
        && word.len() <= 40
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'));
    ok.then(|| format!("/{}", word.to_ascii_lowercase()))
}

/// Whether a `BoardApi` call is a client's report of a use.
pub(crate) fn is_report(method: &str, path: &str) -> bool {
    method.eq_ignore_ascii_case("POST") && path == REPORT_PATH
}

/// A reported name as it is written: one line, single spaces, at most [`NAME_MAX`] characters.
/// `None` when nothing is left of it.
pub(crate) fn reported(body: &str) -> Option<String> {
    let plain: String = body
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words: Vec<&str> = plain.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(NAME_MAX).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// The features `req` is a use of: none for what a client asks by itself. Every request is named
/// here, so a new one has to say what it is.
pub(crate) fn features(req: &Req) -> Vec<String> {
    let one = |name: &str| vec![name.to_string()];
    match req {
        // A client's own report: the name is the client's.
        Req::BoardApi { method, path, body } if is_report(method, path) => {
            reported(body).into_iter().collect()
        }
        // The team board: a change is the person's act, a read is the panel's.
        Req::BoardApi { method, path, .. } if crate::team::is_ours(path) => {
            crate::team::feature(method, path)
                .map(str::to_owned)
                .into_iter()
                .collect()
        }
        // The org chart: the same.
        Req::BoardApi { method, path, .. } if crate::org::is_ours(path) => {
            crate::org::feature(method, path)
                .map(str::to_owned)
                .into_iter()
                .collect()
        }
        // The notes: the same, and a save is the app's.
        Req::BoardApi { method, path, .. } if crate::notes::is_ours(path) => {
            crate::notes::feature(method, path)
                .map(str::to_owned)
                .into_iter()
                .collect()
        }
        // Coding mode: a version put back is the person's act, the rest the open tile reads.
        Req::BoardApi { method, path, .. } if crate::code::is_ours(path) => {
            crate::code::feature(method, path)
                .map(str::to_owned)
                .into_iter()
                .collect()
        }
        // The apps: the same.
        Req::BoardApi { method, path, .. } if crate::apps::is_ours(path) => {
            crate::apps::feature(method, path)
                .map(str::to_owned)
                .into_iter()
                .collect()
        }
        // A meeting is a use; the pieces of its audio are the recorder's.
        Req::BoardApi { method, path, .. } if crate::meetings::is_ours(path) => {
            crate::meetings::feature(method, path)
                .map(str::to_owned)
                .into_iter()
                .collect()
        }
        // The router's paths: a rating is the person's act, a suggestion is asked while they type.
        Req::BoardApi { method, path, .. } if crate::router::api::is_ours(path) => {
            crate::router::api::feature(method, path)
                .map(str::to_owned)
                .into_iter()
                .collect()
        }
        // Asked by the client itself, or read again and again while a panel is open.
        Req::Subscribe { .. }
        | Req::Unsubscribe { .. }
        | Req::TranscriptPage { .. }
        | Req::BlobGet { .. }
        | Req::BlobPut { .. }
        | Req::FsList { .. }
        | Req::FsRead { .. }
        | Req::Caps
        | Req::ServerInfo
        | Req::Commands
        | Req::Prs
        | Req::SessionOf { .. }
        | Req::PushRegister { .. }
        | Req::PushUnregister { .. }
        | Req::TaskOutput { .. }
        | Req::PaneClose { .. } => Vec::new(),
        Req::Prompt {
            text,
            attachments,
            how,
            ..
        } => {
            let mut out = vec![slash(text).unwrap_or_else(|| "message".into())];
            if !attachments.is_empty() {
                out.push("attachment".into());
            }
            match how {
                PromptHow::Queue => {}
                PromptHow::Steer => out.push("steer".into()),
                PromptHow::InterruptThenSend => out.push("interrupt and send".into()),
            }
            out
        }
        Req::SessionCreate {
            resume,
            fork,
            parent,
            ..
        } => {
            let mut out = one("new chat");
            if parent.is_some() {
                out.push("spawned chat".into());
            }
            match (resume, fork) {
                (Some(_), true) => out.push("fork conversation".into()),
                (Some(_), false) => out.push("resume conversation".into()),
                (None, _) => {}
            }
            out
        }
        Req::SessionClose { .. } => one("close chat"),
        Req::SessionLabel { .. } => one("rename chat"),
        Req::Interrupt { .. } => one("stop turn"),
        Req::TakeBack { .. } => one("take back message"),
        Req::Resend { .. } => one("resend message"),
        Req::Background { .. } => one("background task"),
        Req::TaskStop { .. } => one("stop background task"),
        Req::AnswerQuestion { .. } => one("answer question"),
        Req::Takeover { .. } => one("takeover"),
        Req::SetModel { .. } => one("switch model"),
        Req::CyclePermission { .. } => one("permission mode"),
        Req::PaneOpen { .. } => one("terminal"),
        Req::IssueCreate { .. } => one("board: new issue"),
        Req::IssuePatch { .. } => one("board: edit issue"),
        Req::IssueDelete { .. } => one("board: delete issue"),
        Req::Upload { .. } => one("upload"),
        // A file is written in pieces: the first one is the use.
        Req::FsWrite { offset: 0, .. } => one("files: write"),
        Req::FsWrite { .. } => Vec::new(),
        Req::FsZip { .. } => one("files: download folder"),
        Req::Folders { make: true, .. } => one("new folder"),
        Req::Folders { make: false, .. } => Vec::new(),
        // The accounts overlay reads with GET while it is open; anything else changes something.
        Req::BoardApi { method, .. } if method.eq_ignore_ascii_case("GET") => Vec::new(),
        Req::BoardApi { .. } => one("accounts: change"),
        Req::SetCap { .. } => one("accounts: set cap"),
        Req::Show { .. } => one("show media"),
        Req::PrVideo { .. } => one("pr: watch demo"),
        Req::PrMerge { .. } => one("pr: merge"),
        Req::PrClose { .. } => one("pr: close"),
        Req::PrFix { .. } => one("pr: fix"),
        Req::PrAutoFix { on: Some(_) } => one("pr: auto-fix switch"),
        Req::PrAutoFix { on: None } => Vec::new(),
        Req::FableHold { on: Some(_) } => one("accounts: fable hold switch"),
        Req::FableHold { on: None } => Vec::new(),
        Req::Google(femme_proto::rpc::GoogleOp::Status) => Vec::new(),
        Req::Google(
            femme_proto::rpc::GoogleOp::Mails { .. } | femme_proto::rpc::GoogleOp::Mail { .. },
        ) => one("mail: read"),
        Req::Google(femme_proto::rpc::GoogleOp::Events { .. }) => one("calendar: read"),
        Req::Google(_) => one("google: change"),
        Req::Keys(femme_proto::rpc::KeyOp::List) => Vec::new(),
        Req::Keys(_) => one("keys: change"),
        Req::Conversations { .. } | Req::PiConversations { .. } => one("old conversations list"),
        Req::McpStatus { .. } => one("mcp: servers list"),
        Req::McpSignIn { .. } => one("mcp: sign in"),
        Req::McpReconnect { .. } => one("mcp: reconnect"),
        Req::McpRestart { .. } => one("mcp: restart"),
        Req::GatewayModels => one("opengateway model list"),
    }
}

/// Writes one use by `who` of each of `features`, at `now` (unix ms), to `file`. A failure is
/// logged and nothing more: a count is never worth a request.
pub(crate) fn mark(file: &Path, now_ms: i64, who: &str, features: &[String]) {
    if features.is_empty() {
        return;
    }
    let (secs, who) = (now_ms / 1000, who.replace(['\t', '\n', '\r'], " "));
    let lines: String = features
        .iter()
        .map(|f| format!("{secs}\t{who}\t{f}\n"))
        .collect();
    let written = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut f| f.write_all(lines.as_bytes()));
    if let Err(e) = written {
        tracing::warn!(%e, file = %file.display(), "a use was not written");
    }
}

fn ago(now: i64, then: i64) -> String {
    match (now - then).max(0) / DAY {
        0 => "today".into(),
        days => format!("{days} d ago"),
    }
}

/// One feature's uses within the table's window.
#[derive(Default)]
struct Row {
    recent: u64,
    all: u64,
    last: i64,
    by: BTreeMap<String, u64>,
}

/// The table of `log` (the file's text) at `now` (unix seconds): every feature used in the last
/// `days` days, most used first, with its uses in the last [`RECENT_DAYS`] days and in all of
/// them, when it was last used, and by whom. Lines that are not a use are skipped.
pub fn report(log: &str, now: i64, days: u64) -> String {
    let days = i64::try_from(days).unwrap_or(i64::MAX).clamp(1, 36_500);
    let (from, recent) = (now - days * DAY, now - RECENT_DAYS * DAY);
    let mut rows: BTreeMap<&str, Row> = BTreeMap::new();
    let mut first = None;
    for line in log.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(at), Some(who), Some(feature)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(at) = at.parse::<i64>() else { continue };
        first = Some(first.map_or(at, |f: i64| f.min(at)));
        if at < from || feature.is_empty() {
            continue;
        }
        let row = rows.entry(feature).or_default();
        row.all += 1;
        row.recent += u64::from(at >= recent);
        row.last = row.last.max(at);
        *row.by.entry(who.to_string()).or_default() += 1;
    }
    let Some(first) = first else {
        return "no use recorded yet".into();
    };
    let since = match (now - first).max(0) / DAY {
        0 => "recording since today".into(),
        d => format!("recording for {d} days"),
    };
    if rows.is_empty() {
        return format!("no use in the last {days} days ({since})");
    }
    let mut rows: Vec<(&str, Row)> = rows.into_iter().collect();
    rows.sort_by(|a, b| b.1.all.cmp(&a.1.all).then(a.0.cmp(b.0)));
    let (all_head, recent_head) = (format!("{days} d"), format!("{RECENT_DAYS} d"));
    let wide = rows
        .iter()
        .map(|(f, _)| f.chars().count())
        .max()
        .unwrap_or(0);
    let wide = wide.max("feature".len());
    let mut out = format!("uses in the last {days} days ({since})\n");
    out += &format!(
        "{:wide$}  {recent_head:>6}  {all_head:>7}  {:10}  by\n",
        "feature", "last"
    );
    for (feature, row) in rows {
        let mut by: Vec<(String, u64)> = row.by.into_iter().collect();
        by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let by: Vec<String> = by.iter().map(|(who, n)| format!("{who} {n}")).collect();
        // The feature's own width counts chars, as `wide` does.
        let pad = " ".repeat(wide - feature.chars().count());
        out += &format!(
            "{feature}{pad}  {:>6}  {:>7}  {:10}  {}\n",
            row.recent,
            row.all,
            ago(now, row.last),
            by.join(", ")
        );
    }
    out.truncate(out.trim_end().len());
    out
}

/// `femmed usage`: the table of this machine's log.
pub(crate) fn print(cfg: &Config, days: u64) -> anyhow::Result<String> {
    let file = cfg.state_path(FILE);
    let log = match std::fs::read_to_string(&file) {
        Ok(log) => log,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => anyhow::bail!("{}: {e}", file.display()),
    };
    Ok(report(&log, femme_store::now_ms() / 1000, days))
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::rpc::Attachment;
    use femme_proto::Id;

    fn prompt(text: &str, attachments: usize, how: PromptHow) -> Req {
        Req::Prompt {
            sid: Id(1),
            text: text.into(),
            attachments: (0..attachments)
                .map(|i| Attachment {
                    name: format!("{i}.png"),
                    blob: [0; 32],
                })
                .collect(),
            how,
        }
    }

    #[test]
    fn a_message_is_a_message_and_a_command_is_its_word_only() {
        assert_eq!(
            features(&prompt("fix the bug", 0, PromptHow::Queue)),
            ["message"]
        );
        assert_eq!(
            features(&prompt("  /Model opus 5.5 max", 0, PromptHow::Queue)),
            ["/model"]
        );
        assert_eq!(features(&prompt("/btw", 0, PromptHow::Queue)), ["/btw"]);
        // Not commands: a path, a lone slash, a word too long to be one.
        for text in [
            "/tmp/x is full",
            "/",
            "/ model",
            "/a.b",
            &format!("/{}", "x".repeat(41)),
        ] {
            assert_eq!(
                features(&prompt(text, 0, PromptHow::Queue)),
                ["message"],
                "{text}"
            );
        }
        assert_eq!(
            features(&prompt("look", 2, PromptHow::Steer)),
            ["message", "attachment", "steer"]
        );
        assert_eq!(
            features(&prompt("no, this", 0, PromptHow::InterruptThenSend)),
            ["message", "interrupt and send"]
        );
    }

    #[test]
    fn what_a_client_asks_by_itself_is_no_use() {
        for req in [
            Req::Caps,
            Req::Prs,
            Req::ServerInfo,
            Req::FsRead {
                sid: Id(1),
                path: "a.png".into(),
            },
            Req::PrAutoFix { on: None },
            Req::FableHold { on: None },
            Req::Keys(femme_proto::rpc::KeyOp::List),
            Req::BoardApi {
                method: "get".into(),
                path: "/api/accounts".into(),
                body: String::new(),
            },
            Req::Folders {
                path: "~".into(),
                make: false,
            },
        ] {
            assert_eq!(features(&req), [] as [&str; 0], "{req:?}");
        }
        assert_eq!(features(&Req::PrMerge { number: 7 }), ["pr: merge"]);
        assert_eq!(features(&Req::PaneOpen { sid: Id(1) }), ["terminal"]);
        assert_eq!(
            features(&Req::BoardApi {
                method: "POST".into(),
                path: "/api/keys".into(),
                body: "{}".into(),
            }),
            ["accounts: change"]
        );
    }

    #[test]
    fn a_file_written_in_pieces_is_one_use() {
        let piece = |offset| Req::FsWrite {
            sid: Id(1),
            path: "a.bin".into(),
            offset,
            total: 3_000_000,
            data: Vec::new(),
            replace: false,
            was: None,
        };
        assert_eq!(features(&piece(0)), ["files: write"]);
        assert_eq!(features(&piece(1_000_000)), [] as [&str; 0]);
    }

    #[test]
    fn a_client_reports_a_use_of_its_own_by_name() {
        let report = |method: &str, path: &str, body: &str| {
            features(&Req::BoardApi {
                method: method.into(),
                path: path.into(),
                body: body.into(),
            })
        };
        assert_eq!(
            report("POST", REPORT_PATH, "dark mode: on"),
            ["dark mode: on"]
        );
        assert_eq!(
            report("post", REPORT_PATH, "  eye\tcare:\n on \r\n"),
            ["eye care: on"]
        );
        // One line of sixty characters at most, and never an empty one.
        assert_eq!(
            report("POST", REPORT_PATH, &"x".repeat(200)),
            ["x".repeat(60)]
        );
        assert_eq!(report("POST", REPORT_PATH, " \n "), [] as [&str; 0]);
        // Only that path and only POST: the rest is the board's.
        assert_eq!(report("GET", REPORT_PATH, "dark mode: on"), [] as [&str; 0]);
        assert_eq!(
            report("POST", "/api/usage/x", "dark mode: on"),
            ["accounts: change"]
        );
        assert!(is_report("POST", "/api/usage") && !is_report("DELETE", "/api/usage"));
    }

    #[test]
    fn uses_are_written_one_a_line_and_the_table_counts_them() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let now = 1_800_000_000i64;
        let at = |days_ago: i64| (now - days_ago * DAY) * 1000;
        let f = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        mark(&file, at(0), "laptop", &f(&["message", "attachment"]));
        mark(&file, at(1), "phone", &f(&["message"]));
        mark(&file, at(9), "laptop", &f(&["message"]));
        mark(&file, at(9), "tab\tbed", &f(&["/model"]));
        mark(&file, at(40), "laptop", &f(&["terminal"]));
        mark(&file, at(0), "laptop", &[]);
        let log = std::fs::read_to_string(&file).unwrap() + "junk\nnot\ta number\tx\n";
        assert_eq!(log.lines().count(), 8);
        assert!(log.starts_with(&format!(
            "{now}\tlaptop\tmessage\n{now}\tlaptop\tattachment\n"
        )));
        assert_eq!(
            report(&log, now, 30),
            "uses in the last 30 days (recording for 40 days)\n\
             feature        7 d     30 d  last        by\n\
             message          2        3  today       laptop 2, phone 1\n\
             /model           0        1  9 d ago     tab bed 1\n\
             attachment       1        1  today       laptop 1"
        );
        // A wider window takes the old one in; a narrow one with nothing in it says so.
        assert!(report(&log, now, 60).contains("terminal"));
        assert_eq!(
            report(&log, now + 100 * DAY, 7),
            "no use in the last 7 days (recording for 140 days)"
        );
        assert_eq!(report("", now, 30), "no use recorded yet");
    }
}
