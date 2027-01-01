//! `POST /api/share`: the phone's share sheet (iOS's "Share > FEMME") sends photos, files, a link
//! or words into a chat while the app itself is closed. The phone's share extension cuts a share
//! into pieces of at most [`PIECE_MAX`] and hands each to the system's background upload as a
//! request of its own, so this is plain HTTP, not the `/femme/ws` connection. Pieces may come in
//! any order and more than once; the chat is handed the message once, when the last is in.
//!
//! One piece:
//!
//! ```text
//! POST /api/share
//! Authorization: Bearer <the device's token>         (the one `/femme/ws` takes)
//! Content-Length: 4 + <JSON length> + <the piece's length>
//!
//! <JSON length, u32 big-endian> <JSON> <the piece's bytes>
//! ```
//!
//! ```json
//! {"v":2, "id":"<ULID>", "sid":"<chat>", "text":"..", "files":[{"name":"a.jpg","size":123}],
//!  "pieces":3, "piece":{"k":0, "file":0, "at":0}}
//! ```
//!
//! Nothing but the token stands in the head, so no proxy's log can write the words or the names.
//! `pieces` is how many there are in all (0 for words alone, then without `piece`); `k` is this
//! one's number, `file` and `at` where its bytes go; its length is what follows the JSON. Every
//! file has at least one piece, and a file's pieces cover it exactly.
//!
//! The token (same lookup and revoking as `/femme/ws`), the length and the chat are checked before
//! a piece's bytes are read. Pieces are written to `<state>/share-tmp/<device>-<id>/`; when the
//! last is in, the files are put together, moved into the chat's uploads folder under cleaned
//! names (`uploads::file_name`), and the text with one `Attached:` line per file goes to the chat
//! as a message from the app does. That runs to its end even when the phone's connection breaks.
//!
//! Answers (JSON): `200 {"ok":true,"id":..,"done":false,"have":n}` for a piece kept, `"done":true`
//! once the chat has the message (also to any piece of a share delivered before, for 30 days and
//! over a restart: the `ops` table the app's requests use, see `KEEP_ID_MS`); 400 a bad piece or
//! one that does not fit the share's first, 401 no or a revoked token, 403 not a chat that takes
//! messages, 413 over a limit, 429 the box receives [`AT_ONCE_MB`] MiB at once already, 500 the
//! box could not write, 503 the chat is busy (send the piece again), 507 the box's disk is short.
//! An unfinished share is cleared after [`STALE`].
//!
//! No token, text or file name goes to a log: only the id, the piece's number and the sizes.
//! Every enrolled device is the owner's (`femmed pair`), so it may write to any of the owner's
//! chats, as the app may. This route reads nothing out: no list, no transcript.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use femme_proto::rpc::PromptHow;
use femme_proto::state::Agent;
use femme_proto::{DeviceId, OpId, Sid};
use femme_store::{auth, sha256};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;

use super::WsGate;
use crate::core::{CoreError, PaneRef};
use crate::daemon::{now_ms, Daemon};
use crate::session::MAIN;

/// The route.
pub const PATH: &str = "/api/share";
/// Most files one share carries: what a prompt may carry.
pub const FILES_MAX: usize = crate::uploads::ATTACHMENTS_MAX;
/// Most bytes one share carries, all files together.
pub const BYTES_MAX: u64 = 1 << 30;
/// Most bytes one piece carries: well under Caddy's 100 MB for a body, and sent in Caddy's five
/// minutes for a body on a line of about 0.45 Mbit/s.
pub const PIECE_MAX: u64 = 16 << 20;
/// Most pieces one share has.
pub const PIECES_MAX: u32 = 2048;
/// Longest text, in bytes.
pub const TEXT_MAX: usize = 32 << 10;
/// The longest a piece's JSON may be.
const JSON_MAX: u32 = 64 << 10;
/// Shares one device may have open (begun, not delivered) at once.
pub const OPEN_MAX: usize = 4;
/// An open share untouched this long gives up its place to a new one at [`OPEN_MAX`].
const IDLE_SHARE: Duration = Duration::from_secs(3600);
/// Megabytes of pieces the whole box receives at once: a piece costs its Content-Length rounded
/// up to whole MiB, at least 1, and gives its place back when it is on the disk. Over that: 429,
/// sent again later (the phone hands over at most 32 MB at once, so a share of photos goes in one
/// go).
pub const AT_ONCE_MB: u32 = 64;
/// Refused pieces read through at once (so the phone hears the answer, not a broken line); above
/// that a refusal is answered at once without reading.
const DRAINING: usize = 64;
/// Free disk that must stay after a piece, or a share put together, is written.
const KEEP_FREE: u64 = 20 << 30;
/// How long a piece's body may pause before it is dropped.
const IDLE: Duration = Duration::from_secs(120);
/// How long an unfinished share is kept since its last piece.
pub const STALE: Duration = Duration::from_secs(3 * 24 * 3600);
/// How often unfinished shares are looked for.
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
/// What a delivered id is bound to in the `ops` table after its digest.
const DONE: &[u8] = b"shared";
/// How long the box keeps a delivered share's id, so a resend answers "done" and is not delivered
/// again: the phone sends a share for at most 14 days after making it, also one whose answer it
/// lost. The `ops` table has no expiry of its own: the daily retention deletes rows whose `ts` is
/// older than a day (`femme_store::Caps::ops_ttl_ms`), and nothing else reads `ts`. So the row is
/// written with a `ts` this much minus a day in the future, which retention reaches 30 days after
/// delivery. `op_record` is `INSERT OR IGNORE`, so no later write moves it.
const KEEP_ID_MS: i64 = 30 * 86_400_000;
/// The future `ts` a delivered share's row gets: see [`KEEP_ID_MS`].
fn kept_ts(now: i64) -> i64 {
    now.saturating_add(KEEP_ID_MS - femme_store::Caps::default().ops_ttl_ms)
}
/// The share's digest, in its folder: what its first piece said.
const META: &str = "meta";
/// A piece being written ends in this until it is whole.
const PART: &str = ".part";

