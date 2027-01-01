//! The requests of the `ctrl` stream, each answered from the daemon's `Core` (or the store, for
//! reads the core has no call for). Errors keep the compat layer's meaning: `NotFound` is 404,
//! `Busy` and `Conflict` are 409, `Bad` is 400, `Internal` is 502.

use std::path::Path;

use femme_proto::rpc::{
    Err as WireErr, ErrCode, GoogleOp, IssueField, KeyOp, PromptHow, PushPlatform, PushRules, Req,
    Resp, MAX_BLOB_PUT, MAX_FS_WRITE,
};
use femme_proto::state::{Agent, Mode};
use femme_proto::{OpId, Sid};
use femme_store::{auth, items, sessions};

use super::{Ctx, BODY_MAX};
use crate::core::{Core, CoreError, CreateSession, PaneRef};
use crate::daemon::{core_err, Daemon};
use crate::headless::mcp::SignIn;
use crate::session::MAIN;

/// The most rows a transcript page returns, whatever the client asked for.
const PAGE_MAX: usize = 500;
/// The most conversations `Conversations` lists, whatever the client asked for.
const CONVERSATIONS_MAX: usize = 200;

// What `BlobPut` may carry must be storable (and `BlobGet` readable) whole.
const _: () = assert!(MAX_BLOB_PUT <= femme_store::items::BLOB_BYTES_MAX);

pub(crate) fn err(code: ErrCode, msg: impl Into<String>) -> WireErr {
    WireErr {
        code,
        msg: msg.into(),
    }
}

pub(crate) fn wire(e: CoreError) -> WireErr {
    let code = match &e {
        CoreError::NotFound => ErrCode::NotFound,
        CoreError::Busy => ErrCode::Busy,
        CoreError::Conflict(_) => ErrCode::Conflict,
        CoreError::Bad(_) => ErrCode::Bad,
        CoreError::Internal(_) => ErrCode::Internal,
    };
    err(code, e.to_string())
}

/// Whether running `req` twice would do something twice. Only those are remembered per op id: a
/// replayed `Subscribe` must subscribe the *new* connection, and a page is not worth a row. A
/// `BlobPut` is not remembered either: the same bytes are the same blob, and a recorded hash could
/// outlive the blob (retention sweeps what no item refers to), where running it again stores it.
/// Nor is a reveal of a secret (`apps::shows_a_value`): its answer is the value, which must not
/// sit in the `ops` table. Nor is a `BoardApi` GET: it reads, and its answer (the accounts and their emails, up to 1 MiB
/// each time the desktop polls) would sit in the `ops` table for a day for nothing. A POST or
/// DELETE is, so a retry gets what the first try got (a new key's secret is shown once, and a
/// second `POST /api/keys` would only say the name is taken). A `TaskOutput` reads too, every two
/// seconds while its panel is open: its 8 KiB answers are not kept. The MCP requests answer with what
/// is so now (a list, a fresh sign-in link): a retry asks again. Nor is anything of a meeting
/// ([`crate::meetings`]): what people said stays out of the table, and a meeting has its own id. Nor
/// is anything of the notes ([`crate::notes`]): the same, and each of their calls is safe to repeat. Nor is a
/// question of coding mode that is a POST for its length ([`crate::code::only_asks`]).
pub(crate) fn mutates(req: &Req) -> bool {
    if let Req::BoardApi { method, path, .. } = req {
        // The answer to a reveal is a secret's value: it is never kept, so a retry asks again.
        return !method.eq_ignore_ascii_case("GET")
            && !crate::apps::shows_a_value(path)
            // it holds for this connection alone
            && path != crate::here::API
            && !crate::meetings::is_ours(path)
            && !crate::notes::is_ours(path)
            && !crate::code::only_asks(path);
    }
    !matches!(
        req,
        Req::Subscribe { .. }
            | Req::Unsubscribe { .. }
            | Req::TranscriptPage { .. }
            | Req::BlobGet { .. }
            | Req::BlobPut { .. }
            | Req::FsList { .. }
            | Req::FsRead { .. }
            | Req::FsZip { .. }
            | Req::Folders { make: false, .. }
            | Req::Caps
            | Req::ServerInfo
            | Req::Commands
            | Req::Prs
            | Req::PrVideo { .. }
            | Req::PrAutoFix { on: None }
            | Req::TaskOutput { .. }
            | Req::McpStatus { .. }
            | Req::McpSignIn { .. }
            | Req::McpReconnect { .. }
            | Req::Conversations { .. }
            | Req::PiConversations { .. }
            | Req::GatewayModels
            | Req::FableHold { on: None }
            | Req::Keys(KeyOp::List)
            | Req::Google(
                GoogleOp::Status
                    | GoogleOp::SignInUrl { .. }
                    | GoogleOp::Mails { .. }
                    | GoogleOp::Mail { .. }
                    | GoogleOp::Events { .. }
            )
    )
}

