//! `POST /api/share`: the phone's share sheet (iOS's "Share > FEMME") sends photos, files, a link
//! or words into a chat while the app itself is closed. The phone's share extension hands one
//! request to the system's background upload, so this is plain HTTP, not the `/femme/ws`
//! connection.
//!
//! The request:
//!
//! ```text
//! POST /api/share
//! Authorization: Bearer <the device's token>         (the one `/femme/ws` takes)
//! X-Femme-Share: <base64url JSON, no padding>         {"v":1,"id":"<ULID>","sid":"<chat>",
//!                                                      "text":"..","files":[{"name":"a.jpg","size":123}]}
//! Content-Length: <the files' sizes added up>
//! <the files' bytes, one after another, in the order of "files">
//! ```
//!
//! Everything is checked from the head before a byte of the body is read: the token (same lookup
//! and revoking as `/femme/ws`), the description, the limits, the chat, the free disk. The body is
//! then written in pieces to `<state>/share-tmp/<id>/` (never held whole), the files are moved
//! into the chat's uploads folder under cleaned names (`uploads::file_name`), and the text with
//! one `Attached:` line per file goes to the chat as a message from the app does. A half upload
//! leaves nothing: its folder goes when the request ends, and what a crash left goes at start.
//!
//! Answers (JSON): `200 {"ok":true,"id":..,"dup":false}`; `dup:true` when that id was taken
//! before (for 24 h, also over a restart: the `ops` table the app's requests use); 400 a bad
//! description, 401 no or a revoked token, 403 not a chat of this box, 409 the same id is being
//! received right now, 413 over a limit, 429 too many at once, 507 the box's disk is short. No
//! token, text or file name goes to a log: only the id's outcome and the sizes.
//!
//! Every enrolled device is the owner's (`femmed pair`), so it may write to any of the owner's
//! chats, as the app may. This route reads nothing out: no list, no transcript.

use std::collections::HashSet;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use femme_proto::rpc::PromptHow;
use femme_proto::state::Agent;
use femme_proto::{DeviceId, OpId, Sid};
use femme_store::{auth, sha256};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;

use super::WsGate;
use crate::core::PaneRef;
use crate::daemon::{now_ms, Daemon};
use crate::session::MAIN;

/// The route.
pub const PATH: &str = "/api/share";
/// The header that describes the share.
pub const HEADER: &str = "x-femme-share";
/// Most files one share carries: what a prompt may carry.
pub const FILES_MAX: usize = crate::uploads::ATTACHMENTS_MAX;
/// Most bytes one share carries, all files together (Caddy's cap for this route is a little more).
pub const BYTES_MAX: u64 = 560 << 20;
/// Longest text, in bytes.
pub const TEXT_MAX: usize = 32 << 10;
/// The longest the description header may be (base64 of the JSON).
const HEADER_MAX: usize = 64 << 10;
/// Shares received at the same time, the whole box.
const AT_ONCE: usize = 2;
/// Free disk that must stay after the share is written.
const KEEP_FREE: u64 = 20 << 30;
/// How long the body may pause before the share is dropped.
const IDLE: Duration = Duration::from_secs(120);
/// How long one share may take in all.
const WHOLE: Duration = Duration::from_secs(3 * 3600);
/// The answer when the box cannot write a share's files: a retry may work.
const WRITE: (StatusCode, &str) = (
    StatusCode::INTERNAL_SERVER_ERROR,
    "the box cannot write the files",
);
/// What an id taken before is bound to in the `ops` table after its digest.
const DONE: &[u8] = b"shared";

/// What every share request shares.
pub struct Shares {
    gate: Arc<WsGate>,
    /// `(device, id)` being received now.
    busy: Mutex<HashSet<(DeviceId, OpId)>>,
    /// Shares received at the same time.
    slots: Arc<tokio::sync::Semaphore>,
}