/// The lock of one share being received.
type ShareLock = Arc<tokio::sync::Mutex<()>>;

/// What the box receives at once: [`AT_ONCE_MB`] places of a MiB, and [`DRAINING`] places for
/// refused pieces read through.
struct Budget {
    places: Arc<tokio::sync::Semaphore>,
    draining: Arc<tokio::sync::Semaphore>,
}

impl Budget {
    fn new() -> Budget {
        Budget {
            places: Arc::new(tokio::sync::Semaphore::new(AT_ONCE_MB as usize)),
            draining: Arc::new(tokio::sync::Semaphore::new(DRAINING)),
        }
    }

    /// What a piece of `length` bytes costs: whole MiB, at least 1.
    fn cost(length: u64) -> u32 {
        u32::try_from(length.div_ceil(1 << 20).max(1)).unwrap_or(u32::MAX)
    }

    /// The places for a piece of `length` bytes, or `None` when the box has no room now.
    fn take(&self, length: u64) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.places
            .clone()
            .try_acquire_many_owned(Self::cost(length))
            .ok()
    }
}

/// What every share request shares.
pub struct Shares {
    gate: Arc<WsGate>,
    /// One lock per share being received: held while a piece is filed and while the share is
    /// put together and handed over.
    locks: Mutex<HashMap<(DeviceId, OpId), ShareLock>>,
    /// What is being received at the same time.
    budget: Budget,
    /// Held while a share is opened: the count of a device's open shares stays true.
    opening: tokio::sync::Mutex<()>,
    /// When unfinished shares were last looked for.
    swept: Mutex<Instant>,
}

impl Shares {
    /// The route's state; drops what was being written when the daemon stopped, and stale shares.
    pub fn new(gate: Arc<WsGate>) -> Arc<Shares> {
        if let Some(d) = gate.front().and_then(|f| f.daemon.upgrade()) {
            sweep(&tmp_root(&d), true);
        }
        Arc::new(Shares {
            gate,
            locks: Mutex::default(),
            budget: Budget::new(),
            opening: tokio::sync::Mutex::new(()),
            swept: Mutex::new(Instant::now()),
        })
    }

    fn lock(&self, key: (DeviceId, OpId)) -> ShareLock {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        locks.entry(key).or_default().clone()
    }

    fn unlock(&self, key: (DeviceId, OpId)) {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        if locks.get(&key).is_some_and(|l| Arc::strong_count(l) == 1) {
            locks.remove(&key);
        }
    }

