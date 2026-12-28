//! Git, run so that nothing of a client's question can be an option of it, and nothing a repository's
//! own configuration names is started: the panel opens repositories an agent only unpacked. Its lists are read NUL-separated: a name may hold anything else.

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::Semaphore;

use super::{no, place, Said};

/// The longest one git may take.
const TIME_MAX: Duration = Duration::from_secs(10);
/// The most of its output that is read.
const OUT_MAX: u64 = 64 << 20;
/// How many run at once, whoever asks: the box has four cores and other work.
static AT_ONCE: Semaphore = Semaphore::const_new(4);

/// Before every command: takes no lock another git may want, and starts no pager, monitor or gpg.
const PLAIN: [&str; 12] = [
    "--no-pager",
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "color.ui=false",
    "-c",
    "log.showSignature=false",
    "-c",
    "log.showRoot=true",
    "-c",
    "i18n.logOutputEncoding=UTF-8",
];

pub(super) struct Out {
    /// The exit status; `None` when a signal ended it.
    pub code: Option<i32>,
    pub out: Vec<u8>,
    err: String,
}

/// The commands that read the work tree or write as it is written, and so would run a file through the
/// filters named for it (`filter.<name>.clean`, `.smudge`).
const FILTERS: [&str; 3] = ["status", "diff", "cat-file"];

/// Runs git in `root`, giving it `input`. What it says by its exit status is the caller's to read.
pub(super) async fn run(root: &Path, args: &[&str], input: &[u8]) -> Said<Out> {
    let _turn = AT_ONCE.acquire().await;
    let mut set = Vec::new();
    let filters = args.first().is_some_and(|a| FILTERS.contains(a));
    if filters && (args[0] != "cat-file" || args.contains(&"--filters")) {
        let names = ["--name-only", "--get-regexp", r"^filter\."];
        let asked = [&["config", "-z", "--show-scope"][..], &names].concat();
        let out = start(root, &asked, b"", &[]).await?;
        // 1: there is none
        if out.code != Some(1) {
            set = without_filters(&out.good()?);
        }
    }
    start(root, args, input, &set).await
}

/// The settings that switch off every filter a repository's own configuration sets, from
/// `config -z --show-scope --name-only`. The user's own filters stay: without git-lfs every file it
/// keeps would look changed.
///
/// The names stay the bytes they are: git takes any, and one that came back changed would switch off
/// another filter than the one that runs.
fn without_filters(out: &[u8]) -> Vec<(OsString, &'static str)> {
    let words: Vec<&[u8]> = out.split(|b| *b == 0).collect();
    let name = |key: &'_ [u8]| {
        let rest = key.strip_prefix(b"filter.")?;
        let end = rest.iter().rposition(|b| *b == b'.')?;
        Some(rest[..end].to_vec())
    };
    let mut names: Vec<Vec<u8>> = words
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|[scope, _]| matches!(*scope, b"local" | b"worktree"))
        .filter_map(|[_, key]| name(key))
        .collect();
    names.sort_unstable();
    names.dedup();
    const OFF: [(&str, &str); 4] = [
        ("clean", ""),
        ("smudge", ""),
        ("process", ""),
        ("required", "false"),
    ];
    let off = |name: Vec<u8>| {
        OFF.map(|(key, value)| {
            let key = [b"filter.", &name[..], b".", key.as_bytes()].concat();
            (OsString::from_vec(key), value)
        })
    };
    names.into_iter().flat_map(off).collect()
}

/// Ends git and whatever it started, unless it ended by itself.
struct Group(Option<rustix::process::Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

/// `set`: settings that go before all others. By the environment: a name may hold a `=`.
async fn start(root: &Path, args: &[&str], input: &[u8], set: &[(OsString, &str)]) -> Said<Out> {
    let mut cmd = Command::new("git");
    cmd.args(PLAIN);
    // that one takes names only, and refuses to be told so
    if args.first() != Some(&"check-ignore") {
        cmd.arg("--literal-pathspecs");
    }
    cmd.args(args).current_dir(root);
    // The daemon's own environment must not point it at another repository.
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(|n| n.starts_with("GIT_")) {
            cmd.env_remove(name);
        }
    }
    // Never a repository above `root`, never a question, never the network for a missing object.
    if let Some(above) = root.parent() {
        cmd.env("GIT_CEILING_DIRECTORIES", above);
    }
    cmd.env("GIT_CONFIG_COUNT", set.len().to_string());
    for (i, (key, value)) in set.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), key)
            .env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let done = tokio::time::timeout(TIME_MAX, async {
        let mut child = cmd.spawn()?;
        let pid = child
            .id()
            .and_then(|p| rustix::process::Pid::from_raw(p as i32));
        let mut group = Group(pid);
        let mut stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let (_, read, _) = tokio::join!(
            async move {
                // one that ends without reading it all says why by its status
                let _ = stdin.write_all(input).await;
            },
            async {
                let read = stdout.take(OUT_MAX + 1).read_to_end(&mut out).await;
                read.map(|n| n as u64 > OUT_MAX)
            },
            async { stderr.take(64 << 10).read_to_end(&mut err).await },
        );
        if read? {
            return Err(std::io::Error::other("its answer is too long"));
        }
        let code = child.wait().await?.code();
        group.0 = None;
        let err = String::from_utf8_lossy(&err).into_owned();
        Ok(Out { code, out, err })
    });
    match done.await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => no(500, format!("git: {e}")),
        Err(_) => no(500, "git took too long for this repository"),
    }
}