impl Shares {
    /// The route's state; clears what interrupted shares left before this start.
    pub fn new(gate: Arc<WsGate>) -> Arc<Shares> {
        if let Some(d) = gate.front().and_then(|f| f.daemon.upgrade()) {
            sweep(&d);
        }
        Arc::new(Shares {
            gate,
            busy: Mutex::default(),
            slots: Arc::new(tokio::sync::Semaphore::new(AT_ONCE)),
        })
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMeta {
    name: String,
    size: u64,
}

fn no(code: StatusCode, why: &str) -> Response {
    (code, axum::Json(json!({ "ok": false, "error": why }))).into_response()
}

fn yes(id: OpId, dup: bool) -> Response {
    let body = json!({ "ok": true, "id": id.to_string(), "dup": dup });
    (StatusCode::OK, axum::Json(body)).into_response()
}

/// What an id is bound to: the chat, the text and the files' names and sizes. Another share under
/// the same id is refused.
fn digest(m: &Meta) -> [u8; 32] {
    let mut s = format!("femme-share/1\0{}\0{}\0", m.sid, m.text).into_bytes();
    for f in &m.files {
        s.extend_from_slice(format!("{}\0{}\0", f.name, f.size).as_bytes());
    }
    sha256(&s)
}

/// The description, checked. `Err` is the answer's code and words.
fn meta(headers: &HeaderMap) -> Result<(Meta, u64), (StatusCode, &'static str)> {
    let bad = |why: &'static str| Err((StatusCode::BAD_REQUEST, why));
    let Some(raw) = headers.get(HEADER).map(|v| v.as_bytes()) else {
        return bad("no X-Femme-Share header");
    };
    if raw.len() > HEADER_MAX {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "the text is too long"));
    }
    let Ok(json) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw) else {
        return bad("X-Femme-Share is not base64url");
    };
    let Ok(m) = serde_json::from_slice::<Meta>(&json) else {
        return bad("X-Femme-Share does not describe a share");
    };
    if m.v != 1 {
        return bad("unknown share version");
    }
    if m.id.is_nil() || m.sid.is_nil() {
        return bad("a share needs an id and a chat");
    }
    if m.text.trim().is_empty() && m.files.is_empty() {
        return bad("nothing to share");
    }
    if m.text.len() > TEXT_MAX {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "the text is too long"));
    }
    if m.files.len() > FILES_MAX {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "too many files"));
    }
    let mut total = 0u64;
    for f in &m.files {
        if f.name.len() > 1024 {
            return bad("a file name is too long");
        }
        total = total.saturating_add(f.size);
    }
    if total > BYTES_MAX {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "too big"));
    }
    let length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    // An empty body may come without a length.
    if length != Some(total) && !(length.is_none() && total == 0) {
        return bad("Content-Length must be the files' sizes added up");
    }
    Ok((m, total))
}

/// Free bytes on the filesystem that holds `dir`.
fn free_bytes(dir: &Path) -> io::Result<u64> {
    let st = rustix::fs::statvfs(dir).map_err(io::Error::from)?;
    Ok(st.f_bavail.saturating_mul(st.f_frsize))
}

/// Where shares are written while they arrive.
fn tmp_root(d: &Daemon) -> PathBuf {
    d.cfg.state_path("share-tmp")
}