    /// Looks for stale shares when it has not for [`SWEEP_EVERY`].
    fn maybe_sweep(&self, root: &Path) {
        // locks nobody holds or waits for (a request dropped while it waited leaves one)
        self.locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, l| Arc::strong_count(l) > 1);
        {
            let mut swept = self.swept.lock().unwrap_or_else(PoisonError::into_inner);
            if swept.elapsed() < SWEEP_EVERY {
                return;
            }
            *swept = Instant::now();
        }
        let root = root.to_owned();
        tokio::task::spawn_blocking(move || sweep(&root, false));
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    v: u32,
    id: OpId,
    sid: Sid,
    #[serde(default)]
    text: String,
    #[serde(default)]
    files: Vec<FileMeta>,
    pieces: u32,
    #[serde(default)]
    piece: Option<Piece>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMeta {
    name: String,
    size: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Piece {
    k: u32,
    file: u32,
    at: u64,
}

fn no(code: StatusCode, why: &str) -> Response {
    (code, axum::Json(json!({ "ok": false, "error": why }))).into_response()
}

fn kept(id: OpId, have: usize, missing: Vec<u32>) -> Response {
    let body = json!({ "ok": true, "id": id.to_string(), "done": false, "have": have,
        "missing": missing });
    (StatusCode::OK, axum::Json(body)).into_response()
}

fn done(id: OpId, dup: bool) -> Response {
    let body = json!({ "ok": true, "id": id.to_string(), "done": true, "dup": dup });
    (StatusCode::OK, axum::Json(body)).into_response()
}

/// What an id is bound to: the chat, the text, the files' names and sizes and the number of
/// pieces. A piece that says otherwise is not of this share.
fn digest(m: &Meta) -> [u8; 32] {
    let mut s = format!("femme-share/2\0{}\0{}\0{}\0", m.sid, m.text, m.pieces).into_bytes();
    for f in &m.files {
        s.extend_from_slice(format!("{}\0{}\0", f.name, f.size).as_bytes());
    }
    sha256(&s)
}

/// The piece's description checked against itself, given the piece's length. `Err` is the
/// answer's code and words.
fn check(m: &Meta, len: u64) -> Result<u64, (StatusCode, &'static str)> {
    let bad = |why: &'static str| Err((StatusCode::BAD_REQUEST, why));
    let big = |why: &'static str| Err((StatusCode::PAYLOAD_TOO_LARGE, why));
    if m.v != 2 {
        return bad("unknown share version");
    }
    if m.id.is_nil() || m.sid.is_nil() {
        return bad("a share needs an id and a chat");
    }
    if m.text.trim().is_empty() && m.files.is_empty() {
        return bad("nothing to share");
    }
    if m.text.len() > TEXT_MAX {
        return big("the text is too long");
    }
    if m.files.len() > FILES_MAX {
        return big("too many files");
    }
    if m.pieces > PIECES_MAX {
        return big("too many pieces");
    }
    if m.files.iter().any(|f| f.name.len() > 1024) {
        return bad("a file name is too long");
    }
    let total = m.files.iter().fold(0u64, |t, f| t.saturating_add(f.size));
    if total > BYTES_MAX {
        return big("too big");
    }
    if (m.pieces as usize) < m.files.len() {
        return bad("every file needs a piece");
    }
    if len > PIECE_MAX {
        return big("a piece is too big");
    }
    match m.piece {
        None if m.pieces == 0 && len == 0 => Ok(total),
        None => bad("which piece is this?"),
        Some(p) => {
            let Some(f) = m.files.get(p.file as usize) else {
                return bad("no such file");
            };
            if p.k >= m.pieces || p.at.saturating_add(len) > f.size || (len == 0 && f.size > 0) {
                return bad("the piece does not fit its file");
            }
            Ok(total)
        }
    }
}

/// Free bytes on the filesystem that holds `dir`.
fn free_bytes(dir: &Path) -> io::Result<u64> {
    let st = rustix::fs::statvfs(dir).map_err(io::Error::from)?;
    Ok(st.f_bavail.saturating_mul(st.f_frsize))
}

/// Where shares are kept while their pieces arrive.
fn tmp_root(d: &Daemon) -> PathBuf {
    d.cfg.state_path("share-tmp")
}

/// Removes shares untouched for [`STALE`], and at `start` every piece half written (no request
/// runs then).
fn sweep(root: &Path, start: bool) {
    let Ok(dirs) = std::fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for dir in dirs.flatten() {
        let path = dir.path();
        let old = dir
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > STALE);
        if old {
            forget(&path);
            tracing::info!(
                "share: an unfinished share was cleared after {} days",
                STALE.as_secs() / 86400
            );
            continue;
        }
        if start {
            for f in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                if f.file_name().to_string_lossy().ends_with(PART) {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }
}

/// How many shares `device` has open.
fn open_of(root: &Path, device: DeviceId) -> usize {
    let prefix = format!("{device}-");
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .count()
}

/// Ends a share under its own lock, by forget()'s rule.
async fn forget_locked(shares: &Shares, root: &Path, device: DeviceId, id: OpId) {
    let dir = root.join(format!("{device}-{id}"));
    if !dir.exists() {
        return;
    }
    let lock = shares.lock((device, id));
    let held = lock.lock().await;
    forget(&dir);
    drop(held);
    drop(lock);
    shares.unlock((device, id));
}

/// At [`OPEN_MAX`]: ends the device's oldest share untouched for [`IDLE_SHARE`], if its lock is
/// free (one being handed over is not idle). Whether a place was freed.
fn free_place(shares: &Shares, root: &Path, device: DeviceId) -> bool {
    let Some(old) = oldest_idle(root, device) else {
        return false;
    };
    let id = old
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix(&format!("{device}-")))
        .and_then(|n| n.parse::<OpId>().ok());
    let Some(id) = id else {
        return false;
    };
    let lock = shares.lock((device, id));
    let freed = match lock.try_lock() {
        Ok(_held) => {
            forget(&old);
            tracing::info!("share: an untouched share gave up its place");
            true
        }
        Err(_) => false,
    };
    drop(lock);
    shares.unlock((device, id));
    freed
}

/// The device's open share untouched the longest, if that is longer than [`IDLE_SHARE`].
fn oldest_idle(root: &Path, device: DeviceId) -> Option<PathBuf> {
    let prefix = format!("{device}-");
    let now = SystemTime::now();
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| {
            let age = now
                .duration_since(e.metadata().ok()?.modified().ok()?)
                .ok()?;
            (age > IDLE_SHARE).then_some((age, e.path()))
        })
        .max_by_key(|(age, _)| *age)
        .map(|(_, p)| p)
}

/// Bytes the open shares have announced and not yet written, all of them.
fn owed(root: &Path) -> u64 {
    let mut owed = 0u64;
    for dir in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if dir.path().join(HANDED).exists() {
            continue;
        }
        let total = std::fs::read(dir.path().join(META))
            .ok()
            .and_then(|m| {
                m.get(32..40)
                    .map(|b| u64::from_be_bytes(b.try_into().unwrap_or_default()))
            })
            .unwrap_or(0);
        let written: u64 = pieces_in(&dir.path())
            .map(|p| p.values().map(|&(_, _, len)| len).sum())
            .unwrap_or(0);
        owed = owed.saturating_add(total.saturating_sub(written));
    }
    owed
}

/// The numbers of the pieces not yet in.
fn missing(have: &BTreeMap<u32, (u32, u64, u64)>, pieces: u32) -> Vec<u32> {
    (0..pieces)
        .filter(|k| !have.contains_key(k))
        .take(64)
        .collect()
}

/// A piece's file name: its number and where it goes, so the folder alone says what is in.
fn piece_name(p: Piece, len: u64) -> String {
    format!("p-{}-{}-{}-{}", p.k, p.file, p.at, len)
}