/// The most a request may weigh on the wire: [`BODY_MAX`], and for a `BlobPut` the blob's own cap
/// besides (its name and framing take the `BODY_MAX` part). A meeting's audio and transcript have
/// caps of their own too, and so have a note and a file coding mode restores.
pub(crate) fn body_max(req: &Req) -> usize {
    match req {
        Req::BlobPut { .. } => MAX_BLOB_PUT + BODY_MAX,
        Req::FsWrite { .. } => MAX_FS_WRITE + BODY_MAX,
        Req::BoardApi { path, .. } => {
            let own = crate::meetings::body_max(path)
                .or(crate::notes::body_max(path))
                .or(crate::code::body_max(path));
            own.unwrap_or(0) + BODY_MAX
        }
        _ => BODY_MAX,
    }
}

fn mcp(r: Result<Vec<femme_proto::state::McpServer>, CoreError>) -> Result<Resp, WireErr> {
    r.map(|servers| Resp::Mcp { servers }).map_err(wire)
}

fn done(r: Result<(), CoreError>) -> Result<Resp, WireErr> {
    r.map(|()| Resp::Ok).map_err(wire)
}

/// Writes what `req` is a use of to the usage log ([`crate::usage`]), under the name of the
/// connection's device. Here and not where the request arrives: a retried op is answered from
/// the `ops` table and is one use, not two.
fn used(ctx: &Ctx, req: &Req) {
    let features = crate::usage::features(req);
    if features.is_empty() {
        return;
    }
    let who = if ctx.device == super::SSH {
        crate::usage::BOX.to_string()
    } else {
        let devices = ctx.daemon.store.read(auth::list_devices).ok();
        devices
            .and_then(|all| all.into_iter().find(|d| d.id == ctx.device))
            .map_or_else(|| "unknown".to_string(), |d| d.name)
    };
    let file = ctx.daemon.cfg.state_path(crate::usage::FILE);
    crate::usage::mark(&file, femme_store::now_ms(), &who, &features);
}