/// Drops what an interrupted share left (a crash, a restart mid-upload). Run once at start.
fn sweep(d: &Daemon) {
    let root = tmp_root(d);
    match std::fs::remove_dir_all(&root) {
        Ok(()) => tracing::info!("share: cleared half uploads from before the start"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!(%e, "share: cannot clear the half-upload folder"),
    }
}

/// A share's folder in `share-tmp` and its place in `busy`, both given back when it ends however
/// it ends.
struct Claim {
    shares: Arc<Shares>,
    key: (DeviceId, OpId),
    dir: PathBuf,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        self.shares
            .busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// Whether `id` was taken before: `Some(answer)` when it was (or belongs to another share).
fn taken(d: &Daemon, device: DeviceId, id: OpId, bound: &[u8; 32]) -> Option<Response> {
    match d.store.read(|c| auth::op_lookup(c, device, id)) {
        Ok(Some(row)) => Some(match row.split_at_checked(32) {
            Some((b, DONE)) if b == bound => yes(id, true),
            _ => no(StatusCode::BAD_REQUEST, "that id belongs to another share"),
        }),
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(%e, "share: op lookup failed");
            Some(no(StatusCode::SERVICE_UNAVAILABLE, "try again"))
        }
    }
}

/// The route's handler.
pub async fn receive(
    State(shares): State<Arc<Shares>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // Who, from the head alone.
    let (front, device) = match super::ws::device(&shares.gate, &headers, &Default::default()) {
        Ok(found) => found,
        Err((code, why)) => return no(code, why),
    };
    let Some(d) = front.daemon.upgrade() else {
        return no(StatusCode::SERVICE_UNAVAILABLE, "the daemon is stopping");
    };
    let (m, total) = match meta(&headers) {
        Ok(found) => found,
        Err((code, why)) => return no(code, why),
    };
    let id = m.id;
    let bound = digest(&m);
    if let Some(answer) = taken(&d, device, id, &bound) {
        return answer;
    }
    // The chat: one of this box's, open, with an agent to take a message.
    let session = match d.session(m.sid) {
        Ok(s) if s.closed.is_none() && s.agent != Agent::Shell => s,
        Ok(_) => return no(StatusCode::FORBIDDEN, "that chat takes no messages"),
        Err(_) => return no(StatusCode::FORBIDDEN, "not a chat you can write to"),
    };
    let pane = PaneRef {
        machine: session.name.is_some().then(|| "instinct".to_string()),
        handle: session.handle,
        no: MAIN,
    };
    let Ok(slot) = shares.slots.clone().try_acquire_owned() else {
        return no(
            StatusCode::TOO_MANY_REQUESTS,
            "another share is being received",
        );
    };
    if !shares
        .busy
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((device, id))
    {
        return no(StatusCode::CONFLICT, "this share is being received");
    }
    let claim = Claim {
        shares: shares.clone(),
        key: (device, id),
        dir: tmp_root(&d).join(id.to_string()),
    };
    // A share that finished between the look above and the claim.
    if let Some(answer) = taken(&d, device, id, &bound) {
        return answer;
    }
    if let Err(e) = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&claim.dir)
    {
        tracing::warn!(%e, "share: cannot make its folder");
        return no(StatusCode::INTERNAL_SERVER_ERROR, "not received, try again");
    }
    match free_bytes(&claim.dir) {
        Ok(free) if free >= total.saturating_add(KEEP_FREE) => {}
        Ok(_) => return no(StatusCode::INSUFFICIENT_STORAGE, "the box's disk is full"),
        Err(e) => {
            tracing::warn!(%e, "share: cannot read the free disk");
            return no(StatusCode::INSUFFICIENT_STORAGE, "the box's disk is full");
        }
    }
    // The body, in pieces, to one file per entry. A connection that breaks here drops the claim,
    // and its folder with it.
    let started = Instant::now();
    let parts = match write_parts(&claim.dir, &m.files, body, started).await {
        Ok(parts) => parts,
        Err((code, why)) => {
            tracing::info!(%id, "share: not received ({why})");
            return no(code, why);
        }
    };
    // A phone revoked while it uploaded delivers nothing.
    if let Err((code, why)) = super::ws::device(&shares.gate, &headers, &Default::default()) {
        return no(code, why);
    }
    // The body is in: the rest runs to its end on its own, so a connection that breaks now does not
    // stop it half way (a retry then finds it busy, and after it the recorded answer).
    let job = Delivery {
        d,
        device,
        pane,
        m,
        bound,
        total,
        parts,
        started,
        _claim: claim,
        _slot: slot,
    };
    match tokio::spawn(job.run()).await {
        Ok(answer) => answer,
        Err(e) => {
            tracing::warn!(%id, %e, "share: delivery failed");
            no(StatusCode::INTERNAL_SERVER_ERROR, "not received, try again")
        }
    }
}