impl Out {
    /// Its output, when it went well.
    pub(super) fn good(self) -> Said<Vec<u8>> {
        if self.code == Some(0) {
            return Ok(self.out);
        }
        if self.err.contains("not a git repository") {
            return no(400, "root: not a git repository");
        }
        let why: String = self.err.lines().next().unwrap_or("it failed").into();
        no(500, format!("git: {}", why.trim()))
    }
}

/// The output of a git that has to go well.
pub(super) async fn git(root: &Path, args: &[&str]) -> Said<Vec<u8>> {
    run(root, args, b"").await?.good()
}

/// The one line of a git that answers with nothing and 1 when there is no such thing.
pub(super) async fn line(root: &Path, args: &[&str]) -> Said<Option<String>> {
    let out = run(root, args, b"").await?;
    if out.code == Some(1) {
        return Ok(None);
    }
    let line = String::from_utf8_lossy(&out.good()?).trim_end().to_owned();
    Ok(Some(line).filter(|l| !l.is_empty()))
}

/// The trimmed answer of git in `root`, for the rest of the daemon. `None`: it said no, or there is no
/// such folder; an error: it gave no answer (not started, or stopped at its time limit).
pub(crate) async fn ask(root: &Path, args: &[&str]) -> Said<Option<String>> {
    if !root.is_dir() {
        return Ok(None);
    }
    let out = run(root, args, b"").await?;
    let said = String::from_utf8_lossy(&out.out).trim().to_owned();
    Ok((out.code == Some(0)).then_some(said))
}