/// Runs `req`; `op` is its op id, which a prompt's stored message keeps so the desktop knows it.
pub(crate) async fn dispatch(ctx: &Ctx, op: OpId, req: Req) -> Result<Resp, WireErr> {
    used(ctx, &req);
    let d = &ctx.daemon;
    // on the socket of this machine it may be a chat that speaks
    let from_app = !ctx.device.is_nil();
    let _pasted = from_app.then(|| d.pasted.of(op, &req)).flatten();
    match req {
        Req::Subscribe { scope, after } => d
            .hub
            .subscribe(ctx.client, scope, after)
            .await
            .map(|_| Resp::Ok)
            .map_err(|e| err(ErrCode::NotFound, e.to_string())),
        Req::Unsubscribe { scope } => {
            d.hub.unsubscribe(ctx.client, scope);
            Ok(Resp::Ok)
        }
        Req::TranscriptPage {
            sid,
            before_seq,
            limit,
        } => page(d, sid, before_seq, limit).await,
        Req::BlobGet { hash } => {
            let store = d.store.clone();
            match tokio::task::spawn_blocking(move || store.get_blob(&hash)).await {
                Ok(Ok(Some(bytes))) => Ok(Resp::Blob(bytes)),
                Ok(Ok(None)) => Err(wire(CoreError::NotFound)),
                Ok(Err(e)) => Err(wire(core_err(e))),
                Err(e) => Err(err(ErrCode::Internal, format!("blob read: {e}"))),
            }
        }
        Req::SessionCreate {
            cwd,
            agent,
            mode,
            label,
            name,
            prompt,
            model,
            resume,
            fork,
            effort,
            parent,
        } => {
            create(
                ctx, op, cwd, agent, mode, label, name, prompt, model, resume, fork, effort, parent,
            )
            .await
        }
        Req::SessionClose { sid } => done(d.close_session(sid).await),
        Req::Prompt {
            sid,
            text,
            attachments,
            how,
        } => {
            // An enrolled app is the user's; on the socket of this machine a chat may speak too.
            if attachments.is_empty() && !ctx.device.is_nil() {
                if let Some(answered) = crate::org::word::answer(d, sid, &text, op).await {
                    if answered.is_ok() {
                        d.notifier.wrote(ctx.client, sid);
                    }
                    return done(answered);
                }
            }
            let pane = main_pane(d, sid)?;
            let sent = d
                .prompt_attached(&pane, &text, &attachments, how, Some(op))
                .await;
            if sent.is_ok() {
                crate::org::waiting::wrote(d, &text, sid);
                if !crate::org::waiting::from_chat(&text) {
                    d.notifier.wrote(ctx.client, sid);
                }
            }
            done(sent)
        }
        Req::Interrupt { sid } => done(d.interrupt(sid).await),
        Req::TakeBack { sid } => match d.take_back(sid).await {
            Ok(Some(text)) => Ok(Resp::TakenBack { text }),
            Ok(None) => Ok(Resp::Ok),
            Err(e) => Err(wire(e)),
        },
        Req::TaskStop { sid, task_id } => done(d.stop_task(sid, &task_id).await),
        Req::TaskOutput { sid, task_id } => match d.task_output(sid, &task_id).await {
            Ok((output, truncated)) => Ok(Resp::TaskOutput { output, truncated }),
            Err(e) => Err(wire(e)),
        },
        Req::McpStatus { sid } => mcp(d.mcp_servers(sid, None).await),
        Req::McpReconnect { sid, server } => mcp(d.mcp_servers(sid, Some(&server)).await),
        Req::McpRestart { sid } => done(d.mcp_restart(sid).await),
        Req::McpSignIn { sid, server } => match d.mcp_sign_in(sid, &server).await {
            Ok(SignIn::Url(url)) => Ok(Resp::McpSignIn {
                url: Some(url),
                command: None,
            }),
            Ok(SignIn::Command(command)) => Ok(Resp::McpSignIn {
                url: None,
                command: Some(command),
            }),
            Err(e) => Err(wire(e)),
        },
        Req::Conversations { limit } => conversations(d, limit, false).await,
        Req::PiConversations { limit } => conversations(d, limit, true).await,
        Req::GatewayModels => match crate::gateway::models(&d.cfg.home).await {
            Ok(models) => Ok(Resp::GatewayModels(models)),
            Err(e) => Err(err(ErrCode::Internal, e)),
        },
        Req::Background { sid, tool_use_id } => {
            done(d.background(sid, tool_use_id.as_deref()).await)
        }
        Req::AnswerQuestion {
            sid,
            request_id,
            answer,
        } => done(d.answer(sid, &request_id, answer).await),
        Req::Takeover { sid, to } => done(d.takeover(sid, to).await),
        Req::SetModel { sid, model } => done(d.set_model(sid, &model).await),
        Req::PaneOpen { sid } => d.open_pane(sid).await.map(Resp::Pane).map_err(wire),
        Req::PaneClose { pane } => done(d.close_pane(pane).await),
        Req::IssueCreate { repo, title, body } => {
            if !valid_repo(&repo) {
                return Err(err(ErrCode::Bad, REPO_RULE));
            }
            let (title, body) = (title.trim(), body.trim());
            if title.is_empty() {
                return Err(err(ErrCode::Bad, "repo and title are required"));
            }
            d.issue_create(&repo, title, body)
                .await
                .map(|i| Resp::Issue(i.id))
                .map_err(wire)
        }
        Req::IssuePatch {
            id,
            base_rev: _,
            fields,
        } => {
            let fields = fields
                .into_iter()
                .map(issue_field)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| err(ErrCode::Bad, e))?;
            // ponytail: every field is last-writer-wins and `base_rev` is not looked at: the
            // per-field 409 of `Tx::patch_issue` needs the revs the board edits against (M4).
            d.issue_patch(id, fields)
                .await
                .map(|i| Resp::Issue(i.id))
                .map_err(wire)
        }
        Req::IssueDelete { id } => done(d.issue_delete(id).await),
        Req::FsList { sid, path } => super::fs::list(d, sid, path).await,
        Req::FsRead { sid, path } => super::fs::read(d, sid, path).await,
        Req::FsWrite {
            sid,
            path,
            offset,
            total,
            data,
            replace,
            was,
        } => {
            let piece = super::fs::Piece {
                path,
                offset,
                total,
                data,
                replace,
                was,
            };
            super::fs::write(d, sid, piece).await
        }
        Req::FsZip { sid, path } => super::fs::zip(d, sid, path).await,
        Req::Folders { path, make } => super::fs::folders(d, path, make).await,
        Req::Upload { .. } => Err(unsupported("uploads arrive with M5")),
        Req::BlobPut { data, .. } => blob_put(d, data).await,
        Req::ServerInfo => Ok(server_info(d).await),
        Req::CyclePermission { sid } => done(d.cycle_permission(sid).await),
        Req::SessionLabel { sid, label } => done(d.update(sid, |s| s.label = label).map(drop)),
        Req::SessionOf { agent_sid } => d
            .store
            .read(|c| femme_store::sessions::list_sessions(c, true))
            .map_err(|e| wire(core_err(e)))?
            .into_iter()
            .filter(|s| s.agent_sid.as_deref() == Some(agent_sid.as_str()))
            // a closed chat that was resumed shares its conversation with the one open now
            .max_by_key(|s| (s.closed.is_none(), s.created))
            .map(|s| Resp::Session(s.id))
            .ok_or_else(|| wire(CoreError::NotFound)),
        Req::Show {
            sid,
            name,
            blob,
            caption,
        } => done(d.show(sid, &name, blob, &caption).await),
        Req::Commands => Ok(Resp::Commands {
            names: crate::headless::commands(d),
        }),
        // A client's report of a use of its own: `used` above wrote it, and it is answered here.
        // The board has no such route.
        Req::BoardApi { method, path, body } if crate::usage::is_report(&method, &path) => {
            let status = if crate::usage::reported(&body).is_some() {
                204
            } else {
                400
            };
            Ok(Resp::BoardApi {
                status,
                body: String::new(),
            })
        }
        // The newest model of each Claude family, for the apps' model menus: answered here, so
        // it needs no board and no token. Only this path: one below it goes on to the board's
        // allow-list, which refuses it.
        Req::BoardApi { method, path, .. }
            if path == "/api/models" && method.eq_ignore_ascii_case("GET") =>
        {
            Ok(Resp::BoardApi {
                status: 200,
                body: crate::models::claude_models_json(&d.cfg.state_dir).to_string(),
            })
        }
        // The router's own paths (ratings, suggestions): the board has no such routes either.
        Req::BoardApi { method, path, body } if crate::router::api::is_ours(&path) => {
            let (status, body) = crate::router::api::call(d, &method, &path, &body).await;
            Ok(Resp::BoardApi { status, body })
        }
        // The model providers' sign-ins, for the accounts card.
        Req::BoardApi { method, path, body } if crate::providers::is_ours(&path) => {
            let (status, body) =
                crate::providers::call(&d.cfg.home, &d.codex_accounts, &method, &path, &body).await;
            Ok(Resp::BoardApi { status, body })
        }
        // How the phone's pushes stand today.
        Req::BoardApi { method, path, .. }
            if path == crate::notify::API && method.eq_ignore_ascii_case("GET") =>
        {
            let body = d.notifier.day().await.to_string();
            Ok(Resp::BoardApi { status: 200, body })
        }
        // What the user has in front of them in this app.
        Req::BoardApi { path, body, .. } if path == crate::here::API => {
            let status = match serde_json::from_str(&body) {
                Ok(shows) => {
                    d.notifier.shows(ctx.client, shows);
                    200
                }
                Err(_) => 400,
            };
            let body = "{}".to_owned();
            Ok(Resp::BoardApi { status, body })
        }
        // Exposure's team board, asked with the key this machine keeps.
        Req::BoardApi { method, path, body } if crate::team::is_ours(&path) => {
            let (status, body) = crate::team::call(&d.cfg.home, &method, &path, &body).await;
            Ok(Resp::BoardApi { status, body })
        }
        // The recorded meetings: a piece transcribed, a whole one kept and given a chat.
        Req::BoardApi { method, path, body } if crate::meetings::is_ours(&path) => {
            let (status, body) =
                crate::meetings::call(&**d, owner(ctx), &method, &path, body).await;
            Ok(Resp::BoardApi { status, body })
        }
        // The org chart (`org/`).
        Req::BoardApi { method, path, body } if crate::org::is_ours(&path) => {
            let (status, body) = crate::org::call(d, &method, &path, &body).await;
            Ok(Resp::BoardApi { status, body })
        }
        // The user's notes (`notes/`).
        Req::BoardApi { method, path, body } if crate::notes::is_ours(&path) => {
            let (status, body) = crate::notes::call(d, &method, &path, &body).await;
            Ok(Resp::BoardApi { status, body })
        }
        // Coding mode: the repositories a chat works in (`code/`).
        Req::BoardApi { method, path, body } if crate::code::is_ours(&path) => {
            let gone = async {
                while d.hub.has_client(ctx.client) {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            };
            let (status, body) = crate::code::call(d, &method, &path, &body, gone).await;
            Ok(Resp::BoardApi { status, body })
        }
        // The user's apps, wherever they run (`apps/`).
        Req::BoardApi { method, path, body } if crate::apps::is_ours(&path) => {
            let (home, state) = (&d.cfg.home, &d.cfg.state_dir);
            // An enrolled desktop or phone is the user; the local socket is anything on the box.
            let who = if ctx.device.is_nil() || ctx.device == super::SSH {
                crate::apps::Who::Local("the daemon's socket".to_owned())
            } else {
                let devices = d.store.read(auth::list_devices).ok();
                let name = devices
                    .and_then(|all| all.into_iter().find(|dev| dev.id == ctx.device))
                    .map_or_else(|| "a device".to_owned(), |dev| dev.name);
                crate::apps::Who::Device(name)
            };
            let (status, body) =
                crate::apps::call_as(home, state, &who, &method, &path, &body).await;
            Ok(Resp::BoardApi { status, body })
        }
        Req::BoardApi { method, path, body } => {
            super::board::call(&d.cfg, &method, &path, body).await
        }
        Req::Caps => super::caps::caps(&d.cfg).await,
        Req::FableHold { on } => super::caps::fable_hold(&d.cfg, on).await,
        Req::Google(op) => crate::google::handle(&d.cfg.state_dir, op)
            .await
            .map(Resp::Google)
            .map_err(|m| err(ErrCode::Bad, m)),
        Req::Keys(op) => {
            let dir = d.cfg.state_dir.clone();
            tokio::task::spawn_blocking(move || crate::keys::apply(&dir, op))
                .await
                .map_err(|e| err(ErrCode::Internal, e.to_string()))?
                .map(Resp::Keys)
                .map_err(|m| err(ErrCode::Bad, m))
        }
        Req::SetCap {
            account,
            five_hour,
            weekly,
        } => super::caps::set_cap(&d.cfg, account, five_hour, weekly).await,
        Req::Prs => super::prs::list(d).await,
        Req::PrVideo { name } => super::prs::video(&d.cfg, &name).await,
        Req::PrMerge { number } => super::prs::merge(d, number).await,
        Req::PrFix { number } => super::prs::fix(d, owner(ctx), number).await,
        Req::Resend { sid, item_id } => done(d.resend(sid, &item_id).await),
        Req::PrAutoFix { on } => super::prs::set_auto_fix(&d.cfg, on).await,
        Req::PrClose { number } => super::prs::close(&d.cfg, number).await,
        Req::PushRegister {
            platform,
            token,
            rules,
        } => push_register(ctx, platform, token, rules),
        Req::PushUnregister { token } => {
            let device = ctx.device;
            d.store
                .write(|tx| tx.push_unregister(device, &token))
                .map_err(|e| wire(core_err(e)))?;
            d.notifier.reload();
            Ok(Resp::Ok)
        }
    }
}