/// A share whose body is in: what is left to do, with the claim and the slot held to its end.
struct Delivery {
    d: Arc<Daemon>,
    device: DeviceId,
    pane: PaneRef,
    m: Meta,
    bound: [u8; 32],
    total: u64,
    parts: Vec<PathBuf>,
    started: Instant,
    _claim: Claim,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

impl Delivery {
    async fn run(self) -> Response {
        let (d, m, id) = (&self.d, &self.m, self.m.id);
        // Into the chat's uploads folder, under cleaned names.
        let dir = d.cfg.state_path("uploads").join(m.sid.to_string());
        let names: Vec<String> = m.files.iter().map(|f| f.name.clone()).collect();
        let parts = self.parts.clone();
        let moved = tokio::task::spawn_blocking(move || {
            let dir = std::path::absolute(&dir)?;
            let mut paths = Vec::with_capacity(parts.len());
            for (part, name) in parts.iter().zip(&names) {
                match crate::uploads::adopt(&dir, &crate::uploads::file_name(name), part) {
                    Ok(path) => paths.push(path),
                    Err(e) => {
                        remove(&paths);
                        return Err(e);
                    }
                }
            }
            Ok(paths)
        })
        .await;
        let paths = match moved {
            Ok(Ok(paths)) => paths,
            Ok(Err(e)) => {
                tracing::warn!(%e, "share: cannot move the files into the chat's folder");
                return no(StatusCode::INTERNAL_SERVER_ERROR, "not received, try again");
            }
            Err(e) => {
                tracing::warn!(%e, "share: moving the files failed");
                return no(StatusCode::INTERNAL_SERVER_ERROR, "not received, try again");
            }
        };
        let text = match paths.is_empty() {
            true => m.text.trim_end().to_owned(),
            false => crate::uploads::with_lines(&m.text, &paths),
        };
        if let Err(e) = d
            .pane_prompt_after(&self.pane, &text, PromptHow::Queue, Some(id), None)
            .await
        {
            use crate::core::CoreError;
            // Where the agent was handed nothing, the files go again: a retry must not pile up
            // copies. Other failures may have half delivered: the files stay, as for a prompt.
            let handed_nothing = matches!(
                e,
                CoreError::NotFound | CoreError::Bad(_) | CoreError::Busy | CoreError::Conflict(_)
            );
            if handed_nothing {
                remove(&paths);
            }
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
            tracing::info!(%id, kind, "share: the chat did not take it");
            return no(code, why);
        }
        crate::org::waiting::wrote(d, &m.text, m.sid);
        d.notifier.answered(m.sid);
        let row = [&self.bound[..], DONE].concat();
        if let Err(e) = d
            .store
            .write(|tx| tx.op_record(self.device, id, &row, now_ms()))
        {
            tracing::warn!(%e, "share: delivered but not recorded");
        }
        let (files, bytes) = (m.files.len(), self.total);
        let secs = self.started.elapsed().as_secs();
        tracing::info!(%id, files, bytes, secs, "share: delivered");
        yes(id, false)
    }
}

/// Removes files a share put in a chat's folder.
fn remove(paths: &[PathBuf]) {
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
}

/// Writes `body` to one file per entry of `files` in `dir` (`0`, `1`, ..), each exactly its size.
/// `Err` says why in words that name no file: 400 for the phone's body, 500 for the box's disk.
async fn write_parts(
    dir: &Path,
    files: &[FileMeta],
    body: Body,
    started: Instant,
) -> Result<Vec<PathBuf>, (StatusCode, &'static str)> {
    let mut stream = body.into_data_stream();
    let mut parts = Vec::with_capacity(files.len());
    let mut pending: bytes::Bytes = bytes::Bytes::new();
    for (n, f) in files.iter().enumerate() {
        let path = dir.join(n.to_string());
        let mut out = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .await
            .map_err(|_| WRITE)?;
        let mut left = f.size;
        while left > 0 {
            if pending.is_empty() {
                let wait = IDLE.min(WHOLE.saturating_sub(started.elapsed()));
                pending = match tokio::time::timeout(wait, stream.next()).await {
                    Err(_) => return Err((StatusCode::BAD_REQUEST, "the upload stalled")),
                    Ok(None) => return Err((StatusCode::BAD_REQUEST, "the upload ended early")),
                    Ok(Some(Err(_))) => {
                        return Err((StatusCode::BAD_REQUEST, "the upload broke off"))
                    }
                    Ok(Some(Ok(chunk))) => chunk,
                };
                continue;
            }
            let take = (left.min(pending.len() as u64)) as usize;
            let chunk = pending.split_to(take);
            out.write_all(&chunk).await.map_err(|_| WRITE)?;
            left -= take as u64;
        }
        out.flush().await.map_err(|_| WRITE)?;
        out.sync_all().await.map_err(|_| WRITE)?;
        parts.push(path);
    }
    // Nothing may follow the last file.
    if !pending.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "more bytes than the files' sizes"));
    }
    loop {
        match tokio::time::timeout(IDLE, stream.next()).await {
            Ok(None) => return Ok(parts),
            Ok(Some(Ok(c))) if c.is_empty() => {}
            _ => return Err((StatusCode::BAD_REQUEST, "more bytes than the files' sizes")),
        }
    }
}