/// Whether `s` may be a revision: 4 to 40 hex digits.
pub(super) fn is_hash(s: &str) -> bool {
    (4..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The commit `rev` names. A branch may be called `beef`: only the commit whose hash begins so is it.
pub(super) async fn commit(root: &Path, rev: &str) -> Said<Option<String>> {
    if !is_hash(rev) {
        return no(400, "not a revision: 4 to 40 hex digits");
    }
    let name = format!("{rev}^{{commit}}");
    let out = run(root, &["rev-parse", "--verify", "--quiet", &name], b"").await?;
    // An unknown full hash is 128, an unknown or ambiguous short one is 1.
    if out.code != Some(0) && !out.err.contains("not a git repository") {
        return Ok(None);
    }
    let hash = String::from_utf8_lossy(&out.good()?).trim_end().to_owned();
    Ok(Some(hash).filter(|h| h.starts_with(&rev.to_ascii_lowercase())))
}

/// Those of `words` that are commits here, looked up by one git.
pub(super) async fn which_commits(root: &Path, words: &[&str]) -> Said<HashSet<String>> {
    let words: Vec<&str> = words.iter().copied().filter(|w| is_hash(w)).collect();
    if words.is_empty() {
        return Ok(HashSet::new());
    }
    let ask: String = words.iter().map(|w| format!("{w}^{{commit}}\n")).collect();
    let args = ["cat-file", "--batch-check=%(objectname)"];
    let out = run(root, &args, ask.as_bytes()).await?.good()?;
    // One line for each: its hash, or the word again and why not.
    let out = String::from_utf8_lossy(&out);
    let there = words.iter().zip(out.lines()).filter(|(word, line)| {
        line.starts_with(&word.to_ascii_lowercase()) && line.bytes().all(|b| b.is_ascii_hexdigit())
    });
    Ok(there.map(|(word, _)| (*word).to_owned()).collect())
}

pub(super) async fn known(root: &Path, rev: &str) -> Said<String> {
    let found = commit(root, rev).await?;
    found.map_or_else(
        || no(404, format!("no commit {rev} in this repository")),
        Ok,
    )
}

/// The commit that is checked out; `None` before the first one.
pub(super) async fn head(root: &Path) -> Said<Option<String>> {
    let args = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
    line(root, &args).await
}

/// The branch that is checked out; `None` when none is.
pub(super) async fn branch(root: &Path) -> Said<Option<String>> {
    let full = line(root, &["symbolic-ref", "--quiet", "HEAD"]).await?;
    Ok(full.map(|f| f.strip_prefix("refs/heads/").unwrap_or(&f).to_owned()))
}

/// The full name of the ref a branch is compared with, unless that is `branch` itself.
pub(super) async fn base(root: &Path, branch: Option<&str>) -> Said<Option<String>> {
    const REFS: [&str; 5] = [
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
        "refs/remotes/origin/master",
        "refs/heads/main",
        "refs/heads/master",
    ];
    let args = ["for-each-ref", "--format=%(refname)%00%(symref)"];
    let out = git(root, &[&args[..], &REFS].concat()).await?;
    let out = String::from_utf8_lossy(&out);
    let there: Vec<(&str, &str)> = out.lines().filter_map(|l| l.split_once('\0')).collect();
    let own = branch.map(|b| format!("refs/heads/{b}"));
    let found = REFS.iter().find_map(|r| {
        let (name, to) = there.iter().find(|(name, _)| name == r)?;
        // `origin/HEAD` stands for the branch it names
        let name = if to.is_empty() { name } else { to };
        (own.as_deref() != Some(name)).then(|| (*name).to_owned())
    });
    Ok(found)
}

/// A ref as people write it: `origin/main`.
pub(super) fn short(name: &str) -> &str {
    let known = ["refs/remotes/", "refs/heads/"];
    let short = known.iter().find_map(|p| name.strip_prefix(p));
    short.unwrap_or(name)
}

/// One commit.
pub(super) struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    subject: String,
    author: String,
    at: i64,
    /// The name the file asked about had in it.
    path: Option<String>,
}

impl Commit {
    pub(super) fn shown(&self) -> Value {
        json!({
            "hash": self.hash, "subject": self.subject, "author": self.author, "at": self.at,
            "path": self.path,
        })
    }
}

const FORMAT: &str = "--format=%x01%H%x00%P%x00%s%x00%an%x00%ct";

/// Reads a `log -z` in [`FORMAT`], with the names of one followed file if there are any: after a
/// commit's fields come a line break and `R100`, the old name and the new, or `M` and the name.
fn commits(out: &[u8], asked: Option<&str>) -> Vec<Commit> {
    let mut words = out.split(|b| *b == 0).map(String::from_utf8_lossy);
    let mut all: Vec<Commit> = Vec::new();
    // the name going back in time, for a commit that comes without one
    let mut name = asked.map(str::to_owned);
    while let Some(word) = words.next() {
        let mut next = || words.next().unwrap_or_default().into_owned();
        if let Some(hash) = word.strip_prefix('\x01') {
            all.push(Commit {
                hash: hash.to_owned(),
                parents: next().split_whitespace().map(str::to_owned).collect(),
                subject: next(),
                author: next(),
                at: next().parse::<i64>().unwrap_or(0) * 1000,
                path: name.clone(),
            });
        } else if let Some(status) = word.strip_prefix('\n').filter(|s| !s.is_empty()) {
            let first = next();
            let (was, is) = match status.starts_with(['R', 'C']) {
                true => (first, next()),
                false => (first.clone(), first),
            };
            if let Some(c) = all.last_mut() {
                c.path = Some(is);
            }
            name = Some(was);
        }
    }
    all
}

/// One commit's own words.
pub(super) async fn one(root: &Path, hash: &str) -> Said<Commit> {
    let out = git(root, &["log", "-1", "-z", FORMAT, hash, "--"]).await?;
    let found = commits(&out, None).pop();
    found.map_or_else(|| no(404, "no such commit"), Ok)
}

/// `GET log`: the newest commits, or those that changed `path` under any name it had.
pub(super) async fn log(root: &Path, path: Option<&str>, limit: usize) -> Said<Value> {
    path.map_or(Ok(()), place::inside)?;
    let Some(head) = head(root).await? else {
        return Ok(json!({ "commits": [] }));
    };
    let count = format!("--max-count={limit}");
    let mut args = vec!["log", "-z", FORMAT, &count];
    if path.is_some() {
        args.extend(["--follow", "--name-status", "-M"]);
        args.extend(["--no-ext-diff", "--no-textconv"]);
    }
    args.extend([&head, "--"]);
    args.extend(path);
    let out = git(root, &args).await?;
    let all: Vec<Value> = commits(&out, path).iter().map(Commit::shown).collect();
    Ok(json!({ "commits": all }))
}