/// Registers the calling device's phone for pushes: ntfy only until the APNs/FCM relay exists.
fn push_register(
    ctx: &Ctx,
    platform: PushPlatform,
    token: String,
    rules: PushRules,
) -> Result<Resp, WireErr> {
    if platform != PushPlatform::Ntfy {
        return Err(unsupported(
            "APNs and FCM pushes need a relay that does not exist yet: register an ntfy topic",
        ));
    }
    if ctx.device.is_nil() {
        let why = "pushes belong to a paired device, and this connection has none (ssh)";
        return Err(err(ErrCode::Bad, why));
    }
    // An ntfy topic: what ntfy.sh takes in a URL path.
    let topic_ok = !token.is_empty()
        && token.len() <= 64
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !topic_ok {
        return Err(err(
            ErrCode::Bad,
            "token: an ntfy topic, A-Z a-z 0-9 - _, up to 64 characters",
        ));
    }
    if rules.quiet.is_some_and(|(from, to)| from > 23 || to > 23) {
        return Err(err(ErrCode::Bad, "quiet: hours 0 to 23"));
    }
    let d = &ctx.daemon;
    d.store
        .write(|tx| tx.push_register(ctx.device, platform, &token, &rules))
        .map_err(|e| wire(core_err(e)))?;
    d.notifier.reload();
    Ok(Resp::Ok)
}