/// The pieces in a share's folder: number -> (file, at, len).
fn pieces_in(dir: &Path) -> io::Result<BTreeMap<u32, (u32, u64, u64)>> {
    let mut found = BTreeMap::new();
    for e in std::fs::read_dir(dir)? {
        let name = e?.file_name();
        let name = name.to_string_lossy();
        let Some(rest) = name.strip_prefix("p-") else {
            continue;
        };
        if rest.ends_with(PART) {
            continue;
        }
        let n: Vec<&str> = rest.split('-').collect();
        if let [k, file, at, len] = n[..] {
            if let (Ok(k), Ok(file), Ok(at), Ok(len)) =
                (k.parse(), file.parse(), at.parse(), len.parse())
            {
                found.insert(k, (file, at, len));
            }
        }
    }
    Ok(found)
}

/// A request body read in order: the JSON's length and the JSON, then the piece.
struct Reader {
    stream: BodyDataStream,
    pending: Bytes,
    /// Bytes taken out of `pending` so far.
    read: u64,
}

impl Reader {
    async fn fill(&mut self) -> Result<(), (StatusCode, &'static str)> {
        while self.pending.is_empty() {
            self.pending = match tokio::time::timeout(IDLE, self.stream.next()).await {
                Err(_) => return Err((StatusCode::BAD_REQUEST, "the upload stalled")),
                Ok(None) => return Err((StatusCode::BAD_REQUEST, "the upload ended early")),
                Ok(Some(Err(_))) => return Err((StatusCode::BAD_REQUEST, "the upload broke off")),
                Ok(Some(Ok(chunk))) => chunk,
            };
        }
        Ok(())
    }

    async fn exact(&mut self, n: usize) -> Result<Vec<u8>, (StatusCode, &'static str)> {
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            self.fill().await?;
            let take = (n - out.len()).min(self.pending.len());
            out.extend_from_slice(&self.pending.split_to(take));
            self.read += take as u64;
        }
        Ok(out)
    }

    /// Reads past the next `len` bytes.
    async fn skip(&mut self, len: u64) -> Result<(), (StatusCode, &'static str)> {
        let mut left = len;
        while left > 0 {
            self.fill().await?;
            let take = left.min(self.pending.len() as u64) as usize;
            let _ = self.pending.split_to(take);
            self.read += take as u64;
            left -= take as u64;
        }
        Ok(())
    }

    /// Writes the next `len` bytes to `out`, in pieces as they come.
    async fn copy(
        &mut self,
        out: &mut tokio::fs::File,
        len: u64,
    ) -> Result<(), (StatusCode, &'static str)> {
        let mut left = len;
        while left > 0 {
            self.fill().await?;
            let take = left.min(self.pending.len() as u64) as usize;
            let chunk = self.pending.split_to(take);
            self.read += take as u64;
            out.write_all(&chunk).await.map_err(|_| WRITE)?;
            left -= take as u64;
        }
        Ok(())
    }
}

/// A refusal to a phone with a valid token: the rest of its piece is read first, so a proxy in
/// front passes the answer on instead of making a 502 of a request it was still sending.
///
/// The piece is read through first, so the phone hears the answer rather than a broken line;
/// with [`DRAINING`] refusals already reading, it is answered at once. It takes none of the
/// box's [`AT_ONCE_MB`] places, and gives back only those its request took (when it ends).
async fn refuse(
    shares: &Shares,
    body: &mut Reader,
    length: u64,
    code: StatusCode,
    why: &str,
) -> Response {
    if let Ok(_draining) = shares.budget.draining.try_acquire() {
        let left = length.saturating_sub(body.read);
        let _ = body.skip(left).await;
    }
    no(code, why)
}

/// The answer when the box cannot write a share's files: a retry may work.
const WRITE: (StatusCode, &str) = (
    StatusCode::INTERNAL_SERVER_ERROR,
    "the box cannot write the files",
);

/// Whether `id` was delivered before: `Some(answer)` when it was (or belongs to another share).
fn taken(d: &Daemon, device: DeviceId, id: OpId, bound: &[u8; 32]) -> Option<Response> {
    match d.store.read(|c| auth::op_lookup(c, device, id)) {
        Ok(Some(row)) => Some(match row.split_at_checked(32) {
            Some((b, DONE)) if b == bound => done(id, true),
            _ => no(StatusCode::BAD_REQUEST, "that id belongs to another share"),
        }),
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(%e, "share: op lookup failed");
            Some(no(StatusCode::SERVICE_UNAVAILABLE, "try again"))
        }
    }
}

