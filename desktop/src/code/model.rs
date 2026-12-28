//! What the daemon says about a repository (`/api/code`, docs/coding-mode.md), as the panel keeps it.

use femme_proto::rpc::Resp;
use serde::de::DeserializeOwned;
use serde::Deserialize;

/// A repository the panel can show.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Repo {
    pub root: String,
    pub name: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    /// What "branch vs main" compares with.
    pub base: Option<String>,
    /// How many files are changed and not committed.
    pub dirty: usize,
    /// The chat that works in it, and its name.
    pub sid: Option<String>,
    pub chat: Option<String>,
    /// It is the asked chat's own, not one of its workers'.
    pub own: bool,
    pub at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Commit {
    pub hash: String,
    pub subject: String,
    pub author: String,
    /// Unix ms.
    pub at: i64,
    /// The file's name in that commit, when a file's history was asked for.
    pub path: Option<String>,
}

impl Commit {
    pub(crate) fn short(&self) -> &str {
        short(&self.hash)
    }
}

/// The first seven digits of a commit's hash.
pub(crate) fn short(hash: &str) -> &str {
    hash.get(..7).unwrap_or(hash)
}

/// One changed file.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct FileChange {
    pub path: String,
    /// Its name before a rename.
    pub old: Option<String>,
    pub status: String,
    pub add: usize,
    pub del: usize,
    pub bin: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Changes {
    /// The revisions the files are read at: `from` null is "nothing before it", `to` may be `work`.
    pub from: Option<String>,
    pub to: String,
    pub files: Vec<FileChange>,
    pub commit: Option<Commit>,
    /// Files left out of the list.
    pub more: usize,
}

/// One side of a file.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Side {
    pub text: Option<String>,
    pub len: u64,
    /// Why there is no text: `binary` or `big`.
    pub why: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Sides {
    pub old: Option<Side>,
    pub new: Option<Side>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Repos {
    pub repos: Vec<Repo>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Log {
    pub commits: Vec<Commit>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Watched {
    pub stamp: String,
    pub changed: bool,
}

/// What a clicked word of a message is.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Found {
    File {
        root: String,
        path: String,
        #[serde(default)]
        line: Option<usize>,
    },
    Commit {
        root: String,
        hash: String,
    },
}

/// Which changes are on show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Range {
    /// What is not committed yet.
    #[default]
    Uncommitted,
    /// The newest commit.
    Last,
    /// Everything since the branch left main.
    Branch,
    /// One commit, by its hash.
    Commit(String),
}

impl Range {
    /// As the daemon wants it.
    pub(crate) fn query(&self) -> &str {
        match self {
            Range::Uncommitted => "uncommitted",
            Range::Last => "last",
            Range::Branch => "branch",
            Range::Commit(hash) => hash,
        }
    }
}

/// The panel's words when the box's daemon does not know `/api/code` yet.
pub(crate) const TOO_OLD: &str = "the box's FEMME is too old for this";

/// `v` in the query of a path: every byte that is not unreserved (or `/`) percent-encoded.
pub(crate) fn escaped(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for &b in v.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `/api/code/<call>?a=b&…`, the values escaped.
pub(crate) fn path(call: &str, query: &[(&str, &str)]) -> String {
    let mut out = format!("/api/code/{call}");
    for (i, (name, value)) in query.iter().enumerate() {
        out.push(if i == 0 { '?' } else { '&' });
        out.push_str(name);
        out.push('=');
        out.push_str(&escaped(value));
    }
    out
}

/// The answer to a call, or the words that say why there is none.
pub(crate) fn answer<T: DeserializeOwned>(said: Result<Resp, String>) -> Result<T, String> {
    let (status, body) = match said? {
        Resp::BoardApi { status, body } => (status, body),
        _ => return Err("the box answered something else".to_owned()),
    };
    if (200..300).contains(&status) {
        return serde_json::from_str(&body)
            .map_err(|e| format!("the box's answer reads wrong: {e}"));
    }
    let why = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned));
    Err(match why {
        Some(why) => why,
        // A daemon without these calls hands them to the board, which has no such route.
        None if status == 404 => TOO_OLD.to_owned(),
        None => format!("the box said {status}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(status: u16, body: &str) -> Result<Resp, String> {
        Ok(Resp::BoardApi {
            status,
            body: body.to_owned(),
        })
    }

    #[test]
    fn a_value_reaches_the_daemon_as_it_is() {
        assert_eq!(
            path("file", &[("root", "/w/a b"), ("path", "ü&=.rs")]),
            "/api/code/file?root=/w/a%20b&path=%C3%BC%26%3D.rs"
        );
        assert_eq!(path("repos", &[]), "/api/code/repos");
    }

    #[test]
    fn an_answer_is_read_and_a_refusal_says_why() {
        let c: Changes = answer(said(
            200,
            r#"{"range":"last","from":null,"to":"abc1234","files":[{"path":"a.go","old":null,"status":"A","add":3,"del":0,"bin":false}],"commit":null,"more":0}"#,
        ))
        .unwrap();
        assert_eq!((c.from, c.files[0].add), (None, 3));
        let no = answer::<Changes>(said(409, r#"{"error":"it changed"}"#));
        assert_eq!(no.unwrap_err(), "it changed");
        assert_eq!(
            answer::<Changes>(said(404, "no such route")).unwrap_err(),
            TOO_OLD
        );
        assert_eq!(answer::<Changes>(Err("gone".into())).unwrap_err(), "gone");
    }

    #[test]
    fn a_found_word_is_a_file_or_a_commit() {
        let f: Found = answer(said(
            200,
            r#"{"kind":"file","root":"/w","path":"a.go","line":12}"#,
        ))
        .unwrap();
        assert_eq!(
            f,
            Found::File {
                root: "/w".into(),
                path: "a.go".into(),
                line: Some(12)
            }
        );
        let c: Found = answer(said(
            200,
            r#"{"kind":"commit","root":"/w","hash":"1bbd415"}"#,
        ))
        .unwrap();
        assert!(matches!(c, Found::Commit { .. }));
    }
}