/// Stores an upload as a blob and answers its hash. The request's `name` is not kept: a `Prompt`
/// names its attachments itself, and the blob is its bytes.
async fn blob_put(d: &Daemon, data: Vec<u8>) -> Result<Resp, WireErr> {
    if data.len() > MAX_BLOB_PUT {
        let why = format!("a blob is at most {MAX_BLOB_PUT} bytes");
        return Err(err(ErrCode::Bad, why));
    }
    let store = d.store.clone();
    match tokio::task::spawn_blocking(move || store.write(|tx| tx.put_blob_bytes(&data))).await {
        Ok(Ok(hash)) => Ok(Resp::BlobHash(hash)),
        Ok(Err(e)) => Err(wire(core_err(e))),
        Err(e) => Err(err(ErrCode::Internal, format!("blob write: {e}"))),
    }
}

/// What this daemon is: its version, and the commit `server/deploy.sh` left in `<state>/deployed`.
async fn server_info(d: &Daemon) -> Resp {
    let deployed = tokio::fs::read_to_string(d.cfg.state_path("deployed"))
        .await
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Resp::ServerInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        deployed,
    }
}

fn unsupported(msg: &str) -> WireErr {
    err(ErrCode::Unsupported, msg)
}

// What the board's API checks before anything reaches the store or the scheduler, checked here the
// same way: a repo goes onto a `git`/`gh` command line, a name is what `/api/agents/<name>` finds
// a session by, and the board trims what it keeps.
// ponytail: copies of `compat::util`'s `valid_repo` and `valid_name` and of the label bound in
// `compat::terminals`, which are private to that module. Make them `pub(crate)` there and call
// them from here, so the two cannot drift.
const REPO_RULE: &str = "repo must look like owner/name";
const NAME_RULE: &str = "name: a-z, 0-9 and -, up to 32 characters";
/// 9999-12-31: a `resume_at` past it is a typo, and `* 1000` must not overflow.
const MAX_UNIX_SECS: i64 = 253_402_300_799;
/// The longest label a session keeps, in characters.
const LABEL_MAX: usize = 60;