/// The route's handler: one piece.
pub async fn receive(
    State(shares): State<Arc<Shares>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // Who, and how long, from the head alone.
    let (front, device) = match super::ws::device(&shares.gate, &headers, &Default::default()) {
        Ok(found) => found,
        Err((code, why)) => return no(code, why),
    };
    let Some(d) = front.daemon.upgrade() else {
        return no(StatusCode::SERVICE_UNAVAILABLE, "the daemon is stopping");
    };
    let length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let Some(length) = length else {
        return no(
            StatusCode::LENGTH_REQUIRED,
            "a piece needs its Content-Length",
        );
    };
    if length > 4 + u64::from(JSON_MAX) + PIECE_MAX {
        return no(StatusCode::PAYLOAD_TOO_LARGE, "a piece is too big");
    }
    let root = tmp_root(&d);
    shares.maybe_sweep(&root);
    // From here on the token is good and the length is small: a refusal reads the piece through.
    let mut body = Reader {
        stream: body.into_data_stream(),
        pending: Bytes::new(),
        read: 0,
    };
    let Some(places) = shares.budget.take(length) else {
        return refuse(
            &shares,
            &mut body,
            length,
            StatusCode::TOO_MANY_REQUESTS,
            "too many pieces at once",
        )
        .await;
    };
    // The piece's description, from the front of the body.
    let size = match body.exact(4).await {
        Ok(b) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        Err((code, why)) => return no(code, why),
    };
    if size > JSON_MAX || u64::from(size) + 4 > length {
        return refuse(
            &shares,
            &mut body,
            length,
            StatusCode::BAD_REQUEST,
            "the piece's description does not fit",
        )
        .await;
    }
    let m: Meta = match body.exact(size as usize).await {
        Ok(json) => match serde_json::from_slice(&json) {
            Ok(m) => m,
            Err(_) => {
                return refuse(
                    &shares,
                    &mut body,
                    length,
                    StatusCode::BAD_REQUEST,
                    "this does not describe a share",
                )
                .await
            }
        },
        Err((code, why)) => return no(code, why),
    };
    let len = length - 4 - u64::from(size);
    let total = match check(&m, len) {
        Ok(total) => total,
        Err((code, why)) => return refuse(&shares, &mut body, length, code, why).await,
    };
    let id = m.id;
    let bound = digest(&m);
    if let Some(answer) = taken(&d, device, id, &bound) {
        let _ = body.skip(length.saturating_sub(body.read)).await;
        return answer;
    }
    // The chat: one of this box's, open, with an agent to take a message.
    let session = match d.session(m.sid) {
        Ok(s) if s.closed.is_none() && s.agent != Agent::Shell => s,
        // A share to a chat that takes nothing will never be delivered: what it has here goes.
        Ok(_) => {
            forget_locked(&shares, &root, device, id).await;
            return refuse(
                &shares,
                &mut body,
                length,
                StatusCode::FORBIDDEN,
                "that chat takes no messages",
            )
            .await;
        }
        Err(_) => {
            forget_locked(&shares, &root, device, id).await;
            return refuse(
                &shares,
                &mut body,
                length,
                StatusCode::FORBIDDEN,
                "not a chat you can write to",
            )
            .await;
        }
    };
    let pane = PaneRef {
        machine: session.name.is_some().then(|| "instinct".to_string()),
        handle: session.handle,
        no: MAIN,
    };
    let dir = root.join(format!("{device}-{id}"));
    let key = (device, id);
    // The share's first piece opens it and fixes what it is; a piece that says otherwise is not of
    // it. A device has at most OPEN_MAX shares open.
    // Decided under the opening lock, answered after it: a refusal reads the rest of its piece,
    // which may take minutes on a slow line, and every piece waits for this lock.
    let refused: Option<(StatusCode, &'static str)> = {
        let _opening = shares.opening.lock().await;
        let meta = dir.join(META);
        // A 'meta' of another length is one a crash cut short: taken as missing.
        match std::fs::read(&meta).ok().filter(|m| m.len() == 40) {
            Some(first) if first[..32] != bound[..] => {
                Some((StatusCode::BAD_REQUEST, "that id belongs to another share"))
            }
            Some(_) => None,
            None => {
                // Words alone take no place. At the limit the device's oldest share untouched for
                // IDLE_SHARE gives its place up (under its own lock: one being handed over is not
                // idle); if it comes again, its pieces are sent anew.
                let full = m.pieces > 0 && !dir.exists() && open_of(&root, device) >= OPEN_MAX;
                let freed = full && free_place(&shares, &root, device);
                if full && !freed {
                    Some((
                        StatusCode::TOO_MANY_REQUESTS,
                        "too many shares open, wait for one",
                    ))
                } else {
                    let made = std::fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(&dir)
                        .and_then(|()| {
                            let part = dir.join(format!("{META}{PART}"));
                            std::fs::write(&part, [&bound[..], &total.to_be_bytes()].concat())?;
                            std::fs::rename(&part, &meta)
                        });
                    match made {
                        Ok(()) => None,
                        Err(e) => {
                            tracing::warn!(%e, "share: cannot open it");
                            let _ = std::fs::remove_dir_all(&dir);
                            Some(WRITE)
                        }
                    }
                }
            }
        }
    };
    if let Some((code, why)) = refused {
        return refuse(&shares, &mut body, length, code, why).await;
    }
    // The piece, written in pieces, under a name it only takes once it is whole.
    if let Some(p) = m.piece {
        let name = piece_name(p, len);
        let path = dir.join(&name);
        let have = pieces_in(&dir).unwrap_or_default();
        match have.get(&p.k) {
            // A piece twice: kept once, its bytes read through.
            Some(&was) if was == (p.file, p.at, len) => {
                if let Err((code, why)) = body.skip(len).await {
                    return no(code, why);
                }
            }
            Some(_) => {
                return refuse(
                    &shares,
                    &mut body,
                    length,
                    StatusCode::BAD_REQUEST,
                    "that piece came before with other bytes",
                )
                .await
            }
            // The pieces together may not come to more than the share announced.
            None if have.values().map(|&(_, _, l)| l).sum::<u64>() + len > total => {
                return refuse(
                    &shares,
                    &mut body,
                    length,
                    StatusCode::BAD_REQUEST,
                    "more bytes than the share announced",
                )
                .await
            }
            None => {
                // What every open share has announced and not yet written counts as used.
                let owed = owed(&root);
                match free_bytes(&dir) {
                    Ok(free) if free >= owed.saturating_add(KEEP_FREE) => {}
                    Ok(_) => {
                        return refuse(
                            &shares,
                            &mut body,
                            length,
                            StatusCode::INSUFFICIENT_STORAGE,
                            "the box's disk is full",
                        )
                        .await
                    }
                    Err(e) => {
                        tracing::warn!(%e, "share: cannot read the free disk");
                        return refuse(
                            &shares,
                            &mut body,
                            length,
                            StatusCode::INSUFFICIENT_STORAGE,
                            "the box's disk is full",
                        )
                        .await;
                    }
                }
                let part = dir.join(format!("{name}-{}{PART}", femme_proto::Id::new()));
                let written = async {
                    let mut out = tokio::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(&part)
                        .await
                        .map_err(|_| WRITE)?;
                    body.copy(&mut out, len).await?;
                    // flush returns the error of the last write; sync_all alone does not.
                    out.flush().await.map_err(|_| WRITE)?;
                    out.sync_all().await.map_err(|_| WRITE)?;
                    tokio::fs::rename(&part, &path).await.map_err(|_| WRITE)
                };
                // A connection that breaks mid-piece drops this future: the half piece goes.
                let guard = RemoveOnDrop(Some(part.clone()));
                let result = written.await;
                drop(guard);
                if let Err((code, why)) = result {
                    tracing::info!(%id, k = p.k, "share: piece not received ({why})");
                    return no(code, why);
                }
            }
        }
    }
    // The piece is on the disk: its places go back now, not after the hand-over.
    drop(places);
    // Nothing may follow the piece.
    loop {
        match body.fill().await {
            Err((_, "the upload ended early")) => break,
            Ok(()) if body.pending.is_empty() => {}
            _ => return no(StatusCode::BAD_REQUEST, "more bytes than the piece"),
        }
    }
    // A phone revoked while it uploaded delivers nothing.
    if let Err((code, why)) = super::ws::device(&shares.gate, &headers, &Default::default()) {
        return no(code, why);
    }
    // The rest runs to its end on its own: a connection that breaks now does not stop a hand-over
    // half way.
    let job = Finish {
        d,
        shares: shares.clone(),
        key,
        device,
        pane,
        m,
        bound,
        total,
        dir,
    };
    match tokio::spawn(job.run()).await {
        Ok(answer) => answer,
        Err(e) => {
            tracing::warn!(%id, %e, "share: delivery failed");
            no(StatusCode::INTERNAL_SERVER_ERROR, "not received, try again")
        }
    }
}