fn valid_repo(s: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && !p.starts_with(['.', '-'])
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    matches!(s.split_once('/'), Some((o, n)) if ok(o) && ok(n))
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
}

/// One field of a patch as the board takes it: strings trimmed, an empty note or PR link clearing
/// it, the repo checked, `resume_at` inside the calendar, and no session link (the daemon owns it:
/// the board's `PATCHABLE` has no `session`; it does have `resume_at`, whatever its comment says).
fn issue_field(f: IssueField) -> Result<IssueField, String> {
    let trimmed = |s: String| s.trim().to_string();
    let optional = |s: Option<String>| s.map(trimmed).filter(|s| !s.is_empty());
    Ok(match f {
        IssueField::Repo(s) if valid_repo(&s) => IssueField::Repo(s),
        IssueField::Repo(_) => return Err(REPO_RULE.into()),
        IssueField::Title(s) => IssueField::Title(trimmed(s)),
        IssueField::Body(s) => IssueField::Body(trimmed(s)),
        IssueField::Note(s) => IssueField::Note(optional(s)),
        IssueField::PrUrl(s) => IssueField::PrUrl(optional(s)),
        IssueField::Status(s) => IssueField::Status(s),
        IssueField::Session(_) => return Err("session: the daemon links sessions itself".into()),
        IssueField::ResumeAt(Some(ms)) if !(0..=MAX_UNIX_SECS * 1000).contains(&ms) => {
            return Err("resume_at must be a time between 1970 and the year 9999".into())
        }
        IssueField::ResumeAt(t) => IssueField::ResumeAt(t),
    })
}

/// The pane a prompt goes to: the session's main one, named the way the compat layer names it.
fn main_pane(d: &Daemon, sid: Sid) -> Result<PaneRef, WireErr> {
    let s = d.session(sid).map_err(wire)?;
    Ok(PaneRef {
        machine: s.name.is_some().then(|| "instinct".to_string()),
        handle: s.handle,
        no: MAIN,
    })
}

#[allow(clippy::too_many_arguments)] // the request's own fields, one each
/// Who a session a client asks for belongs to: its device, `device:ssh` over ssh.
fn owner(ctx: &Ctx) -> String {
    if ctx.device.is_nil() {
        "device:ssh".to_string()
    } else {
        format!("device:{}", ctx.device)
    }
}

/// Whether a session of `agent` may take a conversation to go on with: Claude, pi, Antigravity,
/// opencode and Qwen Code resume theirs, and Codex takes one only as a fork (its `thread/fork`).
fn may_resume(agent: Agent, fork: bool) -> bool {
    match agent {
        Agent::Claude | Agent::Pi | Agent::Antigravity | Agent::Opencode | Agent::Qwen => true,
        Agent::Codex => fork,
        Agent::Shell => false,
    }
}

#[allow(clippy::too_many_arguments)] // one per field of the request
async fn create(
    ctx: &Ctx,
    op: OpId,
    cwd: String,
    agent: Agent,
    mode: Mode,
    label: Option<String>,
    name: Option<String>,
    prompt: Option<String>,
    model: Option<String>,
    resume: Option<String>,
    fork: bool,
    effort: Option<String>,
    parent: Option<Sid>,
) -> Result<Resp, WireErr> {
    let d = &ctx.daemon;
    let resume = resume
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty());
    if resume.is_some() && (!may_resume(agent, fork) || mode != Mode::Headless) {
        let why = "only a headless Claude, pi, Antigravity or opencode session resumes a \
            conversation, and a Codex one only as a fork";
        return Err(err(ErrCode::Bad, why));
    }
    if fork && resume.is_none() {
        return Err(err(ErrCode::Bad, "a fork needs the conversation to copy"));
    }
    // A name is for an agent: `/api/agents/<name>` finds the session by it and types into it.
    match &name {
        Some(_) if agent == Agent::Shell => {
            let why = "a shell has no name: names are for agents";
            return Err(err(ErrCode::Bad, why));
        }
        Some(n) if !valid_name(n) => return Err(err(ErrCode::Bad, NAME_RULE)),
        _ => {}
    }
    let label = label
        .map(|l| l.trim().chars().take(LABEL_MAX).collect::<String>())
        .filter(|l| !l.is_empty());
    // a new Claude chat with no model named starts on the newest Opus (at medium effort,
    // `spawn_process`); a resumed conversation (a fork too) goes on with what it last ran on
    // (`open_session`)
    let model = match model {
        None if agent == Agent::Claude && resume.is_none() => {
            Some(crate::models::claude_latest_in(&d.cfg.state_dir, "opus"))
        }
        m => m,
    };
    let cwd = match cwd.trim() {
        "" => d.cfg.home.display().to_string(),
        c => c.to_string(),
    };
    // A relative folder would be one of the daemon's own working directory, wherever that is.
    if !Path::new(&cwd).is_absolute() {
        return Err(err(ErrCode::Bad, format!("{cwd}: not an absolute path")));
    }
    // ponytail: any existing folder, where the board's terminals stay under home: an enrolled
    // device is as trusted as an ssh login, and a shell session is a shell. Confine it here if
    // that ever stops being true.
    if !tokio::fs::metadata(&cwd).await.is_ok_and(|m| m.is_dir()) {
        return Err(err(ErrCode::Bad, format!("{cwd}: not a folder")));
    }
    let owner = owner(ctx);
    let info = d
        .create_session(CreateSession {
            effort,
            parent,
            cwd,
            agent,
            mode,
            label,
            name,
            owner,
            model: model.filter(|m| !m.trim().is_empty()),
            resume,
            fork,
        })
        .await
        .map_err(wire)?;
    if let Some(text) = prompt.filter(|t| !t.is_empty()) {
        let pane = PaneRef {
            machine: info.machine.clone(),
            handle: info.handle.clone(),
            no: MAIN,
        };
        // under the request's id, as any message of a client: one without is FEMME's own
        let how = PromptHow::Queue;
        if let Err(e) = d.prompt_attached(&pane, &text, &[], how, Some(op)).await {
            // The session exists (the desktop sees it in its subscription): say so, with the
            // reason. Always `Conflict`, whatever the reason was: it is remembered with the op, so
            // a retry is told the same instead of making a second session (`Busy` and `Internal`
            // are not remembered, and a prompt that goes wrong is often one of them).
            let why = format!(
                "session {} was created but its prompt was not delivered: {e}",
                info.sid
            );
            return Err(err(ErrCode::Conflict, why));
        }
    }
    Ok(Resp::Session(info.sid))
}