/// Removes a half-written piece when the request ends before it is whole.
struct RemoveOnDrop(Option<PathBuf>);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// After a piece is kept: when all are in, put the share together and hand it to the chat, once.
struct Finish {
    d: Arc<Daemon>,
    shares: Arc<Shares>,
    key: (DeviceId, OpId),
    device: DeviceId,
    pane: PaneRef,
    m: Meta,
    bound: [u8; 32],
    total: u64,
    dir: PathBuf,
}

impl Finish {
    async fn run(self) -> Response {
        let lock = self.shares.lock(self.key);
        let held = lock.lock().await;
        let answer = self.locked().await;
        drop(held);
        drop(lock);
        self.shares.unlock(self.key);
        answer
    }

    async fn locked(&self) -> Response {
        let (d, m, id) = (&self.d, &self.m, self.m.id);
        // Another piece's hand-over may have been first: then this late piece's folder goes.
        if let Some(answer) = taken(d, self.device, id, &self.bound) {
            if answer.status() == StatusCode::OK {
                let _ = std::fs::remove_dir_all(&self.dir);
            }
            return answer;
        }
        // A try before may have put the files into the chat's folder already: the same ones go
        // again, so no failure can pile up copies, and a half-delivered message keeps its files.
        let paths = match handed(&self.dir) {
            Some(paths) => {
                if let Some(refused) = self.chat_refuses() {
                    return refused;
                }
                paths
            }
            None => match self.put_together().await {
                Ok(paths) => paths,
                Err(answer) => return *answer,
            },
        };
        let text = match paths.is_empty() {
            true => m.text.trim_end().to_owned(),
            false => crate::uploads::with_lines(&m.text, &paths),
        };
        // Marked as tried before the hand-over: a try that ends without saying (the daemon stops,
        // the agent's end is unknown) may have reached the chat, and then its files must stay.
        let tried = self.dir.join(TRIED);
        let tried_before = tried.exists();
        if !tried_before && std::fs::write(&tried, b"").is_err() {
            return no(WRITE.0, WRITE.1);
        }
        let _pasted = d.pasted.text(id, &text);
        if let Err(e) = d
            .pane_prompt_after(&self.pane, &text, PromptHow::Queue, Some(id), None)
            .await
        {
            let (code, why, kind) = match e {
                CoreError::NotFound => {
                    (StatusCode::FORBIDDEN, "not a chat you can write to", "gone")
                }
                CoreError::Bad(_) => (StatusCode::FORBIDDEN, "that chat takes no messages", "bad"),
                CoreError::Busy | CoreError::Conflict(_) => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the chat is busy, try again",
                    "busy",
                ),
                _ => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the chat did not take it, try again",
                    "failed",
                ),
            };
            // These say the agent was handed nothing: this try's mark goes again (one left by an
            // earlier try that ended without saying stays). A chat that is gone or takes nothing
            // will not take it later: the share goes, its files only when no try may have reached
            // the chat. Any other failure keeps both: the next try hands over the same files.
            if kind != "failed" && !tried_before {
                let _ = std::fs::remove_file(&tried);
            }
            if matches!(kind, "gone" | "bad") {
                forget(&self.dir);
            }
            tracing::info!(%id, kind, "share: the chat did not take it");
            return no(code, why);
        }
        crate::org::waiting::wrote(d, &m.text, m.sid);
        d.notifier.answered(m.sid);
        let row = [&self.bound[..], DONE].concat();
        if let Err(e) = d
            .store
            .write(|tx| tx.op_record(self.device, id, &row, kept_ts(now_ms())))
        {
            tracing::warn!(%e, "share: delivered but not recorded");
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        let (files, bytes, pieces) = (m.files.len(), self.total, m.pieces);
        tracing::info!(%id, files, pieces, bytes, "share: delivered");
        done(id, false)
    }

    /// `Some(403)` when the chat takes no messages now (closed, gone, a shell); the share goes.
    fn chat_refuses(&self) -> Option<Response> {
        match self.d.session(self.m.sid) {
            Ok(s) if s.closed.is_none() && s.agent != Agent::Shell => None,
            _ => {
                forget(&self.dir);
                Some(no(StatusCode::FORBIDDEN, "that chat takes no messages"))
            }
        }
    }

    /// All pieces in: the files put together and moved into the chat's uploads folder under
    /// cleaned names. `Err` is the answer: not all in yet, or what went wrong.
    async fn put_together(&self) -> Result<Vec<PathBuf>, Box<Response>> {
        let (d, m, id) = (&self.d, &self.m, self.m.id);
        let have = match pieces_in(&self.dir) {
            Ok(have) => have,
            Err(e) => {
                tracing::warn!(%e, "share: cannot read its folder");
                return Err(Box::new(no(WRITE.0, WRITE.1)));
            }
        };
        if have.len() < m.pieces as usize {
            return Err(Box::new(kept(id, have.len(), missing(&have, m.pieces))));
        }
        if let Some(refused) = self.chat_refuses() {
            return Err(Box::new(refused));
        }
        // Every file covered exactly by its pieces.
        let mut by_file: Vec<Vec<(u64, u64, u32)>> = vec![Vec::new(); m.files.len()];
        for (&k, &(file, at, len)) in &have {
            by_file[file as usize].push((at, len, k));
        }
        for (f, list) in m.files.iter().zip(&mut by_file) {
            list.sort();
            let mut end = 0;
            for &(at, len, _) in list.iter() {
                if at != end {
                    end = u64::MAX;
                    break;
                }
                end += len;
            }
            if end != f.size {
                let _ = std::fs::remove_dir_all(&self.dir);
                return Err(Box::new(no(
                    StatusCode::BAD_REQUEST,
                    "the pieces do not make up the files",
                )));
            }
        }
        // Putting the files together writes the share once more.
        let need = self
            .total
            .saturating_add(owed(self.dir.parent().unwrap_or(&self.dir)));
        match free_bytes(&self.dir) {
            Ok(free) if free >= need.saturating_add(KEEP_FREE) => {}
            _ => {
                return Err(Box::new(no(
                    StatusCode::INSUFFICIENT_STORAGE,
                    "the box's disk is full",
                )))
            }
        }
        // Put together and moved into the chat's uploads folder, under cleaned names.
        let uploads = d.cfg.state_path("uploads").join(m.sid.to_string());
        let names: Vec<String> = m.files.iter().map(|f| f.name.clone()).collect();
        let dir = self.dir.clone();
        let moved = tokio::task::spawn_blocking(move || {
            let uploads = std::path::absolute(&uploads)?;
            let mut paths = Vec::with_capacity(names.len());
            for (n, (name, list)) in names.iter().zip(&by_file).enumerate() {
                let whole = dir.join(format!("f-{n}"));
                let made = join(&dir, &whole, n as u32, list).and_then(|()| {
                    crate::uploads::adopt(&uploads, &crate::uploads::file_name(name), &whole)
                });
                match made {
                    Ok(path) => paths.push(path),
                    Err(e) => {
                        let _ = std::fs::remove_file(&whole);
                        remove(&paths);
                        return Err(e);
                    }
                }
            }
            Ok(paths)
        })
        .await;
        match moved {
            Ok(Ok(paths)) => {
                // Remembered with the share, then the pieces are not needed any more.
                if let Err(e) = remember(&self.dir, &paths) {
                    tracing::warn!(%e, "share: cannot note its files");
                    remove(&paths);
                    return Err(Box::new(no(WRITE.0, WRITE.1)));
                }
                for (k, &(file, at, len)) in &have {
                    let _ = std::fs::remove_file(
                        self.dir.join(piece_name(Piece { k: *k, file, at }, len)),
                    );
                }
                Ok(paths)
            }
            Ok(Err(e)) => {
                tracing::warn!(%e, "share: cannot put the files into the chat's folder");
                Err(Box::new(no(WRITE.0, WRITE.1)))
            }
            Err(e) => {
                tracing::warn!(%e, "share: putting the files together failed");
                Err(Box::new(no(WRITE.0, WRITE.1)))
            }
        }
    }
}