/// `Conversations` (`pi`: `PiConversations`): Claude Code's own conversations on this machine
/// (or pi's sessions) that no open session holds (a chat that has one is in the list of sessions
/// already). A closed chat's conversation goes by the name that chat had: a headless chat's
/// transcript holds no title, FEMME named it.
async fn conversations(d: &Daemon, limit: u16, pi: bool) -> Result<Resp, WireErr> {
    let limit = usize::from(limit).clamp(1, CONVERSATIONS_MAX);
    let store = d.store.clone();
    let home = d.cfg.home.clone();
    tokio::task::spawn_blocking(move || {
        let rows = store.read(|c| sessions::list_sessions(c, true))?;
        let of = |s: &femme_proto::state::Session| s.agent_sid.clone();
        let held = rows.iter().filter(|s| s.closed.is_none()).filter_map(of);
        let held = held.collect();
        let mut out = if pi {
            crate::headless::pi_convs::list(&home, &held, limit)
        } else {
            crate::headless::convs::list(&home, &held, limit)
        };
        for c in &mut out {
            let named = rows
                .iter()
                .filter(|s| s.agent_sid.as_deref() == Some(c.uuid.as_str()))
                .filter(|s| s.label.as_deref().is_some_and(|l| !l.trim().is_empty()))
                .max_by_key(|s| s.created);
            if let Some(label) = named.and_then(|s| s.label.as_deref()) {
                c.title = label.trim().to_owned();
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| err(ErrCode::Internal, e.to_string()))?
    .map(if pi {
        Resp::PiConversations
    } else {
        Resp::Conversations
    })
    .map_err(|e: femme_store::Error| wire(core_err(e)))
}

/// A page of a session's transcript, newest first. `before_seq` 0 (or `u64::MAX`) is "from the end".
async fn page(d: &Daemon, sid: Sid, before_seq: u64, limit: u16) -> Result<Resp, WireErr> {
    let limit = usize::from(limit).clamp(1, PAGE_MAX);
    let before = Some(before_seq).filter(|&b| b != 0);
    let store = d.store.clone();
    let read = tokio::task::spawn_blocking(move || {
        store.read(|c| {
            if sessions::get_session(c, sid)?.is_none() {
                return Err(femme_store::Error::NotFound);
            }
            // One more than asked for says whether another page exists.
            items::page_items(c, sid, before, limit + 1)
        })
    })
    .await;
    let mut items = match read {
        Ok(Ok(items)) => items,
        Ok(Err(e)) => return Err(wire(core_err(e))),
        Err(e) => return Err(err(ErrCode::Internal, format!("transcript read: {e}"))),
    };
    let more = items.len() > limit;
    items.truncate(limit);
    let next_before = items.last().map(|i| i.seq).filter(|_| more);
    Ok(Resp::Page { items, next_before })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_to_a_reveal_is_never_kept_for_a_retry() {
        let post = |path: &str| Req::BoardApi {
            method: "POST".to_owned(),
            path: path.to_owned(),
            body: String::new(),
        };
        let kept = |path: &str| mutates(&post(path));
        assert!(!kept("/api/apps/shop/env/TOKEN/reveal"));
        assert!(!kept("/api/apps/vault/GROQ_KEY/reveal"));
        assert!(!kept("/api/apps/vault/GROQ_KEY/reveal?x=1"));
        // Every other change is: a retry gets what the first try got.
        assert!(kept("/api/apps/shop/action") && kept("/api/apps/shop/env/TOKEN/flag"));
        assert!(kept("/api/tasks/reveal"));
    }

    #[test]
    fn a_meeting_or_a_note_may_be_big_and_nothing_of_it_is_kept_for_a_retry() {
        let post = |path: &str| Req::BoardApi {
            method: "POST".to_owned(),
            path: path.to_owned(),
            body: String::new(),
        };
        let notes = "/api/notes/01KD0000/restore?x=1";
        for path in ["/api/meetings", "/api/meetings/stt", "/api/notes", notes] {
            assert!(!mutates(&post(path)), "{path}");
            assert!(body_max(&post(path)) > BODY_MAX, "{path}");
        }
        assert!(mutates(&post("/api/meetingsx")) && mutates(&post("/api/notesx")));
        assert_eq!(body_max(&post("/api/keys")), BODY_MAX);
    }

    #[test]
    fn a_file_put_back_may_be_big_and_a_retry_gets_what_the_first_try_got() {
        let call = |method: &str, path: &str| Req::BoardApi {
            method: method.to_owned(),
            path: path.to_owned(),
            body: String::new(),
        };
        let restore = call("POST", "/api/code/restore");
        // run again it would only say that the file changed: the first try changed it
        assert!(mutates(&restore));
        let names = call("POST", "/api/code/names");
        assert!(!mutates(&names), "words of messages are not kept");
        assert!(body_max(&restore) >= BODY_MAX + 2 * (2 << 20));
        assert_eq!(crate::usage::features(&restore), ["code: restore"]);
        for path in ["/api/code/watch?root=x", "/api/code/repos?sid=x"] {
            let read = call("GET", path);
            assert!(!mutates(&read) && body_max(&read) == BODY_MAX, "{path}");
            assert!(crate::usage::features(&read).is_empty(), "{path}");
        }
        assert_eq!(body_max(&call("POST", "/api/codex")), BODY_MAX);
    }

    #[test]
    fn a_codex_chat_takes_a_conversation_only_as_a_fork() {
        assert!(may_resume(Agent::Codex, true));
        assert!(!may_resume(Agent::Codex, false));
        for agent in [
            Agent::Claude,
            Agent::Pi,
            Agent::Antigravity,
            Agent::Opencode,
        ] {
            assert!(may_resume(agent, false), "{agent:?}");
        }
        assert!(!may_resume(Agent::Shell, true));
    }
}