/// Writes a file's pieces, in order, into `whole`.
fn join(dir: &Path, whole: &Path, file: u32, list: &[(u64, u64, u32)]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(whole)?;
    for &(at, len, k) in list {
        let piece = dir.join(piece_name(Piece { k, file, at }, len));
        let mut from = std::fs::File::open(&piece)?;
        if io::copy(&mut from, &mut out)? != len {
            // short on disk: that piece goes, so that it can come again
            let _ = std::fs::remove_file(&piece);
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "a piece is short",
            ));
        }
    }
    out.sync_all()
}

/// The share's files in the chat's folder, once put there: one path a line.
const HANDED: &str = "handed";

/// Notes the files a share put in the chat's folder, with the share.
fn remember(dir: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let list: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    let tmp = dir.join(format!("{HANDED}{PART}"));
    std::fs::write(&tmp, list.join("\n"))?;
    std::fs::rename(tmp, dir.join(HANDED))
}

/// The files a try before put in the chat's folder, when all are still there.
fn handed(dir: &Path) -> Option<Vec<PathBuf>> {
    let list = std::fs::read_to_string(dir.join(HANDED)).ok()?;
    let paths: Vec<PathBuf> = list
        .lines()
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect();
    paths.iter().all(|p| p.exists()).then_some(paths)
}

/// A share whose files may have reached the chat: forget() then keeps them. One copy too many
/// rather than a message whose files are gone.
const TRIED: &str = "tried";

/// Ends a share that will not be delivered: its own folder, and the files it put in the chat's
/// folder unless a try may have handed them over ([`TRIED`]).
fn forget(dir: &Path) {
    if dir.join(TRIED).exists() {
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    if let Ok(list) = std::fs::read_to_string(dir.join(HANDED)) {
        for p in list.lines().filter(|l| !l.is_empty()) {
            let _ = std::fs::remove_file(p);
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Removes files a share put in a chat's folder.
fn remove(paths: &[PathBuf]) {
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_takes_64_mib_at_once_and_a_refusal_frees_nothing() {
        let b = Budget::new();
        assert_eq!(
            (Budget::cost(0), Budget::cost(1), Budget::cost(1 << 20)),
            (1, 1, 1)
        );
        assert_eq!(Budget::cost((16 << 20) + 100), 17);
        // many small pieces pass, up to the 64 places
        let small: Vec<_> = (0..AT_ONCE_MB).map(|_| b.take(10).expect("fits")).collect();
        assert!(b.take(10).is_none(), "the 65th waits");
        drop(small);
        // a piece over what is left gets 429: three whole pieces (51 MiB) and one more of 17
        let big: Vec<_> = (0..3)
            .map(|_| b.take((16 << 20) + 100).expect("fits"))
            .collect();
        assert!(b.take((16 << 20) + 100).is_none(), "over 64 MiB");
        assert!(b.take(10).is_some(), "13 places are still free");
        // refusals read through under their own small count and take no place
        let draining: Vec<_> = (0..DRAINING)
            .map(|_| b.draining.try_acquire().expect("drains"))
            .collect();
        assert!(
            b.draining.try_acquire().is_err(),
            "the next refusal answers at once"
        );
        drop(draining);
        assert_eq!(b.places.available_permits(), 64 - 51);
        drop(big);
        assert_eq!(b.places.available_permits(), 64, "all given back");
    }

    #[test]
    fn stale_shares_and_half_pieces_go() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = (root.path().join("old"), root.path().join("new"));
        for d in [&old, &new] {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("p-0-0-0-1"), b"a").unwrap();
            std::fs::write(d.join(format!("p-1-0-1-1-x{PART}")), b"b").unwrap();
        }
        let long_ago = SystemTime::now() - STALE - Duration::from_secs(60);
        std::fs::File::open(&old)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        sweep(root.path(), false);
        assert!(!old.exists(), "a share untouched for days goes");
        assert!(
            new.join(format!("p-1-0-1-1-x{PART}")).exists(),
            "a piece being written stays"
        );
        sweep(root.path(), true);
        assert!(
            new.join("p-0-0-0-1").exists(),
            "whole pieces stay over a restart"
        );
        assert!(
            !new.join(format!("p-1-0-1-1-x{PART}")).exists(),
            "a half piece goes at start"
        );
        let found = pieces_in(&new).unwrap();
        assert_eq!(found.get(&0), Some(&(0, 0, 1)));
    }

    #[test]
    fn a_second_try_hands_over_the_same_files_and_a_given_up_share_takes_them_away() {
        let root = tempfile::tempdir().unwrap();
        let (share, chat) = (root.path().join("share"), root.path().join("chat"));
        std::fs::create_dir(&share).unwrap();
        std::fs::create_dir(&chat).unwrap();
        let files = vec![chat.join("a.jpg"), chat.join("b c.pdf")];
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        assert_eq!(handed(&share), None, "nothing handed yet");
        remember(&share, &files).unwrap();
        assert_eq!(
            handed(&share),
            Some(files.clone()),
            "the next try finds them"
        );
        assert_eq!(
            owed(root.path()),
            0,
            "a share put together owes no more disk"
        );
        forget(&share);
        assert!(!share.exists() && !files[0].exists() && !files[1].exists());
        // a share a try may have reached the chat with: its folder goes, its files stay
        std::fs::create_dir(&share).unwrap();
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        remember(&share, &files).unwrap();
        std::fs::write(share.join(TRIED), b"").unwrap();
        forget(&share);
        assert!(
            !share.exists() && files[0].exists() && files[1].exists(),
            "the files stay"
        );
        // one file gone by hand: the share is put together anew
        std::fs::create_dir(&share).unwrap();
        std::fs::remove_file(&files[1]).unwrap();
        remember(&share, &files).unwrap();
        assert_eq!(handed(&share), None);
    }
}
