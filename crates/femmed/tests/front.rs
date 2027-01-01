//! The desktop's front of `femmed`, with the desktop's side written out in the tests: a real QUIC
//! endpoint on loopback (and the unix socket behind `femmed proxy`), a device enrolled by its key,
//! and terminals relayed to a real `femme-holder`. Needs the `femme-holder` binary (`common` builds
//! it when it is missing).

mod common;

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};
use std::time::Duration;

use common::Box_;
use femme_proto::rpc::{
    Attachment, Cursors, Err as WireErr, ErrCode, FsEntry, IssueField, PromptHow, Req, Resp, Scope,
    StreamKind, C2S, MAX_BLOB_PUT, S2C,
};
use femme_proto::state::{
    Agent, Entity, Item, ItemKind, ItemStatus, Mode, PaneKind, Row, SessionStatus,
};
use femme_proto::term::{Key, KeyCode, Mods, TermDown, TermUp};
use femme_proto::{Id, OpId, PaneId, Sid, PROTO_VERSION};
use femme_store::{auth, items, sessions};
use femme_term::client::RowCache;
use femme_transport::{
    command_connect, connect, mux_client, Conn, DeviceIdentity, Error, Rx, ServerIdentity, Tx,
};
use femmed::config::Config;
use femmed::core::{Core, CreateSession};
use femmed::daemon::Daemon;
use femmed::front::{serve_front_with, FrontHandle, Waits};
use tokio::sync::RwLock;

/// The longest any one wait on the daemon may take.
const WAIT: Duration = Duration::from_secs(20);
/// This desktop process, as terminals know it across reconnects.
const INSTANCE: u128 = 0xFE33E;

async fn within<T>(what: &str, f: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, f)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// Every test holds a read lock; the latency test takes the write lock, so it runs with the other
/// tests of this file (and their holders and shells) stopped, not competing for the CPU.
static QUIET: RwLock<()> = RwLock::const_new(());

/// Shell sessions run `$SHELL`: pin one that does not ask a new user questions in an empty home.
fn pin_shell() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| std::env::set_var("SHELL", "/bin/sh"));
}

/// A daemon in a box with its front on loopback.
struct Rig {
    // Field order is drop order: the front and daemon go before the box that holds their files.
    /// `None` only inside `restart_front`, between the old front going and the new one coming.
    front: Option<FrontHandle>,
    d: Arc<Daemon>,
    _stop: tokio::sync::oneshot::Sender<()>,
    b: Box_,
    _quiet: Box<dyn Send>,
}

async fn rig() -> Rig {
    Rig::new(false, Waits::default()).await
}

impl Rig {
    async fn new(alone: bool, waits: Waits) -> Rig {
        Rig::with_config(alone, waits, |_| {}).await
    }

    /// [`Rig::new`] with `tweak` applied to the daemon's config first.
    async fn with_config(alone: bool, waits: Waits, tweak: impl FnOnce(&mut Config)) -> Rig {
        pin_shell();
        let quiet: Box<dyn Send> = if alone {
            Box::new(QUIET.write().await)
        } else {
            Box::new(QUIET.read().await)
        };
        let b = Box_::new();
        let (d, stop) = b.start_with(None, tweak).await;
        let front = serve_front_with(d.clone(), SocketAddr::from(([127, 0, 0, 1], 0)), waits)
            .await
            .expect("the front starts");
        Rig {
            front: Some(front),
            d,
            _stop: stop,
            b,
            _quiet: quiet,
        }
    }

    fn home(&self) -> PathBuf {
        self.b.home()
    }

    /// A device, enrolled the way `femmed enroll` does it.
    fn enroll(&self, name: &str) -> DeviceIdentity {
        let dev = DeviceIdentity::generate(name);
        let spki = dev.spki_sha256().expect("a generated certificate parses");
        self.d
            .store
            .write(|tx| tx.enroll_device(name, &spki, 1_000))
            .expect("enrolls");
        dev
    }

    async fn connect(&self, dev: &DeviceIdentity) -> Result<Arc<dyn Conn>, Error> {
        connect(self.front().quic_addr(), self.front().fingerprint(), dev).await
    }

    fn front(&self) -> &FrontHandle {
        self.front.as_ref().expect("the front is up")
    }

    /// The front stopped and started again on the same daemon, as a restart of the service would
    /// (less the daemon's own state): the old one's connections, socket and port go first.
    async fn restart_front(&mut self) {
        drop(self.front.take());
        let quic = SocketAddr::from(([127, 0, 0, 1], 0));
        let front = serve_front_with(self.d.clone(), quic, Waits::default()).await;
        self.front = Some(front.expect("the front starts again"));
    }

    /// A connection of `dev`, past `Hello`.
    async fn desktop(&self, dev: &DeviceIdentity, cursors: Cursors) -> Desktop {
        let conn = within("the connection", self.connect(dev))
            .await
            .expect("an enrolled device connects");
        Desktop::hello(conn, cursors).await
    }

    /// A shell session made through the core, outside any connection.
    async fn shell(&self) -> femmed::core::SessionInfo {
        self.d
            .create_session(CreateSession {
                effort: None,
                parent: None,
                cwd: self.home().display().to_string(),
                agent: Agent::Shell,
                mode: Mode::Tui,
                label: None,
                name: None,
                owner: "board".into(),
                model: None,
                resume: None,
                fork: false,
            })
            .await
            .expect("a shell opens")
    }
}

fn shell_req(home: &Path) -> Req {
    Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: home.display().to_string(),
        agent: Agent::Shell,
        mode: Mode::Tui,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    }
}

/// The desktop's end of one connection: the `ctrl` stream (past `Hello`) and the `events` stream
/// the daemon opened.
struct Desktop {
    conn: Arc<dyn Conn>,
    tx: Tx,
    rx: Rx,
    events: Rx,
    epoch: u64,
    _events_tx: Tx,
}

impl Desktop {
    async fn hello(conn: Arc<dyn Conn>, cursors: Cursors) -> Desktop {
        let (mut tx, mut rx) = conn.open_kind(StreamKind::Ctrl).await.expect("ctrl stream");
        let hello = C2S::Hello {
            proto: PROTO_VERSION,
            client_instance: INSTANCE,
            cursors,
        };
        tx.send(&hello).await.expect("sends Hello");
        let welcome = within("Welcome", rx.recv_msg::<S2C>())
            .await
            .expect("ctrl stream")
            .expect("the stream ended before Welcome");
        let S2C::Welcome {
            proto,
            server_version,
            epoch,
        } = welcome
        else {
            panic!("expected Welcome, got {welcome:?}")
        };
        assert_eq!(
            (proto, server_version.as_str()),
            (PROTO_VERSION, env!("CARGO_PKG_VERSION"))
        );
        let (kind, events_tx, events) = within("the events stream", conn.accept())
            .await
            .expect("accepts");
        assert_eq!(kind, StreamKind::Events);
        Desktop {
            conn,
            tx,
            rx,
            events,
            epoch,
            _events_tx: events_tx,
        }
    }

    async fn send(&mut self, op: OpId, req: Req) {
        self.tx
            .send(&C2S::Req { op, req })
            .await
            .expect("sends a request");
    }

    /// The next answer, whichever request it is for.
    async fn next_answer(&mut self) -> (OpId, Result<Resp, WireErr>) {
        match within("an answer", self.rx.recv_msg::<S2C>())
            .await
            .expect("ctrl stream")
        {
            Some(S2C::Resp { op, result }) => (op, result),
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    async fn call_op(&mut self, op: OpId, req: Req) -> Result<Resp, WireErr> {
        self.send(op, req).await;
        let (got, result) = self.next_answer().await;
        assert_eq!(got, op, "the answer is for another request");
        result
    }

    async fn call(&mut self, req: Req) -> Result<Resp, WireErr> {
        self.call_op(OpId::new(), req).await
    }

    /// The next `Changes` of the events stream.
    async fn changes(&mut self) -> (Scope, u64, Vec<Row>) {
        match within("changes", self.events.recv_msg::<S2C>())
            .await
            .expect("events stream")
        {
            Some(S2C::Changes {
                scope, rev, rows, ..
            }) => (scope, rev, rows),
            other => panic!("expected changes, got {other:?}"),
        }
    }

    async fn session(&mut self, home: &Path) -> Sid {
        match self.call(shell_req(home)).await {
            Ok(Resp::Session(sid)) => sid,
            other => panic!("SessionCreate: {other:?}"),
        }
    }

    /// Attaches `pane`, resuming from what `screen` holds.
    async fn term(&self, pane: PaneId, screen: RowCache) -> Term {
        let (mut tx, rx) = self
            .conn
            .open_kind(StreamKind::Term(pane))
            .await
            .expect("term stream");
        let open = TermUp::Open {
            pane,
            epoch: screen.epoch,
            have_rev: screen.rev,
            client_instance: INSTANCE,
        };
        tx.send(&open).await.expect("sends Open");
        Term {
            tx,
            rx,
            screen,
            seq: 0,
        }
    }
}

/// One attached pane, as the desktop sees it: its stream and the screen the frames build.
struct Term {
    tx: Tx,
    rx: Rx,
    screen: RowCache,
    /// Input sequence numbers, continued across reconnects.
    seq: u32,
}

impl Term {
    /// The next message; a frame is applied to the screen and acknowledged first.
    async fn next(&mut self) -> TermDown {
        let m = within("the terminal", self.rx.recv_msg::<TermDown>())
            .await
            .expect("term stream")
            .expect("the term stream ended");
        if let TermDown::Frame(f) = &m {
            self.screen.apply(f).expect("frames follow one another");
            self.tx
                .send(&TermUp::Ack { rev: f.rev })
                .await
                .expect("acks");
        }
        m
    }

    /// Frames until the screen satisfies `ok`.
    async fn until(&mut self, what: &str, ok: impl Fn(&RowCache) -> bool) {
        within(what, async {
            while !ok(&self.screen) {
                self.next().await;
            }
        })
        .await;
    }

    /// Types `data` as raw bytes with the next sequence number; returns it.
    async fn bytes(&mut self, data: &str) -> u32 {
        self.seq += 1;
        let m = TermUp::Bytes {
            seq: self.seq,
            data: data.as_bytes().to_vec(),
        };
        self.tx.send(&m).await.expect("sends input");
        self.seq
    }
}

fn session_ids(rows: &[Row]) -> Vec<Sid> {
    rows.iter()
        .filter_map(|r| match r {
            Row::Session(s) => Some(s.id),
            _ => None,
        })
        .collect()
}

// ---- who may connect --------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_enrolled_by_spki_connects_over_quic_says_hello_and_is_welcomed() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    // `desktop` checks the Welcome (this protocol, this build) and that the daemon opens `events`.
    let c = rig.desktop(&dev, Cursors::default()).await;
    assert_eq!(c.epoch, rig.d.store.epoch());
    assert!(c.conn.is_quic());

    // The fingerprint the front presents is the one saved for `femmed enroll` to print.
    let saved = ServerIdentity::load(&rig.b.dir.path().join("state/quic")).expect("identity saved");
    assert_eq!(saved.fingerprint(), rig.front().fingerprint());
    // It noted the device was here.
    let devices = rig.d.store.read(auth::list_devices).unwrap();
    assert!(devices[0].last_seen.is_some(), "{devices:?}");

    // A key nobody enrolled is refused in the handshake.
    let stranger = DeviceIdentity::generate("stranger");
    let refused = rig.connect(&stranger).await;
    assert!(
        matches!(refused, Err(Error::Handshake(_))),
        "an unenrolled device got {:?}",
        refused.map(|_| ())
    );
    // So is an enrolled one once it is revoked.
    let id = devices[0].id;
    rig.d.store.write(|tx| tx.revoke_device(id)).unwrap();
    let refused = rig.connect(&dev).await;
    assert!(
        matches!(refused, Err(Error::Handshake(_))),
        "a revoked device got {:?}",
        refused.map(|_| ())
    );
}

/// `femmed spawn` asks for a chat with the chat it runs in as parent, and an effort: both are in
/// the session's row, where the sidebar and the agent's launch read them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_asked_for_with_a_parent_and_an_effort_keeps_both() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let parent = c.session(&rig.home()).await;
    let req = Req::SessionCreate {
        effort: Some("max".into()),
        parent: Some(parent),
        cwd: rig.home().display().to_string(),
        agent: Agent::Shell,
        mode: Mode::Tui,
        label: Some("opus 5.5 max".into()),
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    let Ok(Resp::Session(child)) = c.call(req).await else {
        panic!("the spawned chat was not made");
    };
    let row = |sid| {
        let got = rig.d.store.read(|c| sessions::get_session(c, sid));
        got.unwrap().expect("the session's row")
    };
    assert_eq!(row(child).parent, Some(parent));
    assert_eq!(row(child).effort.as_deref(), Some("max"));
    assert_eq!(row(parent).parent, None);
}

/// A connection has one request channel: another `ctrl` stream is refused, and the first goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_ctrl_stream_is_refused_and_the_first_one_goes_on() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let (mut tx, mut rx) = c
        .conn
        .open_kind(StreamKind::Ctrl)
        .await
        .expect("a stream opens");
    let req = Req::BlobGet { hash: [0; 32] };
    let _ = tx
        .send(&C2S::Req {
            op: OpId::new(),
            req: req.clone(),
        })
        .await;
    let got = within("the second stream's end", rx.recv_msg::<S2C>()).await;
    assert!(
        !matches!(got, Ok(Some(_))),
        "the second ctrl stream was served: {got:?}"
    );
    assert_eq!(c.call(req).await.unwrap_err().code, ErrCode::NotFound);
}

/// The hub keeps a client for each connection that got as far as `Welcome`, and gives it up
/// however the connection ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hub_forgets_a_client_however_its_connection_ends() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let hub = &rig.d.hub;
    let clients = |n: usize| {
        within("the hub's clients", async move {
            while hub.clients() != n {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    };
    assert_eq!(hub.clients(), 0);

    // The desktop hangs up.
    let c = rig.desktop(&dev, Cursors::default()).await;
    clients(1).await;
    c.conn.close();
    clients(0).await;
    // It ends its request stream.
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    clients(1).await;
    c.tx.finish().await.unwrap();
    clients(0).await;
    // It breaks the protocol: on `ctrl`, after `Hello`, nothing but requests.
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    clients(1).await;
    let again = C2S::Hello {
        proto: PROTO_VERSION,
        client_instance: INSTANCE,
        cursors: Cursors::default(),
    };
    c.tx.send(&again).await.unwrap();
    clients(0).await;
}

/// Stopping the front closes what it had open and frees its socket and port; a new one on the same
/// daemon takes the desktop back, which resumes from the cursor it holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_front_stopped_and_started_again_takes_the_desktop_back_from_its_cursor() {
    let mut rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let all = Req::Subscribe {
        scope: Scope::Global,
        after: None,
    };
    assert_eq!(c.call(all).await, Ok(Resp::Ok));
    let (_, held, _) = c.changes().await;
    let epoch = c.epoch;
    let sock = rig.front().sock_path().to_path_buf();

    rig.restart_front().await;
    within("the old connection to close", c.conn.closed()).await;
    assert!(sock.exists(), "the new front has the socket back");
    within("the hub to forget the old client", async {
        while rig.d.hub.clients() != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // Something happens while no desktop is there; it comes back with what it held.
    let s = rig.shell().await;
    let cursors = Cursors {
        epoch,
        global_rev: Some(held),
        sessions: vec![],
    };
    let mut again = rig.desktop(&dev, cursors).await;
    let (scope, _, rows) = again.changes().await;
    assert_eq!(scope, Scope::Global);
    assert!(rows.iter().all(|r| r.rev() > held), "{rows:?}");
    assert!(session_ids(&rows).contains(&s.sid));
}

// ---- requests ---------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_are_answered_by_op_id_and_a_repeated_op_is_not_run_twice() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let create = shell_req(&rig.home());
    let sessions = || async { rig.d.terminals().await.unwrap().len() };

    // The same op again is the same answer, and nothing runs.
    let op = OpId::new();
    let Ok(Resp::Session(sid)) = c.call_op(op, create.clone()).await else {
        panic!("SessionCreate failed")
    };
    assert_eq!(c.call_op(op, create.clone()).await, Ok(Resp::Session(sid)));
    assert_eq!(sessions().await, 1);
    // From a new connection too: the desktop reconnected without knowing whether it was heard.
    let mut again = rig.desktop(&dev, Cursors::default()).await;
    assert_eq!(
        again.call_op(op, create.clone()).await,
        Ok(Resp::Session(sid))
    );
    assert_eq!(sessions().await, 1);
    // A copy that arrives while the first is still running joins it.
    let op2 = OpId::new();
    c.send(op2, create.clone()).await;
    c.send(op2, create.clone()).await;
    let (first, second) = (c.next_answer().await, c.next_answer().await);
    assert_eq!((first.0, second.0), (op2, op2));
    assert_eq!(first.1, second.1);
    let Ok(Resp::Session(other)) = first.1 else {
        panic!("{first:?}")
    };
    assert_ne!(other, sid);
    assert_eq!(sessions().await, 2);

    // Answers carry their op, whatever order the requests finish in.
    let (slow, fast) = (OpId::new(), OpId::new());
    c.send(slow, create).await;
    c.send(fast, Req::BlobGet { hash: [0; 32] }).await;
    let mut got = HashMap::new();
    for _ in 0..2 {
        let (op, result) = c.next_answer().await;
        got.insert(op, result);
    }
    assert!(matches!(got[&slow], Ok(Resp::Session(_))), "{got:?}");
    assert_eq!(got[&fast].as_ref().unwrap_err().code, ErrCode::NotFound);
    assert_eq!(sessions().await, 3);

    // A protocol that is not this one (0 is none: there is nothing before 1) is told so, and the
    // connection ends.
    let hello = |proto| C2S::Hello {
        proto,
        client_instance: INSTANCE,
        cursors: Cursors::default(),
    };
    for proto in [0, PROTO_VERSION + 1] {
        let conn = within("the connection", rig.connect(&dev)).await.unwrap();
        let (mut tx, mut rx) = conn.open_kind(StreamKind::Ctrl).await.unwrap();
        tx.send(&hello(proto)).await.unwrap();
        let told = within("the refusal", rx.recv_msg::<S2C>()).await;
        let Ok(Some(S2C::Resp {
            result: Err(refusal),
            ..
        })) = told
        else {
            panic!("protocol {proto}: expected an Unsupported error, got {told:?}")
        };
        assert_eq!(
            refusal.code,
            ErrCode::Unsupported,
            "protocol {proto}: {refusal:?}"
        );
        assert!(matches!(rx.recv_msg::<S2C>().await, Ok(None)));
        conn.close();
    }
    // The one before this is welcome, once there is one.
    if let Some(previous) = PROTO_VERSION.checked_sub(1).filter(|v| *v > 0) {
        let conn = within("the connection", rig.connect(&dev)).await.unwrap();
        let (mut tx, mut rx) = conn.open_kind(StreamKind::Ctrl).await.unwrap();
        tx.send(&hello(previous)).await.unwrap();
        let welcome = within("Welcome", rx.recv_msg::<S2C>()).await;
        assert!(
            matches!(welcome, Ok(Some(S2C::Welcome { proto, .. })) if proto == previous),
            "{welcome:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn errors_keep_their_meaning_and_what_is_not_built_says_so() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let code = |r: Result<Resp, WireErr>| r.expect_err("an error").code;
    let nobody = Id::new();

    assert_eq!(
        code(c.call(Req::SessionClose { sid: nobody }).await),
        ErrCode::NotFound
    );
    let req = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: "/no/such/folder".into(),
        agent: Agent::Shell,
        mode: Mode::Tui,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    assert_eq!(code(c.call(req).await), ErrCode::Bad);
    // A shell has no agent to prompt: the core's Busy.
    let sid = c.session(&rig.home()).await;
    let prompt = |attachments| Req::Prompt {
        sid,
        text: "hi".into(),
        attachments,
        how: femme_proto::rpc::PromptHow::Queue,
    };
    assert_eq!(code(c.call(prompt(vec![])).await), ErrCode::Busy);
    // An attachment whose upload is not there fails before the shell is asked: Bad.
    let attached = vec![Attachment {
        name: "a".into(),
        blob: [0; 32],
    }];
    assert_eq!(code(c.call(prompt(attached)).await), ErrCode::Bad);
    // M5.
    let upload = Req::Upload {
        name: "a".into(),
        len: 1,
    };
    assert_eq!(code(c.call(upload).await), ErrCode::Unsupported);
    // Replayed, an error is the same error.
    let op = OpId::new();
    let first = c.call_op(op, Req::SessionClose { sid: nobody }).await;
    assert_eq!(
        c.call_op(op, Req::SessionClose { sid: nobody }).await,
        first
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_over_one_mebibyte_is_refused_and_the_global_scope_stays_subscribable() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let create = |body: String| Req::IssueCreate {
        repo: "o/r".into(),
        title: "t".into(),
        body,
    };
    // The board answers 413 there. Two of 9 MiB once got in, and their backlog passed the frame
    // limit: the connection died and every reconnect hit the same message.
    for _ in 0..2 {
        let refused = c.call(create("x".repeat(9 << 20))).await;
        assert_eq!(refused.unwrap_err().code, ErrCode::Bad);
    }
    let fits = c.call(create("x".repeat((1 << 20) - 200))).await;
    assert!(matches!(fits, Ok(Resp::Issue(_))), "{fits:?}");
    c.conn.close();
    drop(c);
    for _ in 0..2 {
        let mut c = rig.desktop(&dev, Cursors::default()).await;
        let all = Req::Subscribe {
            scope: Scope::Global,
            after: None,
        };
        assert_eq!(c.call(all).await, Ok(Resp::Ok));
        let (scope, _, rows) = c.changes().await;
        assert_eq!(scope, Scope::Global);
        assert_eq!(
            rows.iter().filter(|r| matches!(r, Row::Issue(_))).count(),
            1
        );
        c.conn.close();
    }
}

/// The board refuses, before anything reaches the store or the scheduler, what would end up on a
/// command line or under an agent's name (`compat::util`). The front says no to the same things,
/// and keeps what it takes the way the board keeps it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_front_checks_repos_titles_names_and_folders_the_way_the_board_does() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let mut tried: Vec<(String, Result<Resp, WireErr>)> = Vec::new();

    for (repo, title) in [
        ("--upload-pack=x/y", "t"),
        ("o/r", ""),
        ("o/r", "  "),
        ("", ""),
    ] {
        let r = c
            .call(Req::IssueCreate {
                repo: repo.into(),
                title: title.into(),
                body: String::new(),
            })
            .await;
        tried.push((format!("IssueCreate repo={repo:?} title={title:?}"), r));
    }
    let Ok(Resp::Issue(id)) = c
        .call(Req::IssueCreate {
            repo: "o/r".into(),
            title: "  t ".into(),
            body: " b\n".into(),
        })
        .await
    else {
        panic!("IssueCreate o/r failed")
    };
    let issue = || async {
        let all = rig.d.issues().await.unwrap();
        all.into_iter().find(|i| i.id == id).unwrap()
    };
    let made = issue().await;
    assert_eq!((made.title.as_str(), made.body.as_str()), ("t", "b"));

    // One bad field refuses the whole patch: the title that came with it is not applied.
    for (what, field) in [
        ("a repo with a space", IssueField::Repo("a b/c".into())),
        (
            "a repo that is an option",
            IssueField::Repo("--upload-pack=x/y".into()),
        ),
        ("a session link", IssueField::Session(Some(Id::new()))),
        ("an unlinked session", IssueField::Session(None)),
        ("resume_at before 1970", IssueField::ResumeAt(Some(-1))),
        (
            "resume_at past the year 9999",
            IssueField::ResumeAt(Some(253_402_300_800_000)),
        ),
    ] {
        let patch = Req::IssuePatch {
            id,
            base_rev: 0,
            fields: vec![IssueField::Title("changed".into()), field],
        };
        tried.push((format!("IssuePatch with {what}"), c.call(patch).await));
    }
    assert_eq!(issue().await, made, "a refused patch changed the issue");
    let kept = Req::IssuePatch {
        id,
        base_rev: 0,
        fields: vec![
            IssueField::Title(" new ".into()),
            IssueField::Note(Some("  ".into())),
            IssueField::PrUrl(Some(" https://x ".into())),
            IssueField::ResumeAt(Some(1_700_000_000_000)),
        ],
    };
    assert_eq!(c.call(kept).await, Ok(Resp::Issue(id)));
    let patched = issue().await;
    assert_eq!(
        (
            patched.title.as_str(),
            patched.note.as_deref(),
            patched.pr_url.as_deref(),
            patched.resume_at
        ),
        ("new", None, Some("https://x"), Some(1_700_000_000_000))
    );

    // A shell under an agent's name: /api/agents/bob would type the agent's text into it.
    let session = |cwd: &str, agent, label: Option<&str>, name: Option<&str>| Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: cwd.into(),
        agent,
        mode: Mode::Tui,
        label: label.map(Into::into),
        name: name.map(Into::into),
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    let home = rig.home().display().to_string();
    for (what, req) in [
        (
            "a shell named bob",
            session(&home, Agent::Shell, None, Some("bob")),
        ),
        (
            "a name with capitals",
            session(&home, Agent::Claude, None, Some("Bob")),
        ),
        (
            "a name that is an option",
            session(&home, Agent::Claude, None, Some("-x")),
        ),
        (
            "a name of 33 characters",
            session(&home, Agent::Claude, None, Some(&"a".repeat(33))),
        ),
        // Relative: it would be the daemon's own working directory.
        ("the folder .", session(".", Agent::Shell, None, None)),
        (
            "a relative folder",
            session("some/where", Agent::Shell, None, None),
        ),
    ] {
        tried.push((format!("SessionCreate {what}"), c.call(req).await));
    }
    let accepted: Vec<_> = tried
        .iter()
        .filter(|(_, r)| !matches!(r, Err(e) if e.code == ErrCode::Bad))
        .collect();
    assert!(accepted.is_empty(), "{accepted:#?}");
    assert!(
        rig.d.terminals().await.unwrap().is_empty(),
        "a refused session was made"
    );

    // The label is trimmed and bounded the way the board's terminals do it.
    let wide = format!("  {}  ", "é".repeat(80));
    let Ok(Resp::Session(sid)) = c
        .call(session(&home, Agent::Shell, Some(&wide), None))
        .await
    else {
        panic!("SessionCreate with a long label failed")
    };
    let label = rig
        .d
        .store
        .read(|c| sessions::get_session(c, sid))
        .unwrap()
        .unwrap()
        .label;
    assert_eq!(label, Some("é".repeat(60)));
}

fn issue_req(title: &str) -> Req {
    Req::IssueCreate {
        repo: "o/r".into(),
        title: title.into(),
        body: String::new(),
    }
}

/// The op id is the retry's key, so it has to be one request's: a second request under it was once
/// answered with the first one's answer, a success for something that never ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_op_id_used_for_another_request_is_refused_not_answered_with_the_first_answer() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let (op, other) = (OpId::new(), Req::IssueDelete { id: 987_654 });
    let made = c.call_op(op, issue_req("t")).await;
    assert!(matches!(made, Ok(Resp::Issue(_))), "{made:?}");
    // The same request again is the retry: the same answer.
    assert_eq!(c.call_op(op, issue_req("t")).await, made);
    // Another one is refused, on this connection and (the row is in the database) on a new one.
    let refused = c.call_op(op, other.clone()).await;
    assert_eq!(refused.unwrap_err().code, ErrCode::Bad);
    let mut again = rig.desktop(&dev, Cursors::default()).await;
    let refused = again.call_op(op, other).await;
    assert_eq!(refused.unwrap_err().code, ErrCode::Bad);

    // Two different requests under one op, sent together: one runs, the other is refused.
    let op = OpId::new();
    c.send(op, issue_req("a")).await;
    c.send(op, issue_req("b")).await;
    let answers = [c.next_answer().await.1, c.next_answer().await.1];
    let ran = answers
        .iter()
        .filter(|r| matches!(r, Ok(Resp::Issue(_))))
        .count();
    let refused = answers
        .iter()
        .filter(|r| matches!(r, Err(e) if e.code == ErrCode::Bad))
        .count();
    assert_eq!((ran, refused), (1, 1), "{answers:?}");
    assert_eq!(rig.d.issues().await.unwrap().len(), 2, "t and one of a, b");
}

/// The nil id is what an answer to no request carries (the refusal of a `Hello`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_under_the_nil_op_id_is_refused() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    for req in [issue_req("t"), Req::BlobGet { hash: [0; 32] }] {
        let refused = c.call_op(Id(0), req).await;
        assert_eq!(refused.unwrap_err().code, ErrCode::Bad);
    }
    assert!(rig.d.issues().await.unwrap().is_empty());
}

/// "Not now" answers (`Busy`, `Internal`) are not the op's answer: the retry has to run it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_internal_failure_is_not_remembered_so_the_retry_runs_the_op_again() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let (claude, away) = (
        rig.b.dir.path().join("bin/claude"),
        rig.b.dir.path().join("claude.away"),
    );
    let req = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Tui,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    // No claude on the box's PATH: the core's Internal.
    std::fs::rename(&claude, &away).unwrap();
    let op = OpId::new();
    let failed = c.call_op(op, req.clone()).await;
    assert_eq!(failed.unwrap_err().code, ErrCode::Internal);
    let device = rig.d.store.read(auth::list_devices).unwrap()[0].id;
    let row = rig
        .d
        .store
        .read(|c| auth::op_lookup(c, device, op))
        .unwrap();
    assert_eq!(row, None, "the failure was recorded as the op's answer");
    // The box is mended; the same op, retried, runs.
    std::fs::rename(&away, &claude).unwrap();
    let again = c.call_op(op, req).await;
    assert!(matches!(again, Ok(Resp::Session(_))), "{again:?}");
}

/// A session that was made but could not be prompted is told as a `Conflict`, which is
/// remembered: a retry gets the same answer and no second session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_made_but_not_prompted_is_one_session_however_often_the_op_is_retried() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let req = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Shell, // a shell has no agent to prompt
        mode: Mode::Tui,
        label: None,
        name: None,
        prompt: Some("hello".into()),
        model: None,
        resume: None,
        fork: false,
    };
    let op = OpId::new();
    let told = c.call_op(op, req.clone()).await.unwrap_err();
    assert_eq!(told.code, ErrCode::Conflict, "{told:?}");
    assert!(
        told.msg
            .contains("was created but its prompt was not delivered"),
        "{told:?}"
    );
    assert_eq!(c.call_op(op, req).await.unwrap_err(), told);
    assert_eq!(rig.d.terminals().await.unwrap().len(), 1);
}

// ---- who may open a terminal ------------------------------------------------------------------

/// The Term stream of a connection that is not welcomed ends without a frame.
async fn assert_no_terminal(rx: &mut Rx) {
    let got = within("the stream's end", rx.recv_msg::<TermDown>()).await;
    assert!(
        !matches!(got, Ok(Some(_))),
        "a terminal was served to a connection that is not welcomed: {got:?}"
    );
}

fn open(pane: PaneId) -> TermUp {
    TermUp::Open {
        pane,
        epoch: 0,
        have_rev: 0,
        client_instance: INSTANCE,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_stream_on_a_connection_that_never_said_hello_gets_no_terminal() {
    let waits = Waits {
        hello: Duration::from_millis(300),
        ..Waits::default()
    };
    let rig = Rig::new(false, waits).await;
    let dev = rig.enroll("laptop");
    let s = rig.shell().await;
    let pane = PaneId { sid: s.sid, no: 1 };
    let conn = within("the connection", rig.connect(&dev)).await.unwrap();
    let (mut tx, mut rx) = conn.open_kind(StreamKind::Term(pane)).await.unwrap();
    tx.send(&open(pane)).await.unwrap();
    assert_no_terminal(&mut rx).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_stream_after_a_refused_hello_is_reset_while_the_refusal_is_read() {
    let waits = Waits {
        hello: Duration::from_millis(300),
        ..Waits::default()
    };
    let rig = Rig::new(false, waits).await;
    let dev = rig.enroll("laptop");
    let s = rig.shell().await;
    let pane = PaneId { sid: s.sid, no: 1 };
    let conn = within("the connection", rig.connect(&dev)).await.unwrap();
    let (mut ctx, mut crx) = conn.open_kind(StreamKind::Ctrl).await.unwrap();
    let hello = C2S::Hello {
        proto: PROTO_VERSION + 7,
        client_instance: INSTANCE,
        cursors: Cursors::default(),
    };
    ctx.send(&hello).await.unwrap();
    let told = within("the refusal", crx.recv_msg::<S2C>()).await;
    assert!(
        matches!(told, Ok(Some(S2C::Resp { result: Err(_), .. }))),
        "{told:?}"
    );
    // The connection lingers for the client to read why (the ctrl stream is still open), and in
    // that time the terminal is refused by the stream itself.
    let (mut tx, mut rx) = conn.open_kind(StreamKind::Term(pane)).await.unwrap();
    tx.send(&open(pane)).await.unwrap();
    assert_no_terminal(&mut rx).await;
    let open_still = tokio::time::timeout(Duration::from_millis(50), conn.closed()).await;
    assert!(open_still.is_err(), "the connection closed with the stream");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_that_does_not_say_hello_in_time_is_closed() {
    let waits = Waits {
        hello: Duration::from_millis(300),
        ..Waits::default()
    };
    let rig = Rig::new(false, waits).await;
    let dev = rig.enroll("laptop");
    // Not even a ctrl stream.
    let idle = within("the connection", rig.connect(&dev)).await.unwrap();
    // A ctrl stream that stays silent.
    let silent = within("the connection", rig.connect(&dev)).await.unwrap();
    let (_tx, _rx) = silent.open_kind(StreamKind::Ctrl).await.unwrap();
    for conn in [&idle, &silent] {
        within("the connection to be closed", conn.closed()).await;
    }
}

// ---- state ------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribing_with_a_cursor_delivers_only_what_changed_since_it() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let (s1, s2) = (rig.shell().await, rig.shell().await);
    let mut c = rig.desktop(&dev, Cursors::default()).await;

    // No cursor: everything. (A Hello without cursors subscribes to nothing, so it asks.)
    let all = Req::Subscribe {
        scope: Scope::Global,
        after: None,
    };
    assert_eq!(c.call(all).await, Ok(Resp::Ok));
    let (scope, _, rows) = c.changes().await;
    assert_eq!(scope, Scope::Global);
    let ids = session_ids(&rows);
    assert!(ids.contains(&s1.sid) && ids.contains(&s2.sid), "{ids:?}");
    let epoch = c.epoch;
    c.conn.close();
    drop(c);

    // What it holds is the store's rev now; one more session happens while it is away.
    let held = rig.d.store.rev().unwrap();
    let s3 = rig.shell().await;

    // Back with a cursor and no request: only the rows newer than it, s3 among them.
    let cursor = Cursors {
        epoch,
        global_rev: Some(held),
        sessions: vec![],
    };
    let mut c = rig.desktop(&dev, cursor).await;
    let (scope, rev, rows) = c.changes().await;
    assert_eq!(scope, Scope::Global);
    assert!(rows.iter().all(|r| r.rev() > held), "{rows:?}");
    assert!(session_ids(&rows).contains(&s3.sid));
    assert!(rev > held);
    c.conn.close();
    drop(c);

    // Another epoch is another database: the cursor means nothing, everything comes.
    let stale = Cursors {
        epoch: epoch ^ 1,
        global_rev: Some(rev),
        sessions: vec![],
    };
    let mut c = rig.desktop(&dev, stale).await;
    let (_, _, rows) = c.changes().await;
    let ids = session_ids(&rows);
    assert!(
        [s1.sid, s2.sid, s3.sid].iter().all(|s| ids.contains(s)),
        "{ids:?}"
    );
    c.conn.close();
    drop(c);

    // A session's transcript resumes the same way, by its own cursor.
    let put = |n: u64| {
        rig.d
            .store
            .write(|tx| tx.put_item(&item(s1.sid, n, "hello")))
            .unwrap()
    };
    let (first, second) = (put(1), put(2));
    let cursor = Cursors {
        epoch,
        global_rev: None,
        sessions: vec![(s1.sid, first.rev)],
    };
    let mut c = rig.desktop(&dev, cursor).await;
    let (scope, _, rows) = c.changes().await;
    assert_eq!(scope, Scope::Session(s1.sid));
    assert_eq!(rows, vec![Row::Item(second)]);
}

fn item(sid: Sid, n: u64, body: &str) -> Item {
    Item {
        sid,
        item_id: format!("i{n}"),
        seq: 0,
        rev: 0,
        kind: ItemKind::UserMessage,
        status: ItemStatus::Completed,
        preview: String::new(),
        body: Some(body.into()),
        blob_hash: None,
        parent: None,
        ts: n as i64,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transcript_pages_come_newest_first_and_a_blob_comes_whole() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let s = rig.shell().await;
    let big = "x".repeat(10_000); // past what an item keeps inline: the body is a blob
    let stored: Vec<Item> = rig
        .d
        .store
        .write(|tx| {
            (1..=5)
                .map(|n| tx.put_item(&item(s.sid, n, if n == 5 { &big } else { "short" })))
                .collect()
        })
        .unwrap();
    let mut c = rig.desktop(&dev, Cursors::default()).await;

    let page = |before_seq, limit| Req::TranscriptPage {
        sid: s.sid,
        before_seq,
        limit,
    };
    let seqs = |r: Result<Resp, WireErr>| match r {
        Ok(Resp::Page { items, next_before }) => {
            (items.iter().map(|i| i.seq).collect::<Vec<_>>(), next_before)
        }
        other => panic!("{other:?}"),
    };
    // From the end (0, or the highest there is), two at a time, until there is no next page.
    assert_eq!(seqs(c.call(page(0, 2)).await), (vec![5, 4], Some(4)));
    assert_eq!(seqs(c.call(page(u64::MAX, 2)).await), (vec![5, 4], Some(4)));
    assert_eq!(seqs(c.call(page(4, 2)).await), (vec![3, 2], Some(2)));
    assert_eq!(seqs(c.call(page(2, 2)).await), (vec![1], None));
    // Asking for none gets one: a page is never empty while there is more.
    assert_eq!(seqs(c.call(page(0, 0)).await), (vec![5], Some(5)));
    let missing = Req::TranscriptPage {
        sid: Id::new(),
        before_seq: 0,
        limit: 10,
    };
    assert_eq!(c.call(missing).await.unwrap_err().code, ErrCode::NotFound);

    // The big one's body is a blob the desktop fetches by hash.
    let hash = stored[4].blob_hash.expect("the body went to a blob");
    assert_eq!(
        c.call(Req::BlobGet { hash }).await,
        Ok(Resp::Blob(big.into_bytes()))
    );
    let gone = c.call(Req::BlobGet { hash: [7; 32] }).await;
    assert_eq!(gone.unwrap_err().code, ErrCode::NotFound);
}

/// A message of the events stream as `(rev, revs of its rows, reset)`.
fn shape(m: &S2C) -> (u64, Vec<u64>, bool) {
    match m {
        S2C::Changes {
            rev, rows, reset, ..
        } => (*rev, rows.iter().map(Row::rev).collect(), *reset),
        other => panic!("expected changes, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_from_a_cursor_the_database_has_not_reached_is_told_to_reset() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let s = rig.shell().await;
    let epoch = rig.d.store.epoch();
    let now = rig.d.store.rev().unwrap();

    // A cursor that holds: the rows after it, none here, and no reset.
    let cursor = Cursors {
        epoch,
        global_rev: Some(now),
        sessions: vec![],
    };
    let mut c = rig.desktop(&dev, cursor).await;
    let got = within("the resume", c.events.recv_msg::<S2C>()).await;
    let (_, rows, reset) = shape(&got.unwrap().unwrap());
    assert!(rows.is_empty() && !reset, "{rows:?} {reset}");
    c.conn.close();
    drop(c);

    // One the database is behind (a restored backup): the full set, marked, to drop what it holds.
    let cursor = Cursors {
        epoch,
        global_rev: Some(now + 1_000),
        sessions: vec![],
    };
    let mut c = rig.desktop(&dev, cursor).await;
    let got = within("the resume", c.events.recv_msg::<S2C>()).await;
    let Some(S2C::Changes {
        scope: Scope::Global,
        rev,
        rows,
        reset: true,
    }) = got.unwrap()
    else {
        panic!("expected a reset of the global scope")
    };
    assert!(session_ids(&rows).contains(&s.sid), "{rows:?}");
    assert_eq!(
        rev,
        rig.d.store.rev().unwrap(),
        "the cursor is the database's"
    );
}

/// A live change committed while a subscription's backlog is being read (a long query) is sent
/// after the backlog, not ahead of it with a higher rev: a client that takes `rev` as its cursor
/// and drops there would resume past rows it never got.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_change_during_the_backlog_fetch_does_not_overtake_it() {
    use femme_proto::state::{Issue, IssueStatus};
    use femmed::hub::{Backlog, Hub};
    let issue = |id: u64, rev: u64| {
        Row::Issue(Issue {
            id,
            rev,
            repo: "o/r".into(),
            title: format!("t{rev}"),
            body: String::new(),
            status: IssueStatus::Open,
            pr_url: None,
            note: None,
            session: None,
            resume_at: None,
            created: 0,
            updated: 0,
        })
    };
    let rows = Arc::new(std::sync::Mutex::new(vec![issue(11, 11), issue(12, 12)]));
    let hub = Hub::new(Arc::new({
        let rows = rows.clone();
        move |_scope, after| {
            let after = after.unwrap_or(0);
            // The snapshot is taken first, then the query takes its time: what is committed
            // meanwhile is not in it.
            let got: Vec<Row> = rows
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.rev() > after)
                .cloned()
                .collect();
            std::thread::sleep(Duration::from_millis(300));
            let rev = got.iter().map(Row::rev).max().unwrap_or(after);
            Ok(Backlog {
                rows: got,
                rev,
                reset: false,
            })
        }
    }));
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let id = hub.add_client(tx);
    let h = hub.clone();
    let sub = tokio::spawn(async move { h.subscribe(id, Scope::Global, Some(10)).await });
    tokio::time::sleep(Duration::from_millis(100)).await; // inside the query
    rows.lock().unwrap().push(issue(13, 13));
    hub.publish(vec![issue(13, 13)]);
    let first = within("the backlog", rx.recv()).await.unwrap();
    let second = within("the change", rx.recv()).await.unwrap();
    assert_eq!(shape(&first), (12, vec![11, 12], false));
    assert_eq!(shape(&second), (13, vec![13], false));
    assert_eq!(sub.await.unwrap().unwrap(), 13);
    // Caught up, so the next change goes out live.
    hub.publish(vec![issue(14, 14)]);
    let third = within("the live change", rx.recv()).await.unwrap();
    assert_eq!(shape(&third), (14, vec![14], false));
}

/// Two issues too big for one frame between them (each is under the 1 MiB the board took; these
/// came by import): the backlog goes in messages by size, so the global scope still subscribes.
/// As one message it passed the frame limit, the connection died, and every reconnect did again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_issues_too_big_for_one_frame_do_not_lock_the_desktop_out_of_the_global_scope() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let body = "x".repeat(9 << 20);
    for _ in 0..2 {
        rig.d.issue_create("o/r", "t", &body).await.unwrap();
    }
    for _ in 0..2 {
        let mut c = rig.desktop(&dev, Cursors::default()).await;
        let all = Req::Subscribe {
            scope: Scope::Global,
            after: None,
        };
        // The events are read before the answer: 18 MiB the desktop is not reading yet must not
        // be what the answer waits behind.
        let op = OpId::new();
        c.send(op, all).await;
        let mut issues = 0;
        while issues < 2 {
            let (_, _, rows) = c.changes().await;
            issues += rows.iter().filter(|r| matches!(r, Row::Issue(_))).count();
        }
        assert_eq!(c.next_answer().await, (op, Ok(Resp::Ok)));
        c.conn.close();
    }
}

/// A row can be bigger than a frame (these came by import, or from a bug): its message cannot be
/// sent, but the connection must not die of it, and everything else still arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_too_big_for_a_frame_is_skipped_and_the_connection_goes_on() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    rig.d
        .issue_create(
            "o/r",
            "too big",
            &"x".repeat(femme_proto::codec::MAX_FRAME + (1 << 20)),
        )
        .await
        .unwrap();
    rig.d.issue_create("o/r", "small", "b").await.unwrap();
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let all = Req::Subscribe {
        scope: Scope::Global,
        after: None,
    };
    let op = OpId::new();
    c.send(op, all).await;
    let (_, _, rows) = c.changes().await;
    let titles: Vec<&str> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Issue(i) => Some(i.title.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(titles, ["small"]);
    assert_eq!(c.next_answer().await, (op, Ok(Resp::Ok)));
    // And the connection still serves, and pushes.
    let sid = c.session(&rig.home()).await;
    while !session_ids(&c.changes().await.2).contains(&sid) {}
}

/// One cursor for a session the daemon no longer has (retention purged it) must not stop the
/// resume of the scopes after it; the desktop is told to drop the gone one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_goes_on_past_a_cursor_for_a_purged_session() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let s = rig.shell().await;
    rig.d
        .store
        .write(|tx| tx.put_item(&item(s.sid, 1, "hello")))
        .unwrap();
    let epoch = rig.d.store.epoch();
    let gone = Id::new();
    let cursor = Cursors {
        epoch,
        global_rev: None,
        sessions: vec![(gone, 0), (s.sid, 0)],
    };
    let mut c = rig.desktop(&dev, cursor).await;
    let first = within("the gone scope", c.events.recv_msg::<S2C>())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(&first, S2C::Changes { scope, .. } if *scope == Scope::Session(gone)),
        "{first:?}"
    );
    assert_eq!(shape(&first), (0, vec![], true));
    let (scope, _, rows) = c.changes().await;
    assert_eq!(scope, Scope::Session(s.sid));
    assert!(rows.iter().any(|r| matches!(r, Row::Item(_))), "{rows:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_an_unsubscribe_a_scope_sends_nothing_until_it_is_subscribed_again() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let all = |after| Req::Subscribe {
        scope: Scope::Global,
        after,
    };
    assert_eq!(c.call(all(None)).await, Ok(Resp::Ok));
    let (_, held, _) = c.changes().await;
    let off = Req::Unsubscribe {
        scope: Scope::Global,
    };
    assert_eq!(c.call(off).await, Ok(Resp::Ok));

    // A change the desktop must not hear of. The hub coalesces for 50 ms: this is many of them.
    let s = rig.shell().await;
    let quiet = tokio::time::timeout(Duration::from_millis(500), c.events.recv_msg::<S2C>()).await;
    assert!(
        quiet.is_err(),
        "a change was sent after Unsubscribe: {quiet:?}"
    );
    // Subscribed again from where it was, it gets what it missed.
    assert_eq!(c.call(all(Some(held))).await, Ok(Resp::Ok));
    let (_, _, rows) = c.changes().await;
    assert!(session_ids(&rows).contains(&s.sid), "{rows:?}");
    // Leaving what was never joined is nothing.
    let never = Req::Unsubscribe {
        scope: Scope::Session(Id::new()),
    };
    assert_eq!(c.call(never).await, Ok(Resp::Ok));
}

// ---- terminals --------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_stream_carries_keys_in_and_frames_out() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&rig.home()).await;
    let mut t = c.term(PaneId { sid, no: 1 }, RowCache::new()).await;

    // The first frame is the whole screen.
    t.until("a first frame", |s| s.rev > 0).await;
    t.bytes("echo marker-$((40+2))\r").await;
    t.until("the output of the command", |s| {
        s.text().contains("marker-42")
    })
    .await;

    // A resize is a frame of the new size.
    t.tx.send(&TermUp::Resize { cols: 90, rows: 25 })
        .await
        .unwrap();
    t.until("a frame of the new size", |s| (s.cols, s.rows) == (90, 25))
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_connection_and_a_reopen_with_have_rev_resume_the_screen_without_replaying_bytes()
{
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&rig.home()).await;
    let pane = PaneId { sid, no: 1 };
    let mut t = c.term(pane, RowCache::new()).await;
    let first = t.bytes("echo first-$((1+1))\r").await;
    t.until("the first command's output", |s| {
        s.text().contains("first-2")
    })
    .await;
    let (screen, seq) = (t.screen.clone(), t.seq);

    // The connection goes away, and the screen changes while the desktop is not looking.
    c.conn.close();
    drop((t, c));
    let info = common::wait_for(&rig.d, sid, "the session", |s| s.is_some()).await;
    let behind = common::pane_of(&info.unwrap());
    rig.d
        .input(&behind, b"echo second-$((2+1))\r")
        .await
        .unwrap();
    common::wait_screen(&rig.d, &behind, "second-3").await;

    // A new connection reopens the pane with the rev it holds: what comes is the difference.
    let c = rig.desktop(&dev, Cursors::default()).await;
    let mut t = c.term(pane, screen.clone()).await;
    t.seq = seq;
    let TermDown::Frame(delta) = t.next().await else {
        panic!("the first message is a frame")
    };
    assert_eq!(
        delta.base_rev, screen.rev,
        "a delta from what the desktop held, not a snapshot"
    );
    assert_eq!(delta.epoch, screen.epoch);
    t.until("the second command's output", |s| {
        s.text().contains("second-3")
    })
    .await;
    let text = t.screen.text();
    assert_eq!(text.matches("first-2").count(), 1, "{text}");

    // Input the holder already applied is not applied twice when the desktop resends it.
    t.seq = first - 1;
    t.bytes("echo first-$((1+1))\r").await; // the first seq again
    t.seq = seq;
    let third = t.bytes("echo third-$((1+2))\r").await;
    t.until("the third command's output", |s| {
        s.text().contains("third-3")
    })
    .await;
    assert!(t.screen.applied_seq >= third);
    let text = t.screen.text();
    assert_eq!(
        text.matches("first-2").count(),
        1,
        "resent input ran again:\n{text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_session_ends_its_terminal_streams_with_exited() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&rig.home()).await;
    let mut t = c.term(PaneId { sid, no: 1 }, RowCache::new()).await;
    t.until("a first frame", |s| s.rev > 0).await;

    assert_eq!(c.call(Req::SessionClose { sid }).await, Ok(Resp::Ok));
    let exited = within("Exited", async {
        loop {
            if let TermDown::Exited { status } = t.next().await {
                break status;
            }
        }
    })
    .await;
    let _ = exited; // the holder's word for how the shell went, or -1 when it was cut off
    assert!(
        matches!(
            within("the end of the stream", t.rx.recv_msg::<TermDown>()).await,
            Ok(None)
        ),
        "nothing follows Exited"
    );

    // A pane that is not there is the same: Exited, then the end.
    for pane in [
        PaneId { sid, no: 1 }, // the session is closed
        PaneId {
            sid: Id::new(),
            no: 1,
        }, // there never was one
    ] {
        let mut t = c.term(pane, RowCache::new()).await;
        assert_eq!(t.next().await, TermDown::Exited { status: -1 }, "{pane:?}");
        assert!(matches!(t.rx.recv_msg::<TermDown>().await, Ok(None)));
    }
}

/// A herdr pane's chat is mirrored without a holder (its agent runs under herdr): `+` still gets a
/// shell in its folder, from a holder started for that alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_opens_in_a_session_that_has_no_holder() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let home = rig.home();
    let s = rig
        .d
        .store
        .write(|tx| {
            tx.insert_session(&femme_proto::state::Session {
                id: Id(0),
                handle: String::new(),
                rev: 0,
                name: None,
                owner: "herdr:test:wA:p1".into(),
                agent: femme_proto::state::Agent::Claude,
                mode: femme_proto::state::Mode::Headless,
                cwd: home.to_string_lossy().into_owned(),
                label: Some("mirrored".into()),
                agent_sid: Some("0000-uuid".into()),
                model: None,
                status: femme_proto::state::SessionStatus::Idle,
                attention: femme_proto::state::Attention::None,
                created: 0,
                closed: None,
                permission: None,
                context: None,
                effort: None,
                goal: None,
                bg_tasks: Vec::new(),
                parent: None,
            })
        })
        .unwrap();
    let sid = s.id;

    let Ok(Resp::Pane(pane)) = c.call(Req::PaneOpen { sid }).await else {
        panic!("PaneOpen failed")
    };
    assert_eq!(pane, PaneId { sid, no: 2 });
    let mut t = c.term(pane, RowCache::new()).await;
    t.bytes("echo pane-$((40+2))\r").await;
    t.until("the shell's answer", |s| s.text().contains("pane-42"))
        .await;
    // Closing the session takes the holder with it.
    assert!(c.call(Req::SessionClose { sid }).await.is_ok());
    let sock = rig.b.socket(sid);
    within("holder gone", async {
        while tokio::net::UnixStream::connect(&sock).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_opens_next_to_the_agents_and_closes_again() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&rig.home()).await;

    let Ok(Resp::Pane(pane)) = c.call(Req::PaneOpen { sid }).await else {
        panic!("PaneOpen failed")
    };
    assert_eq!(pane, PaneId { sid, no: 2 });
    let panes = rig.d.store.read(|c| sessions::panes(c, sid)).unwrap();
    assert_eq!(
        panes.iter().map(|p| (p.id.no, p.kind)).collect::<Vec<_>>(),
        [(1, PaneKind::Shell), (2, PaneKind::Shell)]
    );
    // It is a shell like any other.
    let mut t = c.term(pane, RowCache::new()).await;
    t.bytes("echo pane-$((20+2))\r").await;
    t.until("the shell's answer", |s| s.text().contains("pane-22"))
        .await;

    // The session's own pane is closed by closing the session; a pane nobody opened is not there.
    let own = Req::PaneClose {
        pane: PaneId { sid, no: 1 },
    };
    assert_eq!(c.call(own).await.unwrap_err().code, ErrCode::Bad);
    let none = Req::PaneClose {
        pane: PaneId { sid, no: 9 },
    };
    assert_eq!(c.call(none).await.unwrap_err().code, ErrCode::NotFound);
    assert_eq!(c.call(Req::PaneClose { pane }).await, Ok(Resp::Ok));
    let panes = rig.d.store.read(|c| sessions::panes(c, sid)).unwrap();
    assert_eq!(panes.len(), 1);
    let mut again = c.term(pane, RowCache::new()).await;
    assert_eq!(again.next().await, TermDown::Exited { status: -1 });
}

/// Connecting to a holder takes up to 5 s when it does not answer. That wait is its own session's:
/// every other session's terminals open as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_holder_that_does_not_answer_stalls_no_other_sessions_terminals() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let healthy = c.session(&rig.home()).await;
    // Warm: the healthy holder's connection is already kept.
    let mut warm = c
        .term(
            PaneId {
                sid: healthy,
                no: 1,
            },
            RowCache::new(),
        )
        .await;
    warm.until("a first frame", |s| s.rev > 0).await;

    // A holder that accepts and never answers Hello.
    let stuck = Id::new();
    let path = rig.b.socket(stuck);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let _hold = tokio::spawn(async move {
        let mut keep = vec![];
        while let Ok((s, _)) = listener.accept().await {
            keep.push(s);
        }
    });
    let _stuck_term = c.term(PaneId { sid: stuck, no: 1 }, RowCache::new()).await;
    tokio::time::sleep(Duration::from_millis(300)).await; // its connect is under way

    let t0 = std::time::Instant::now();
    let mut t = c
        .term(
            PaneId {
                sid: healthy,
                no: 1,
            },
            RowCache::new(),
        )
        .await;
    t.until("a first frame", |s| s.rev > 0).await;
    let waited = t0.elapsed();
    assert!(
        waited < Duration::from_secs(2),
        "a healthy pane waited {waited:?} behind a holder that does not answer"
    );
}

/// The handshake checks a device once; a revoke after that has to reach the connections it
/// already has, not only the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_revoked_while_connected_is_disconnected_at_the_next_check() {
    let waits = Waits {
        recheck: Duration::from_millis(200),
        ..Waits::default()
    };
    let rig = Rig::new(false, waits).await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    // Enrolled, several checks go by and it is served.
    tokio::time::sleep(Duration::from_millis(700)).await;
    let blob = c.call(Req::BlobGet { hash: [0; 32] }).await;
    assert_eq!(blob.unwrap_err().code, ErrCode::NotFound);

    let id = rig.d.store.read(auth::list_devices).unwrap()[0].id;
    rig.d.store.write(|tx| tx.revoke_device(id)).unwrap();
    within("the connection to close", c.conn.closed()).await;
}

/// A shell the desktop opened ends when its user types `exit`: its row goes too, and the desktop is
/// told, instead of a pane that is dead but listed for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shell_pane_that_exits_on_its_own_loses_its_row_and_the_desktop_hears_of_it() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&rig.home()).await;
    let Ok(Resp::Pane(pane)) = c.call(Req::PaneOpen { sid }).await else {
        panic!("PaneOpen failed")
    };
    let all = Req::Subscribe {
        scope: Scope::Global,
        after: None,
    };
    assert_eq!(c.call(all).await, Ok(Resp::Ok));
    let (_, _, rows) = c.changes().await;
    assert!(rows
        .iter()
        .any(|r| matches!(r, Row::Pane(p) if p.id == pane)));

    let mut t = c.term(pane, RowCache::new()).await;
    t.until("a first frame", |s| s.rev > 0).await;
    t.bytes("exit\r").await;
    within("the pane's tombstone", async {
        loop {
            let (_, _, rows) = c.changes().await;
            if rows.iter().any(|r| {
                matches!(
                    r,
                    Row::Tombstone {
                        entity: Entity::Pane,
                        ..
                    }
                )
            }) {
                break;
            }
        }
    })
    .await;
    let panes = rig.d.store.read(|c| sessions::panes(c, sid)).unwrap();
    assert_eq!(panes.iter().map(|p| p.id.no).collect::<Vec<_>>(), [1]);
    // It is a pane that is not there now, like any other.
    let closed = c.call(Req::PaneClose { pane }).await;
    assert_eq!(closed.unwrap_err().code, ErrCode::NotFound);
}

/// What the daemon holds for a terminal stream, a socket to the pane's holder, goes when the stream
/// does, and a closed connection's go with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_stream_and_a_connection_give_back_their_holder_sockets_when_they_end() {
    fn open_files() -> usize {
        std::fs::read_dir("/proc/self/fd").unwrap().count()
    }
    async fn back_to(at_most: usize) {
        within("the sockets to close", async {
            while open_files() > at_most {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    }
    // Alone: the process's open files are then this test's own.
    let rig = Rig::new(true, Waits::default()).await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&rig.home()).await;
    let pane = PaneId { sid, no: 1 };

    // Warm: the daemon keeps one connection to the holder, whatever the streams do.
    let mut t = c.term(pane, RowCache::new()).await;
    t.until("a first frame", |s| s.rev > 0).await;
    t.tx.finish().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let base = open_files();

    for _ in 0..10 {
        let mut t = c.term(pane, RowCache::new()).await;
        t.until("a first frame", |s| s.rev > 0).await;
        t.tx.finish().await.unwrap();
    }
    back_to(base + 2).await;

    // Three views at once hold three sockets; the connection ending takes them all.
    let mut views = Vec::new();
    for _ in 0..3 {
        let mut t = c.term(pane, RowCache::new()).await;
        t.until("a first frame", |s| s.rev > 0).await;
        views.push(t);
    }
    assert!(open_files() >= base + 3, "the count does not see the views");
    c.conn.close();
    back_to(base + 2).await;
}

// ---- the SSH fallback ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ssh_fallback_speaks_the_same_protocol_over_the_unix_socket() {
    let rig = rig().await;
    let sock = rig.front().sock_path().to_path_buf();
    // Only the user may get in: a private folder and a private socket.
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&sock), mode(sock.parent().unwrap())), (0o600, 0o700));

    // Straight to the socket, the way `femmed proxy` relays to it.
    let stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
    let (r, w) = stream.into_split();
    let mut c = Desktop::hello(mux_client(r, w), Cursors::default()).await;
    assert!(!c.conn.is_quic());
    let sid = c.session(&rig.home()).await;
    let owners: Vec<String> = rig
        .d
        .terminals()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.owner)
        .collect();
    assert_eq!(owners, ["device:ssh"]);
    // Terminals ride the mux as well.
    let mut t = c.term(PaneId { sid, no: 1 }, RowCache::new()).await;
    t.bytes("echo ssh-$((1+2))\r").await;
    t.until("the shell's answer", |s| s.text().contains("ssh-3"))
        .await;

    // And through the real `femmed proxy`, which finds the socket by `XDG_RUNTIME_DIR`.
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_femmed"));
    cmd.arg("proxy")
        .env_clear()
        .env("HOME", rig.home())
        .env("XDG_RUNTIME_DIR", rig.b.dir.path().join("rt"));
    let conn = within("femmed proxy", command_connect(cmd))
        .await
        .expect("the proxy connects");
    let mut p = Desktop::hello(conn, Cursors::default()).await;
    let page = Req::TranscriptPage {
        sid,
        before_seq: 0,
        limit: 10,
    };
    assert_eq!(
        p.call(page).await,
        Ok(Resp::Page {
            items: vec![],
            next_before: None
        })
    );
    // The same op from the other connection is the same answer: both are the one ssh user.
    let op = OpId::new();
    let made = c.call_op(op, shell_req(&rig.home())).await;
    assert!(matches!(made, Ok(Resp::Session(_))));
    assert_eq!(p.call_op(op, shell_req(&rig.home())).await, made);
}

// ---- how long the daemon holds a keystroke ------------------------------------------------------

/// The plan's "the daemon adds under 3 ms to a keystroke", as far as it can be measured from here.
/// The daemon has two edges, the desktop's QUIC stream and the holder's socket. The first is
/// stamped where the bytes arrive and leave; the second is not reachable: the socket's legs run in
/// the task `Holder::attach` spawns (holder_client.rs), which stamps nothing, so `up` and `down`
/// stop at its channels. `key` runs from a key read off the stream to the frame that echoes it
/// written back to it, so the holder's socket, the holder, the shell and the scheduler are all
/// inside it: it over-states what the daemon adds. Its median is held to 3 ms (a delay the daemon
/// added to every key would show there); its p99 and max are printed, not asserted: on a 4-core
/// box with builds running the p99 reached 5 ms over a median of 0.65 ms, which is the machine's
/// noise, not the daemon's. Not in any of them: the network (loopback here) and the desktop's own
/// time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keystroke_relay_adds_under_three_milliseconds_in_the_daemon() {
    let rig = Rig::new(true, Waits::default()).await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&rig.home()).await;
    let mut t = c.term(PaneId { sid, no: 1 }, RowCache::new()).await;
    t.until("a first frame", |s| s.rev > 0).await;

    // One key at a time, each waited for until its echo is on the screen: 'a' and Backspace,
    // so the line never grows.
    for i in 0..500u32 {
        let code = if i % 2 == 0 {
            KeyCode::Char('a')
        } else {
            KeyCode::Backspace
        };
        t.seq += 1;
        let seq = t.seq;
        let key = Key {
            code,
            mods: Mods::empty(),
        };
        t.tx.send(&TermUp::Key { seq, key }).await.unwrap();
        t.until("the key's echo", |s| s.echo_seq >= seq).await;
    }

    let s = rig.front().stats();
    // p50, p99, p99.9 and max of each, in microseconds.
    println!("daemon hops over 500 keys on loopback QUIC:\n{s}");
    println!(
        "everything this process relayed:\n{}",
        femmed::front::stats()
    );
    assert!(s.up.n >= 500 && s.down.n >= 500 && s.key.n >= 500, "{s}");
    let limit = Duration::from_millis(3);
    assert!(s.up.p99 < limit, "keys into the holder: {s}");
    assert!(s.down.p99 < limit, "frames out to the desktop: {s}");
    assert!(
        s.key.p50 < limit,
        "a key to its echo, holder and shell included: {s}"
    );
}

// ---- the command line ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enroll_lists_and_revokes_a_device_from_the_command_line() {
    let rig = rig().await;
    // The command the user runs over ssh, in the daemon's own environment.
    let femmed = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_femmed"));
        cmd.args(args)
            .env_clear()
            .env("HOME", rig.home())
            .env("FEMME_STATE", rig.b.dir.path().join("state"))
            .env("QUIC_PORT", rig.front().quic_addr().port().to_string())
            .env("HOST", "agentbox");
        cmd
    };
    let ok = |out: std::process::Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let dev = DeviceIdentity::generate("laptop");
    let spki = femme_transport::fp_to_hex(&dev.spki_sha256().unwrap());

    // One line, what the desktop pins: the running daemon's fingerprint, its port and the host.
    let line = ok(femmed(&["enroll", "--name", "laptop", "--spki", &spki])
        .output()
        .await
        .unwrap());
    let want = format!(
        "fingerprint={} quic_port={} host=agentbox\n",
        femme_transport::fp_to_hex(&rig.front().fingerprint()),
        rig.front().quic_addr().port()
    );
    assert_eq!(line, want);
    // The daemon let it in without a restart.
    let c = rig.desktop(&dev, Cursors::default()).await;
    drop(c);
    let list = ok(femmed(&["devices"]).output().await.unwrap());
    assert!(
        list.contains("laptop") && list.contains(&spki) && !list.contains("REVOKED"),
        "{list}"
    );

    // Revoked by name, it is refused; enrolling the same key again lets it back in.
    ok(femmed(&["devices", "revoke", "laptop"])
        .output()
        .await
        .unwrap());
    assert!(matches!(rig.connect(&dev).await, Err(Error::Handshake(_))));
    let list = ok(femmed(&["devices", "list"]).output().await.unwrap());
    assert!(list.contains("REVOKED"), "{list}");
    ok(femmed(&["enroll", "--name", "laptop", "--spki", &spki])
        .output()
        .await
        .unwrap());
    drop(rig.desktop(&dev, Cursors::default()).await);

    // A key that is not a hash, and a device that is not there, say so and fail.
    for args in [
        &["enroll", "--name", "x", "--spki", "not-a-hash"][..],
        &["devices", "revoke", "nobody"][..],
    ] {
        let out = femmed(args).output().await.unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert!(!out.stderr.is_empty(), "{args:?}");
    }
}

/// The files of a session's folder, for the desktop's file panel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sessions_folder_is_listed_and_its_files_read_relative_to_it() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let proj = rig.home().join("proj");
    std::fs::create_dir_all(proj.join("sub/deep")).unwrap();
    std::fs::write(proj.join("a.txt"), "alpha").unwrap();
    std::fs::write(proj.join(".hidden"), "h").unwrap();
    std::fs::write(proj.join("sub/b.txt"), "beta").unwrap();
    std::fs::write(proj.join("sub/c.bin"), [0u8, 255, 7]).unwrap();
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&proj).await;
    let entry = |name: &str, dir, len| FsEntry {
        name: name.into(),
        dir,
        len,
    };
    let list = |path: &str| Req::FsList {
        sid,
        path: path.into(),
    };
    let read = |path: &str| Req::FsRead {
        sid,
        path: path.into(),
    };

    // The session's own folder: folders first, then files, each by name, hidden ones too.
    let root = Ok(Resp::FsEntries(vec![
        entry("sub", true, 0),
        entry(".hidden", false, 1),
        entry("a.txt", false, 5),
    ]));
    assert_eq!(c.call(list("")).await, root);
    assert_eq!(c.call(list(".")).await, root);
    // A sub-folder, by its relative and by its absolute path.
    let sub = Ok(Resp::FsEntries(vec![
        entry("deep", true, 0),
        entry("b.txt", false, 4),
        entry("c.bin", false, 3),
    ]));
    assert_eq!(c.call(list("sub")).await, sub);
    assert_eq!(c.call(list("sub/")).await, sub);
    assert_eq!(
        c.call(list(&proj.join("sub").display().to_string())).await,
        sub
    );
    assert_eq!(c.call(list("sub/deep")).await, Ok(Resp::FsEntries(vec![])));
    // Another folder of home, by its absolute path.
    let from_home = c.call(list(&rig.home().display().to_string())).await;
    assert_eq!(from_home, Ok(Resp::FsEntries(vec![entry("proj", true, 0)])));
    // Files: what is in them, relative and absolute, binary too.
    assert_eq!(
        c.call(read("a.txt")).await,
        Ok(Resp::FsData(b"alpha".to_vec()))
    );
    assert_eq!(
        c.call(read(".hidden")).await,
        Ok(Resp::FsData(b"h".to_vec()))
    );
    assert_eq!(
        c.call(read("sub/c.bin")).await,
        Ok(Resp::FsData(vec![0, 255, 7]))
    );
    let absolute = proj.join("sub/b.txt").display().to_string();
    assert_eq!(
        c.call(read(&absolute)).await,
        Ok(Resp::FsData(b"beta".to_vec()))
    );
    // Reads change nothing: asked again they answer again (no op is recorded for them).
    assert_eq!(
        c.call(read("a.txt")).await,
        Ok(Resp::FsData(b"alpha".to_vec()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_that_climbs_or_leaves_home_is_refused_and_a_missing_one_is_not_found() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let proj = rig.home().join("proj");
    let outside = rig.b.dir.path().join("outside");
    std::fs::create_dir_all(proj.join("sub")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(proj.join("a.txt"), "alpha").unwrap();
    std::fs::write(outside.join("secret"), "s").unwrap();
    std::os::unix::fs::symlink(&outside, proj.join("out")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret"), proj.join("leak")).unwrap();
    std::os::unix::fs::symlink(proj.join("sub"), proj.join("in")).unwrap();
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&proj).await;
    let list = |path: &str| Req::FsList {
        sid,
        path: path.into(),
    };
    let read = |path: &str| Req::FsRead {
        sid,
        path: path.into(),
    };
    let secret = outside.join("secret").display().to_string();

    // `..` anywhere, even where it would stay inside home.
    for req in [
        read("../outside/secret"),
        list(".."),
        list("sub/.."),
        read("sub/../a.txt"),
        read(&format!("{}/../proj/a.txt", rig.home().display())),
    ] {
        let tried = format!("{req:?}");
        assert_eq!(c.call(req).await.unwrap_err().code, ErrCode::Bad, "{tried}");
    }
    // Absolute paths out of home, and symlinks that lead out of it (to a folder or to a file).
    for req in [
        read(&secret),
        read("/etc/hostname"),
        list("/"),
        list(&outside.display().to_string()),
        list("out"),
        read("out/secret"),
        read("leak"),
    ] {
        let tried = format!("{req:?}");
        assert_eq!(c.call(req).await.unwrap_err().code, ErrCode::Bad, "{tried}");
    }
    // A symlink that stays inside home is just a folder.
    assert_eq!(c.call(list("in")).await, Ok(Resp::FsEntries(vec![])));
    // Missing, wrong kind, and no such session.
    for (req, want) in [
        (read("nope"), ErrCode::NotFound),
        (list("nope/deeper"), ErrCode::NotFound),
        (list("a.txt"), ErrCode::Bad),
        (read("sub"), ErrCode::Bad),
        (
            Req::FsList {
                sid: Id::new(),
                path: String::new(),
            },
            ErrCode::NotFound,
        ),
    ] {
        let tried = format!("{req:?}");
        assert_eq!(c.call(req).await.unwrap_err().code, want, "{tried}");
    }
    // A closed session shows nothing.
    assert_eq!(c.call(Req::SessionClose { sid }).await, Ok(Resp::Ok));
    assert_eq!(c.call(list("")).await.unwrap_err().code, ErrCode::NotFound);
}

/// The folders of home, for picking a project's folder before any session runs there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folders_lists_the_folders_of_home_and_makes_a_missing_one_on_request() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let home = std::fs::canonicalize(rig.home()).unwrap();
    std::fs::create_dir_all(home.join("work/one")).unwrap();
    std::fs::create_dir_all(home.join(".config")).unwrap();
    std::fs::write(home.join("notes.txt"), "n").unwrap();
    std::fs::write(home.join("work/file"), "f").unwrap();
    let outside = rig.b.dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let ask = |path: &str, make| Req::Folders {
        path: path.into(),
        make,
    };
    let folders = |path: &Path, names: &[&str]| {
        Ok(Resp::Folders {
            path: path.display().to_string(),
            names: names.iter().map(|n| n.to_string()).collect(),
        })
    };

    // Home's folders only, hidden ones too, whichever way home is written.
    let top = folders(&home, &[".config", "work"]);
    for path in ["", "~", "~/"] {
        assert_eq!(c.call(ask(path, false)).await, top, "{path:?}");
    }
    // A relative path and `~/x` both start at home; an absolute one is taken as written.
    let work = folders(&home.join("work"), &["one"]);
    assert_eq!(c.call(ask("work", false)).await, work);
    assert_eq!(c.call(ask("~/work/", false)).await, work);
    let absolute = home.join("work").display().to_string();
    assert_eq!(c.call(ask(&absolute, false)).await, work);
    // Climbing, leaving home, a file, and a missing folder.
    for (path, want) in [
        ("..", ErrCode::Bad),
        ("~/work/../..", ErrCode::Bad),
        ("/etc", ErrCode::Bad),
        (&*outside.display().to_string(), ErrCode::Bad),
        ("notes.txt", ErrCode::Bad),
        ("~/nope", ErrCode::NotFound),
    ] {
        let got = c.call(ask(path, false)).await.unwrap_err().code;
        assert_eq!(got, want, "{path}");
    }
    assert!(!home.join("nope").exists());
    // With `make` a missing folder is made, folders on the way too, and its absolute path given.
    let made = home.join("new/deeper");
    assert_eq!(c.call(ask("~/new/deeper", true)).await, folders(&made, &[]));
    assert!(made.is_dir());
    // Making a folder that is there already just lists it; out of home nothing is made.
    assert_eq!(c.call(ask("work", true)).await, work);
    let away = outside.join("made").display().to_string();
    assert_eq!(
        c.call(ask(&away, true)).await.unwrap_err().code,
        ErrCode::Bad
    );
    assert!(!outside.join("made").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_over_a_frame_is_not_sent_and_a_big_one_below_it_is() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let proj = rig.home().join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    // Past the old one-mebibyte request limit, which only requests have.
    let bytes: Vec<u8> = (0..3 << 20).map(|i: u32| (i % 251) as u8).collect();
    std::fs::write(proj.join("mid"), &bytes).unwrap();
    std::fs::File::create(proj.join("big"))
        .unwrap()
        .set_len(femme_proto::codec::MAX_FRAME as u64 + 1)
        .unwrap();
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let sid = c.session(&proj).await;
    let read = |path: &str| Req::FsRead {
        sid,
        path: path.into(),
    };
    assert_eq!(c.call(read("mid")).await, Ok(Resp::FsData(bytes)));
    let refused = c.call(read("big")).await.unwrap_err();
    assert_eq!(refused.code, ErrCode::Bad, "{}", refused.msg);
    // Still a working connection afterwards.
    assert_eq!(
        c.call(Req::FsList {
            sid,
            path: String::new()
        })
        .await,
        Ok(Resp::FsEntries(vec![
            FsEntry {
                name: "big".into(),
                dir: false,
                len: femme_proto::codec::MAX_FRAME as u64 + 1
            },
            FsEntry {
                name: "mid".into(),
                dir: false,
                len: 3 << 20
            },
        ]))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blob_put_comes_back_by_its_hash_up_to_its_cap() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let put = |data: Vec<u8>| Req::BlobPut {
        name: "a.bin".into(),
        data,
    };
    // A few bytes, none, and the most there is: a request that weighs more than any other may.
    let most: Vec<u8> = (0..=255u8).cycle().take(MAX_BLOB_PUT).collect();
    for data in [b"hello \xff".to_vec(), Vec::new(), most] {
        let hash = femme_store::sha256(&data);
        assert_eq!(c.call(put(data.clone())).await, Ok(Resp::BlobHash(hash)));
        assert_eq!(c.call(Req::BlobGet { hash }).await, Ok(Resp::Blob(data)));
    }
    let over = c.call(put(vec![1; MAX_BLOB_PUT + 1])).await;
    assert_eq!(over.unwrap_err().code, ErrCode::Bad);
    // The connection is fine after it, and a replay under one op id stores it again: the answer
    // is not remembered (a recorded hash could outlive its blob).
    let op = OpId::new();
    let hash = femme_store::sha256(b"again");
    assert_eq!(
        c.call_op(op, put(b"again".to_vec())).await,
        Ok(Resp::BlobHash(hash))
    );
    rig.d
        .store
        .write(|tx| tx.execute("DELETE FROM blobs", []).map_err(Into::into))
        .unwrap();
    assert_eq!(
        c.call(Req::BlobGet { hash }).await.unwrap_err().code,
        ErrCode::NotFound
    );
    assert_eq!(
        c.call_op(op, put(b"again".to_vec())).await,
        Ok(Resp::BlobHash(hash))
    );
    assert_eq!(
        c.call(Req::BlobGet { hash }).await,
        Ok(Resp::Blob(b"again".to_vec()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_info_says_the_version_and_the_commit_deployed() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let info = |deployed: Option<&str>| {
        Ok(Resp::ServerInfo {
            version: env!("CARGO_PKG_VERSION").into(),
            deployed: deployed.map(String::from),
        })
    };
    assert_eq!(c.call(Req::ServerInfo).await, info(None));
    let file = rig.b.dir.path().join("state/deployed");
    std::fs::write(&file, "0123abc\n").unwrap();
    assert_eq!(c.call(Req::ServerInfo).await, info(Some("0123abc")));
    std::fs::write(&file, "\n").unwrap();
    assert_eq!(c.call(Req::ServerInfo).await, info(None));
}

/// The first message of a chat an app opens is the user's like any later one: it is saved under the
/// id of the request, which is how it is told from what FEMME writes itself. So the chat is not put
/// away once it has been quiet for a while.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_message_of_a_new_chat_is_saved_as_the_users() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: Some("look at this".into()),
        model: None,
        resume: None,
        fork: false,
    };
    let op = OpId::new();
    let Ok(Resp::Session(sid)) = c.call_op(op, create).await else {
        panic!("no session")
    };
    let page = Req::TranscriptPage {
        sid,
        before_seq: 0,
        limit: 50,
    };
    let Ok(Resp::Page { items, .. }) = c.call(page).await else {
        panic!("no transcript")
    };
    let said = items.iter().find(|i| i.kind == ItemKind::UserMessage);
    let body = said.expect("its first message").body.as_deref().unwrap();
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["text"], "look at this");
    assert_eq!(body["op"], op.to_string());
}

/// A `Prompt` with attachments over the wire, to a headless fake claude: the uploads become files
/// under the state folder, and the agent and the transcript get the text with their paths.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_names_its_uploads_to_the_agent_and_a_missing_one_is_refused() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    let Ok(Resp::Session(sid)) = c.call(create).await else {
        panic!("no session")
    };
    within("the agent to be idle", async {
        loop {
            let s = rig.d.store.read(|c| sessions::get_session(c, sid));
            if s.unwrap().is_some_and(|s| s.status == SessionStatus::Idle) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;

    let mut attachments = vec![];
    for data in [&b"one"[..], b"two"] {
        let put = Req::BlobPut {
            name: "a.png".into(),
            data: data.to_vec(),
        };
        let Ok(Resp::BlobHash(blob)) = c.call(put).await else {
            panic!("BlobPut")
        };
        attachments.push(Attachment {
            name: "a.png".into(),
            blob,
        });
    }
    let prompt = |text: &str, attachments| Req::Prompt {
        sid,
        text: text.into(),
        attachments,
        how: PromptHow::Queue,
    };
    let missing = Attachment {
        name: "x".into(),
        blob: [3; 32],
    };
    let refused = c.call(prompt("no", vec![missing])).await;
    assert_eq!(refused.unwrap_err().code, ErrCode::Bad);
    assert_eq!(c.call(prompt("look", attachments)).await, Ok(Resp::Ok));

    let dir = rig.b.dir.path().join("state/uploads").join(sid.to_string());
    let (one, two) = (dir.join("a.png"), dir.join("a-2.png"));
    assert_eq!(std::fs::read(&one).unwrap(), b"one");
    assert_eq!(std::fs::read(&two).unwrap(), b"two");
    let want = format!(
        "look\n\nAttached: {}\nAttached: {}",
        one.display(),
        two.display()
    );
    within("the user's message in the transcript", async {
        loop {
            let v = rig
                .d
                .store
                .read(|c| items::page_items(c, sid, None, 100))
                .unwrap();
            let said = |i: &Item| {
                let body: serde_json::Value =
                    serde_json::from_str(i.body.as_deref().unwrap_or("null")).unwrap();
                i.kind == ItemKind::UserMessage && body["text"] == want.as_str()
            };
            if v.iter().any(said) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
}

/// A prompt whose answer got lost, sent again: under its id it is one message, under another it is
/// two. The id stands for the whole request, how it is to go in too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_sent_again_under_its_id_is_one_message() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    let Ok(Resp::Session(sid)) = c.call(create).await else {
        panic!("no session")
    };
    within("the agent to be idle", async {
        loop {
            let s = rig.d.store.read(|c| sessions::get_session(c, sid));
            if s.unwrap().is_some_and(|s| s.status == SessionStatus::Idle) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    let yes = |how| Req::Prompt {
        sid,
        text: "yes".into(),
        attachments: vec![],
        how,
    };
    // stored before the agent has it, so before the answer
    let said = || {
        let v = rig.d.store.read(|c| items::page_items(c, sid, None, 100));
        let v = v.unwrap();
        let of_user = v.iter().filter(|i| i.kind == ItemKind::UserMessage);
        of_user.count()
    };
    let op = OpId::new();
    assert_eq!(c.call_op(op, yes(PromptHow::Queue)).await, Ok(Resp::Ok));
    assert_eq!(c.call_op(op, yes(PromptHow::Queue)).await, Ok(Resp::Ok));
    assert_eq!(said(), 1);
    let other = c.call_op(op, yes(PromptHow::Steer)).await;
    assert_eq!(other.unwrap_err().code, ErrCode::Bad);
    assert_eq!(said(), 1);
    let new = OpId::new();
    assert_eq!(c.call_op(new, yes(PromptHow::Queue)).await, Ok(Resp::Ok));
    assert_eq!(said(), 2);
}

/// `stay` from an enrolled app answers the agent's offer to move, and the agent does not read the word.
/// The same from a program on this machine, which may be another chat, is a message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_users_own_app_answers_an_offer_with_a_word() {
    let rig = rig().await;
    let dev = rig.enroll("phone");
    let mut phone = rig.desktop(&dev, Cursors::default()).await;
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    let Ok(Resp::Session(sid)) = phone.call(create).await else {
        panic!("no session")
    };
    let offer = || Req::BoardApi {
        method: "POST".into(),
        path: "/api/org/move".into(),
        body: format!(r#"{{"from":"{sid}","to":"desk","why":"it is theirs"}}"#),
    };
    let offers = || {
        let state = std::fs::read_to_string(rig.b.dir.path().join("state/org.json")).unwrap();
        let state: serde_json::Value = serde_json::from_str(&state).unwrap();
        state["offers"].as_array().map_or(0, Vec::len)
    };
    let said = || {
        let v = rig.d.store.read(|c| items::page_items(c, sid, None, 100));
        let of_user = v.unwrap().into_iter().rev();
        let of_user = of_user.filter(|i| i.kind == ItemKind::UserMessage);
        of_user.map(|i| i.preview).collect::<Vec<_>>()
    };
    let stay = || Req::Prompt {
        sid,
        text: "Stay".into(),
        attachments: vec![],
        how: PromptHow::Queue,
    };
    let sock = rig.front().sock_path().to_path_buf();
    let stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
    let (r, w) = stream.into_split();
    let mut local = Desktop::hello(mux_client(r, w), Cursors::default()).await;

    phone.call(offer()).await.unwrap();
    assert_eq!(local.call(stay()).await, Ok(Resp::Ok));
    assert_eq!((offers(), said()), (1, vec!["Stay".to_owned()]));

    phone.call(offer()).await.unwrap();
    let op = OpId::new();
    assert_eq!(phone.call_op(op, stay()).await, Ok(Resp::Ok));
    assert_eq!(phone.call_op(op, stay()).await, Ok(Resp::Ok), "sent again");
    assert_eq!(offers(), 0);
    let said = said();
    // the word last: it is there only once the answer worked
    assert_eq!((said.len(), &*said[2]), (3, "Stay"), "{said:?}");
    assert!(
        said[1].starts_with("(FEMME: the user stays here"),
        "{said:?}"
    );
}

/// The apps draw another chat's message and FEMME's own as quiet rows, by how the text starts. One
/// that the user sent from an app, pasted there, is marked as theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_text_of_another_chat_that_the_user_pasted_is_marked() {
    let rig = rig().await;
    let dev = rig.enroll("phone");
    let mut phone = rig.desktop(&dev, Cursors::default()).await;
    let from_chat =
        "[from FEMME chat ab12cd \"Tide\"; answer with: femmed send ab12cd \"<text>\"]\nhi";
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    let Ok(Resp::Session(sid)) = phone.call(create).await else {
        panic!("no session")
    };
    let says = |text: &str| Req::Prompt {
        sid,
        text: text.into(),
        attachments: vec![],
        how: PromptHow::Queue,
    };
    let sock = rig.front().sock_path().to_path_buf();
    let stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
    let (r, w) = stream.into_split();
    let mut local = Desktop::hello(mux_client(r, w), Cursors::default()).await;
    assert_eq!(local.call(says(from_chat)).await, Ok(Resp::Ok));
    for text in [from_chat, "(FEMME: what is this?)", "hello"] {
        assert_eq!(phone.call(says(text)).await, Ok(Resp::Ok));
    }
    let all = rig.d.store.read(|c| items::page_items(c, sid, None, 100));
    let all = all.unwrap().into_iter().rev();
    let all = all.filter(|i| i.kind == ItemKind::UserMessage);
    let pasted: Vec<bool> = all
        .map(|i| serde_json::from_str::<serde_json::Value>(&i.body.unwrap()).unwrap())
        .map(|b| b["pasted"] == true)
        .collect();
    assert_eq!(pasted, [false, true, true, false]);
}

/// The usage log over the wire: what a device does on purpose is written under its name, a
/// client's own report with it, and what a client asks by itself is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uses_are_written_under_the_devices_name_and_a_client_reports_its_own() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let report = |body: &str| Req::BoardApi {
        method: "POST".into(),
        path: "/api/usage".into(),
        body: body.into(),
    };
    let status = |status| {
        Ok(Resp::BoardApi {
            status,
            body: String::new(),
        })
    };
    // No board is asked: there is no owner token here, and the answer comes all the same.
    assert_eq!(c.call(report("dark mode: on")).await, status(204));
    assert_eq!(c.call(report("  ")).await, status(400));
    // A request made on purpose, and one a client makes by itself.
    c.call(Req::Conversations { limit: 1 }).await.unwrap();
    c.call(Req::ServerInfo).await.unwrap();
    let log = std::fs::read_to_string(rig.b.dir.path().join("state/usage.tsv")).unwrap();
    let uses: Vec<&str> = log
        .lines()
        .map(|l| l.split_once('\t').expect("a time").1)
        .collect();
    assert_eq!(
        uses,
        ["laptop\tdark mode: on", "laptop\told conversations list"]
    );
}

/// What an app says it shows is its connection's own word, and how the pushes stand is a read: both
/// answered by the daemon itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_says_what_it_shows_and_hears_how_the_pushes_stand() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let call = |method: &str, path: &str, body: &str| Req::BoardApi {
        method: method.into(),
        path: path.into(),
        body: body.into(),
    };
    let answer = |status, body: &str| {
        Ok(Resp::BoardApi {
            status,
            body: body.into(),
        })
    };
    let here = |body: &str| call("POST", "/api/push/here", body);
    let sid = femme_proto::Id(5).to_string();
    let shows = format!(r#"{{"sid":"{sid}","front":true}}"#);
    assert_eq!(c.call(here(&shows)).await, answer(200, "{}"));
    let nothing = r#"{"sid":null,"front":false}"#;
    assert_eq!(c.call(here(nothing)).await, answer(200, "{}"));
    assert_eq!(c.call(here("no")).await, answer(400, "{}"));
    // this box pushes nowhere
    let day = r#"{"again":null,"left":null,"low":null}"#;
    let got = c.call(call("GET", "/api/push", "")).await;
    assert_eq!(got, answer(200, day));
}

/// The user's notes over the wire: written on one device and seen on the other, merged when both wrote,
/// read by `femmed notes` in the chat they are of and nowhere else, and left in no log and no
/// recorded answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_is_the_same_on_two_devices_and_an_agent_only_reads_its_chats() {
    let rig = rig().await;
    let (dev, phone) = (rig.enroll("laptop"), rig.enroll("phone"));
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let mut p = rig.desktop(&phone, Cursors::default()).await;
    let call = |method: &str, path: &str, body: serde_json::Value| Req::BoardApi {
        method: method.into(),
        path: format!("/api/notes{path}"),
        body: body.to_string(),
    };
    let said = |r: Result<Resp, femme_proto::rpc::Err>| match r {
        Ok(Resp::BoardApi { status: 200, body }) => {
            serde_json::from_str::<serde_json::Value>(&body).unwrap()
        }
        other => panic!("{other:?}"),
    };
    let json = |v| serde_json::Value::clone(v);
    let nothing = serde_json::Value::Null;
    let sid = c.session(&rig.home()).await;
    let other = c.session(&rig.home()).await;

    let list = format!("?chat={sid}");
    let empty = said(p.call(call("GET", &list, nothing.clone())).await);
    assert_eq!(empty["notes"], serde_json::json!([]));
    // the phone waits, the laptop writes
    let held = format!("{list}&since={}&wait=20", empty["rev"]);
    let op = OpId::new();
    p.send(op, call("GET", &held, nothing.clone())).await;
    let new = serde_json::json!({
        "id": "01KD0000000000000000000001", "chat": sid, "body": "Shopping\n- [ ] milk\n- [ ] bread",
    });
    let made = said(c.call(call("POST", "", new.clone())).await);
    let (got, seen) = p.next_answer().await;
    assert_eq!(got, op);
    assert_eq!(said(seen)["notes"][0]["title"], "Shopping");
    // sent again, by any connection, it is that note
    assert_eq!(said(p.call(call("POST", "", new)).await), made);

    let note = json(&made["note"]);
    let path = "/01KD0000000000000000000001";
    let save = |body: &str| {
        let v = serde_json::json!({"body": body, "base": note["body"], "base_rev": note["rev"]});
        call("PATCH", path, v)
    };
    said(c.call(save("Shopping\n- [x] milk\n- [ ] bread")).await);
    let v = said(p.call(save("Shopping\n- [ ] milk\n- [x] bread")).await);
    let both = "Shopping\n- [x] milk\n- [x] bread";
    assert_eq!(v["note"]["body"], both);
    assert_eq!(v["merged"], true);

    // a text as long as one may be, over one as long, every letter of it escaped
    let long = |c: &str| c.repeat(256 << 10);
    let big = serde_json::json!({"body": long("\u{1}"), "base": long("\u{2}"), "base_rev": v["note"]["rev"]});
    let v = said(c.call(call("PATCH", path, big)).await);
    assert_eq!(v["note"]["body"].as_str().unwrap().len(), 256 << 10);
    let back = serde_json::json!({"body": both, "base_rev": v["note"]["rev"]});
    said(c.call(call("PATCH", path, back)).await);

    // an agent's command, in the chat, in another one and in none
    let femmed = |args: &'static [&'static str], sid: Option<Sid>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_femmed"));
        cmd.args(args)
            .env_clear()
            .env("HOME", rig.home())
            .env("XDG_RUNTIME_DIR", rig.b.dir.path().join("rt"))
            .envs(sid.map(|s| ("FEMME_SID", s.to_string())));
        async move {
            let out = within("femmed", cmd.output()).await.unwrap();
            let text = |b: Vec<u8>| String::from_utf8(b).unwrap().trim().to_owned();
            (out.status.success(), text(out.stdout), text(out.stderr))
        }
    };
    let (ok, out, err) = femmed(&["notes"], Some(sid)).await;
    assert!(ok, "{err}");
    let shown = "this chat\n  01KD000000  Shopping  [2/2]  milk";
    assert_eq!(out, shown);
    let (_, out, _) = femmed(&["notes", "read", "shopping"], Some(sid)).await;
    assert_eq!(out, both);
    let (_, out, _) = femmed(&["notes", "search", "bread", "milk"], Some(sid)).await;
    assert!(out.contains("Shopping"), "{out}");
    let (_, out, _) = femmed(&["notes", "search", "cheese"], Some(sid)).await;
    assert_eq!(out, "no notes");
    let (_, out, _) = femmed(&["notes"], Some(other)).await;
    assert_eq!(out, "no notes");
    let (ok, _, err) = femmed(&["notes", "read", "shopping"], Some(other)).await;
    assert!(!ok && err.contains("no note of this chat"), "{err}");
    let (ok, out, err) = femmed(&["notes"], None).await;
    assert!(!ok && out.is_empty() && err.contains("not inside a FEMME chat"));
    let (ok, _, err) = femmed(&["org", "call", "GET", "/api/notes?all=1"], Some(sid)).await;
    assert!(!ok && err.contains("not under /api/org"), "{err}");

    said(c.call(call("DELETE", path, nothing)).await);
    let log = std::fs::read_to_string(rig.b.dir.path().join("state/usage.tsv")).unwrap();
    let uses = |what: &str| log.lines().filter(|l| l.ends_with(what)).count();
    assert_eq!((uses("notes: new"), uses("notes: delete")), (2, 1), "{log}");
    assert!(!log.contains("Shopping"));
    let kept = |c: &rusqlite::Connection| {
        let mut all = c.prepare("SELECT resp FROM ops")?;
        let rows = all.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    };
    let kept = rig.d.store.read(kept).unwrap();
    assert!(!kept.is_empty(), "the two sessions' answers");
    let clean = |r: &Vec<u8>| !String::from_utf8_lossy(r).contains("Shopping");
    assert!(kept.iter().all(clean));
}

/// `GET /api/models` over the wire: the newest model of each Claude family, from the state
/// directory's `claude-models.json` or built in. The daemon answers it itself (no board, no owner
/// token); anything below or beside it is still refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_models_list_is_answered_without_a_board_and_follows_the_nightly_file() {
    let rig = rig().await;
    let dev = rig.enroll("phone");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let call = |method: &str, path: &str| Req::BoardApi {
        method: method.into(),
        path: path.into(),
        body: String::new(),
    };
    let list = |r: Result<Resp, femme_proto::rpc::Err>| match r {
        Ok(Resp::BoardApi { status: 200, body }) => {
            serde_json::from_str::<serde_json::Value>(&body).unwrap()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(
        list(c.call(call("GET", "/api/models")).await),
        serde_json::json!({"claude": {
            "opus": "claude-opus-5-6",
            "sonnet": "claude-sonnet-5-6",
            "haiku": "claude-haiku-5-5",
            "fable": "claude-fable-5-2",
        }})
    );
    std::fs::write(
        rig.b.dir.path().join("state/claude-models.json"),
        r#"{"opus":"claude-opus-5-7","fable":"claude-fable-5-3"}"#,
    )
    .unwrap();
    let after = list(c.call(call("get", "/api/models")).await);
    assert_eq!(after["claude"]["opus"], "claude-opus-5-7");
    assert_eq!(after["claude"]["sonnet"], "claude-sonnet-5-6");
    assert_eq!(after["claude"]["fable"], "claude-fable-5-3");
    for (method, path) in [
        ("GET", "/api/models/opus"),
        ("GET", "/api/modelsx"),
        ("GET", "/api/model"),
        ("POST", "/api/models"),
    ] {
        let refused = c.call(call(method, path)).await;
        assert_eq!(refused.unwrap_err().code, ErrCode::Bad, "{method} {path}");
    }
}

/// A suggestion taken for one message goes out as `/effort`, the message and `/effort` back, all
/// before the first of their turns ends: the router's log has the message's turn once, at the
/// effort it was sent at, and no turn of the two commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_between_two_effort_commands_is_logged_once_at_the_effort_it_went_out_at() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: None,
        fork: false,
    };
    let Ok(Resp::Session(sid)) = c.call(create).await else {
        panic!("no session")
    };
    within("the agent to be idle", async {
        loop {
            let s = rig.d.store.read(|c| sessions::get_session(c, sid));
            if s.unwrap().is_some_and(|s| s.status == SessionStatus::Idle) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    for text in ["/effort medium", "where is it set", "/effort max"] {
        let prompt = Req::Prompt {
            sid,
            text: text.into(),
            attachments: vec![],
            how: PromptHow::Queue,
        };
        assert_eq!(c.call(prompt).await, Ok(Resp::Ok), "{text}");
    }
    let log = rig.b.dir.path().join("state/router/turns.jsonl");
    let rows = || -> Vec<serde_json::Value> {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };
    within("the message's turn in the router's log", async {
        while rows().is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    // the last command's turn has had its time too
    within("the chat to be idle again", async {
        loop {
            let s = rig.d.store.read(|c| sessions::get_session(c, sid));
            if s.unwrap().is_some_and(|s| {
                s.status == SessionStatus::Idle && s.effort.as_deref() == Some("max")
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let rows = rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["text"], "where is it set");
    assert_eq!(rows[0]["effort"], "medium");
    assert_eq!(rows[0]["sid"], sid.to_string());
    assert!(rows[0]["wall"].as_u64().is_some(), "{rows:?}");
}

/// The router over the wire: a rating is kept and read back, a draft is answered with nothing
/// when suggestions are off, and of all this only the rating is a use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_is_rated_and_read_back_through_the_routers_paths() {
    let rig = rig().await;
    let state = rig.b.dir.path().join("state");
    // no draft leaves the test: suggestions are off
    std::fs::write(state.join("router.json"), r#"{"hint": false}"#).unwrap();
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let call = |method: &str, path: &str, body: &str| Req::BoardApi {
        method: method.into(),
        path: format!("/api/router/{path}"),
        body: body.into(),
    };
    let answer = |status, body: &str| {
        Ok(Resp::BoardApi {
            status,
            body: body.into(),
        })
    };
    let sid = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    let rate = |turn: &str, rating: &str| {
        call(
            "POST",
            "rate",
            &format!(r#"{{"sid":"{sid}","turn":"{turn}","rating":"{rating}"}}"#),
        )
    };
    assert_eq!(c.call(rate("d1-1", "good")).await, answer(204, ""));
    assert_eq!(c.call(rate("d2-1", "bad")).await, answer(204, ""));
    assert_eq!(c.call(rate("d1-1", "fine")).await, answer(204, ""));
    assert_eq!(c.call(rate("d1-1", "superb")).await, answer(400, ""));
    assert_eq!(
        c.call(call("GET", &format!("ratings?sid={sid}"), "")).await,
        answer(200, r#"{"ratings":{"d1-1":"fine","d2-1":"bad"}}"#)
    );
    let draft = r#"{"sid":null,"text":"where is the accent colour set"}"#;
    assert_eq!(c.call(call("POST", "hint", draft)).await, answer(204, ""));
    assert_eq!(
        c.call(call("POST", "took", r#"{"id":"x"}"#)).await,
        answer(204, "")
    );
    assert_eq!(c.call(call("POST", "nothing", "")).await, answer(404, ""));
    let log = std::fs::read_to_string(state.join("usage.tsv")).unwrap();
    let uses: Vec<&str> = log
        .lines()
        .map(|l| l.split_once('\t').expect("a time").1)
        .collect();
    assert_eq!(
        uses,
        [
            "laptop\trate a turn",
            "laptop\trate a turn",
            "laptop\trate a turn",
            "laptop\trate a turn",
            "laptop\trouter: suggestion taken"
        ]
    );
}

/// `BoardApi` over the wire, against a stub standing in for the board (`FEMME_BOARD_API`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_board_api_call_is_made_with_the_owner_token_and_answered_as_the_board_did() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use axum::http::{HeaderMap, Method, StatusCode, Uri};

    // The board: answers each call with what it saw of it, and counts them.
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    let app = axum::Router::new().fallback(
        move |method: Method, uri: Uri, headers: HeaderMap, body: axum::body::Bytes| {
            let counted = counted.clone();
            async move {
                counted.fetch_add(1, SeqCst);
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                if uri.path().ends_with("/missing") {
                    return (StatusCode::NOT_FOUND, "no such account".to_string());
                }
                let body = String::from_utf8_lossy(&body).into_owned();
                (
                    StatusCode::OK,
                    format!("{method} {uri} {} {body}", auth.unwrap_or("-")),
                )
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let rig = Rig::with_config(false, Waits::default(), |c| c.board_api = Some(url)).await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let call = |method: &str, path: &str, body: &str| Req::BoardApi {
        method: method.into(),
        path: path.into(),
        body: body.into(),
    };
    let answer = |status, body: &str| {
        Ok(Resp::BoardApi {
            status,
            body: body.into(),
        })
    };

    // No owner token on the box yet: the board cannot be called, and the desktop is told why.
    let e = c.call(call("GET", "/api/accounts", "")).await.unwrap_err();
    assert_eq!(e.code, ErrCode::Internal);
    assert!(e.msg.contains("worker.token"), "{}", e.msg);
    assert_eq!(hits.load(SeqCst), 0);

    std::fs::write(rig.b.dir.path().join("state/worker.token"), "owner-token\n").unwrap();
    assert_eq!(
        c.call(call("GET", "/api/accounts", "")).await,
        answer(200, "GET /api/accounts Bearer owner-token ")
    );
    assert_eq!(
        c.call(call("POST", "/api/keys", r#"{"name":"k"}"#)).await,
        answer(200, r#"POST /api/keys Bearer owner-token {"name":"k"}"#)
    );
    // What the board says is the answer, whatever its status.
    assert_eq!(
        c.call(call("GET", "/api/accounts/missing", "")).await,
        answer(404, "no such account")
    );

    // Anything else is refused before the board hears of it.
    let calls = hits.load(SeqCst);
    for (method, path) in [("GET", "/api/issues"), ("PUT", "/api/accounts")] {
        let refused = c.call(call(method, path, "")).await;
        assert_eq!(refused.unwrap_err().code, ErrCode::Bad, "{method} {path}");
    }
    assert_eq!(hits.load(SeqCst), calls);

    // A POST changes things, so it is made once per op id: a replay gets the first answer.
    let op = OpId::new();
    let first = c
        .call_op(op, call("POST", "/api/accounts/2/disable", ""))
        .await;
    assert!(first.is_ok(), "{first:?}");
    let calls = hits.load(SeqCst);
    assert_eq!(
        c.call_op(op, call("POST", "/api/accounts/2/disable", ""))
            .await,
        first
    );
    assert_eq!(hits.load(SeqCst), calls, "the board was asked again");
    let device = rig.d.store.read(auth::list_devices).unwrap()[0].id;
    let kept = |op| {
        rig.d
            .store
            .read(|c| auth::op_lookup(c, device, op))
            .unwrap()
    };
    assert!(kept(op).is_some(), "the POST's answer was not kept");

    // A GET only reads: it is made each time, and its answer (accounts, emails) is not kept.
    let op = OpId::new();
    let first = c.call_op(op, call("GET", "/api/accounts", "")).await;
    assert!(first.is_ok(), "{first:?}");
    let calls = hits.load(SeqCst);
    assert_eq!(c.call_op(op, call("get", "/api/accounts", "")).await, first);
    assert_eq!(hits.load(SeqCst), calls + 1, "a read is not replayed");
    assert_eq!(kept(op), None, "a GET's answer was kept");
}

/// A meeting over the wire: a piece OpenAI is slow with holds up no other request, a big transcript
/// fits, the chat opens in the meeting's folder, and nothing of either is in the `ops` table.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_meeting_is_transcribed_and_given_a_chat_while_other_requests_go_on() {
    use femme_proto::rpc::KeyOp;

    let release = Arc::new(tokio::sync::Notify::new());
    let held = release.clone();
    let app = axum::Router::new()
        .fallback(move || {
            let held = held.clone();
            async move {
                held.notified().await;
                r#"{"language":"english","text":"hi","segments":[]}"#
            }
        })
        .layer(axum::extract::DefaultBodyLimit::disable());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let rig = Rig::with_config(false, Waits::default(), |c| c.stt_url = url).await;
    let state = rig.b.dir.path().join("state");
    let key = KeyOp::Put {
        name: "OPENAI_API_KEY".into(),
        about: String::new(),
        value: "not-a-key".into(),
    };
    femmed::keys::apply(&state, key).unwrap();
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let call = |path: &str, body: serde_json::Value| Req::BoardApi {
        method: "POST".into(),
        path: path.into(),
        body: body.to_string(),
    };

    // 3 MB of base64, over what any other request may weigh.
    let piece = serde_json::json!({"audio": "AAAA".repeat(750_000), "ext": "wav", "prompt": ""});
    let stt = OpId::new();
    c.send(stt, call("/api/meetings/stt", piece)).await;
    assert!(matches!(
        c.call(Req::ServerInfo).await,
        Ok(Resp::ServerInfo { .. })
    ));
    let line = "[00:01] unknown: so it goes\n";
    let meeting = serde_json::json!({
        "id": "m-1", "title": "Sync", "started": 1, "ended": 2, "people": [],
        "audio": "/laptop/m-1", "transcript": line.repeat(60_000), "notes": "",
    });
    let kept = OpId::new();
    let first = c
        .call_op(kept, call("/api/meetings", meeting.clone()))
        .await;
    let Ok(Resp::BoardApi { status: 200, body }) = &first else {
        panic!("{first:?}")
    };
    let sid = serde_json::from_str::<serde_json::Value>(body).unwrap()["sid"]
        .as_str()
        .unwrap()
        .parse::<Sid>()
        .unwrap();
    // A retry, under the same op or another, is the same chat.
    assert_eq!(
        c.call_op(kept, call("/api/meetings", meeting.clone()))
            .await,
        first
    );
    assert_eq!(c.call(call("/api/meetings", meeting)).await, first);
    let open = rig.d.terminals().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].sid, sid);
    let dir = state.join("meetings/m-1");
    assert_eq!(open[0].cwd, dir.display().to_string());
    assert_eq!(
        std::fs::read_to_string(dir.join("transcript.md")).unwrap(),
        line.repeat(60_000)
    );

    release.notify_one();
    let (op, answer) = c.next_answer().await;
    assert_eq!(op, stt);
    let Ok(Resp::BoardApi { status: 200, body }) = answer else {
        panic!("{answer:?}")
    };
    assert!(body.contains(r#""text":"hi""#), "{body}");

    let device = rig.d.store.read(auth::list_devices).unwrap()[0].id;
    for op in [stt, kept] {
        let row = rig.d.store.read(|c| auth::op_lookup(c, device, op));
        assert_eq!(row.unwrap(), None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_caps_are_set_listed_cleared_and_kept_in_caps_json() {
    use femme_proto::rpc::AccountCap;

    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let set = |account, five_hour, weekly| Req::SetCap {
        account,
        five_hour,
        weekly,
    };
    let cap = |account, five_hour, weekly| AccountCap {
        account,
        five_hour,
        weekly,
    };
    assert_eq!(c.call(Req::Caps).await, Ok(Resp::Caps(vec![])));
    assert_eq!(c.call(set(10, Some(80), None)).await, Ok(Resp::Ok));
    assert_eq!(c.call(set(2, Some(60), Some(90))).await, Ok(Resp::Ok));
    let want = vec![cap(2, Some(60), Some(90)), cap(10, Some(80), None)];
    assert_eq!(c.call(Req::Caps).await, Ok(Resp::Caps(want)));
    // the file `server/fable-cap.sh` reads
    let text = std::fs::read_to_string(rig.b.dir.path().join("state/caps.json")).unwrap();
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        file,
        serde_json::json!({"2": {"five_hour": 60, "weekly": 90}, "10": {"five_hour": 80}})
    );

    for bad in [
        set(2, Some(49), None),
        set(2, None, Some(100)),
        set(0, Some(60), None),
    ] {
        assert_eq!(c.call(bad).await.unwrap_err().code, ErrCode::Bad);
    }
    // both None clears the account
    assert_eq!(c.call(set(2, None, None)).await, Ok(Resp::Ok));
    let left = vec![cap(10, Some(80), None)];
    assert_eq!(c.call(Req::Caps).await, Ok(Resp::Caps(left)));
}

/// A resumed conversation goes on with the model and effort it last ran on, as Claude Code's own
/// `--resume` does; a new one starts on Opus 5.5 at medium.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_conversation_keeps_its_model_and_effort() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let proj = rig.home().join(".claude/projects/-w");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(
        proj.join("u-7.jsonl"),
        concat!(
            r#"{"type":"user","uuid":"m1","cwd":"/w","message":{"role":"user","content":"list it"}}"#,
            "\n",
            r#"{"type":"assistant","effort":"xhigh","message":{"id":"a1","model":"claude-fable-5-2","content":[{"type":"text","text":"one file"}]}}"#,
            "\n",
            r#"{"type":"assistant","isSidechain":true,"effort":"low","message":{"id":"s1","model":"claude-haiku-5-5","content":[]}}"#,
            "\n",
            r#"{"type":"assistant","message":{"id":"a2","model":"<synthetic>","content":[{"type":"text","text":"No response requested."}]}}"#,
            "\n",
        ),
    )
    .unwrap();
    // A new chat: no model and a bare family are the newest of the state directory's list, a
    // full id is that version.
    std::fs::write(
        rig.b.dir.path().join("state/claude-models.json"),
        r#"{"opus":"claude-opus-5-7"}"#,
    )
    .unwrap();
    for (resume, asked, model, effort) in [
        (Some("u-7"), None, "claude-fable-5-2", "xhigh"),
        (None, None, "claude-opus-5-7", "medium"),
        (None, Some("opus"), "claude-opus-5-7", "medium"),
        (None, Some("sonnet"), "claude-sonnet-5-6", "medium"),
        (None, Some("claude-opus-5-5"), "claude-opus-5-5", "medium"),
    ] {
        let create = Req::SessionCreate {
            effort: None,
            parent: None,
            cwd: rig.home().display().to_string(),
            agent: Agent::Claude,
            mode: Mode::Headless,
            label: None,
            name: None,
            prompt: None,
            model: asked.map(str::to_owned),
            resume: resume.map(str::to_owned),
            fork: false,
        };
        let Ok(Resp::Session(sid)) = c.call(create).await else {
            panic!("no session")
        };
        let row = || {
            rig.d
                .store
                .read(|c| sessions::get_session(c, sid))
                .unwrap()
                .unwrap()
        };
        within("the agent to be idle", async {
            while row().status != SessionStatus::Idle {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        let args = rig.b.claude_args();
        for want in [format!("--model={model}"), format!("--effort={effort}")] {
            assert!(args.contains(&want), "{want} not in {args:?}");
        }
        assert_eq!(
            args.contains(&"--resume=u-7".to_string()),
            resume.is_some(),
            "{args:?}"
        );
        assert_eq!(
            (row().model.as_deref(), row().effort.as_deref()),
            (Some(model), Some(effort))
        );
    }
}

/// `SessionCreate { resume }` goes on with an existing Claude conversation: the session carries
/// its uuid, its transcript shows what the file holds before the agent says a word, and one that
/// another Claude has open is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_resumes_an_existing_conversation_with_its_history() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let proj = rig.home().join(".claude/projects/-w");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(
        proj.join("u-9.jsonl"),
        concat!(
            r#"{"type":"user","uuid":"m1","cwd":"/w","message":{"role":"user","content":"list it"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"id":"a1","content":[{"type":"text","text":"one file"}]}}"#,
            "\n",
            r#"{"type":"system","subtype":"turn_duration","durationMs":12}"#,
            "\n",
        ),
    )
    .unwrap();
    let create = |resume: &str| Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: Some(resume.into()),
        fork: false,
    };
    let Ok(Resp::Session(sid)) = c.call(create("u-9")).await else {
        panic!("no session")
    };
    let s = rig
        .d
        .store
        .read(|c| sessions::get_session(c, sid))
        .unwrap()
        .unwrap();
    assert_eq!(s.agent_sid.as_deref(), Some("u-9"));
    let ids: Vec<String> = rig
        .d
        .store
        .read(|c| items::page_items(c, sid, None, 100))
        .unwrap()
        .into_iter()
        .map(|i| i.item_id)
        .collect();
    assert!(ids.contains(&"m1".to_string()), "{ids:?}");
    assert!(ids.contains(&"a1:0".to_string()), "{ids:?}");
    within("the resumed agent to be idle", async {
        loop {
            let s = rig.d.store.read(|c| sessions::get_session(c, sid));
            if s.unwrap().is_some_and(|s| s.status == SessionStatus::Idle) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;

    // a conversation open in another Claude (its process note names our own, live, pid)
    let notes = rig.home().join(".claude/sessions");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(
        notes.join("1.json"),
        format!(
            r#"{{"pid":{},"sessionId":"u-8","kind":"interactive"}}"#,
            std::process::id()
        ),
    )
    .unwrap();
    let refused = c.call(create("u-8")).await.unwrap_err();
    assert_eq!(refused.code, ErrCode::Conflict, "{refused:?}");
    // a fork copies the conversation the first session holds, under an id of its own
    let fork = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: Some("u-9".into()),
        fork: true,
    };
    let Ok(Resp::Session(copy)) = c.call(fork).await else {
        panic!("no fork")
    };
    let get = |sid| rig.d.store.read(|c| sessions::get_session(c, sid));
    let (s, copy) = (get(sid).unwrap().unwrap(), get(copy).unwrap().unwrap());
    assert_eq!(s.agent_sid.as_deref(), Some("u-9"));
    assert!(copy.agent_sid.is_some() && copy.agent_sid != s.agent_sid);
    assert!(copy.label.is_some_and(|l| l.ends_with(" · fork")));
    assert_eq!(copy.model, s.model);
    // a shell cannot resume anything
    let shell = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Shell,
        mode: Mode::Tui,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: Some("u-9".into()),
        fork: false,
    };
    assert_eq!(c.call(shell).await.unwrap_err().code, ErrCode::Bad);
}

/// `Conversations` lists the Claude Code conversations on the machine that no open session holds:
/// one run in a plain terminal shows until a chat takes it over, and again once that chat is closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversations_lists_what_claude_code_ran_until_a_session_holds_it() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let home = rig.home().display().to_string();
    let proj = rig.home().join(".claude/projects/-w");
    std::fs::create_dir_all(&proj).unwrap();
    let typed = serde_json::json!({"type": "user", "uuid": "m1", "cwd": home,
        "message": {"role": "user", "content": "list it"}});
    let title = r#"{"type":"ai-title","aiTitle":"Listing files"}"#;
    std::fs::write(proj.join("u-7.jsonl"), format!("{typed}\n{title}\n")).unwrap();
    let list = || Req::Conversations { limit: 10 };

    let Ok(Resp::Conversations(got)) = c.call(list()).await else {
        panic!("no list")
    };
    let rows: Vec<_> = got
        .iter()
        .map(|c| (c.uuid.as_str(), c.cwd.as_str(), c.title.as_str(), c.open))
        .collect();
    assert_eq!(rows, [("u-7", home.as_str(), "Listing files", false)]);
    assert!(got[0].modified > 0);
    // a chat goes on with it: it is a session now, not a conversation to pick
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: home.clone(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: Some("u-7".into()),
        fork: false,
    };
    let Ok(Resp::Session(sid)) = c.call(create).await else {
        panic!("no session")
    };
    assert_eq!(c.call(list()).await, Ok(Resp::Conversations(Vec::new())));
    // closed, it can be picked again, under the name the chat had
    let label = Some("Renamed in FEMME".to_owned());
    assert_eq!(c.call(Req::SessionLabel { sid, label }).await, Ok(Resp::Ok));
    assert_eq!(c.call(Req::SessionClose { sid }).await, Ok(Resp::Ok));
    let Ok(Resp::Conversations(again)) = c.call(list()).await else {
        panic!("no list")
    };
    let rows: Vec<_> = again
        .iter()
        .map(|c| (c.uuid.as_str(), c.title.as_str()))
        .collect();
    assert_eq!(rows, [("u-7", "Renamed in FEMME")]);
}

/// `PiConversations` lists pi's sessions (the deepseek and inkling chats) like `Conversations`
/// does Claude's, and a headless pi chat resumes one: its history is the chat's transcript, the
/// chat goes by the session's first message, and the session is not listed while the chat holds
/// it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_conversations_resume_into_a_chat_that_shows_the_history() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let home = rig.home().display().to_string();
    let dir = rig.home().join(".pi/agent/sessions/--w--");
    std::fs::create_dir_all(&dir).unwrap();
    let id = "01a20e3a-d3ab-7310-a0b7-7688727031e9";
    let lines = [
        serde_json::json!({"type": "session", "version": 3, "id": id, "cwd": home}),
        serde_json::json!({"type": "model_change", "id": "m1", "parentId": null,
            "provider": "opengateway", "modelId": "deepseek/v4"}),
        serde_json::json!({"type": "message", "id": "u1", "parentId": "m1", "message": {
            "role": "user", "timestamp": 1_795_535_082_644_i64,
            "content": [{"type": "text", "text": "name the colors"}]}}),
        serde_json::json!({"type": "message", "id": "a1", "parentId": "u1", "message": {
            "role": "assistant", "timestamp": 1_795_535_083_000_i64,
            "content": [{"type": "text", "text": "Red, green, blue."}]}}),
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(
        dir.join(format!("2026-11-24T15-44-26-027Z_{id}.jsonl")),
        text,
    )
    .unwrap();
    let list = || Req::PiConversations { limit: 10 };

    let Ok(Resp::PiConversations(got)) = c.call(list()).await else {
        panic!("no list")
    };
    let rows: Vec<_> = got
        .iter()
        .map(|c| (c.uuid.as_str(), c.cwd.as_str(), c.title.as_str(), c.open))
        .collect();
    assert_eq!(rows, [(id, home.as_str(), "name the colors", false)]);
    // Claude's list is not pi's
    assert_eq!(
        c.call(Req::Conversations { limit: 10 }).await,
        Ok(Resp::Conversations(Vec::new()))
    );
    let create = |resume: &str| Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: home.clone(),
        agent: Agent::Pi,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: Some(resume.into()),
        fork: false,
    };
    // a session that is not there
    assert_eq!(c.call(create("nope")).await.unwrap_err().code, ErrCode::Bad);
    let Ok(Resp::Session(sid)) = c.call(create(id)).await else {
        panic!("no session")
    };
    // its history is the transcript
    let Ok(Resp::Page { items, .. }) = c
        .call(Req::TranscriptPage {
            sid,
            before_seq: 0,
            limit: 50,
        })
        .await
    else {
        panic!("no transcript")
    };
    let said: Vec<_> = items.iter().map(|i| (i.kind, i.item_id.as_str())).collect();
    assert!(said.contains(&(ItemKind::UserMessage, "pu1")), "{said:?}");
    assert!(
        said.contains(&(ItemKind::AssistantMessage, "pa1:0")),
        "{said:?}"
    );
    // while the chat holds it: not listed, and not taken twice
    assert_eq!(c.call(list()).await, Ok(Resp::PiConversations(Vec::new())));
    assert_eq!(
        c.call(create(id)).await.unwrap_err().code,
        ErrCode::Conflict
    );
    // closed, it is there again, under the name the chat had
    let label = Some("Colors".to_owned());
    assert_eq!(c.call(Req::SessionLabel { sid, label }).await, Ok(Resp::Ok));
    assert_eq!(c.call(Req::SessionClose { sid }).await, Ok(Resp::Ok));
    let Ok(Resp::PiConversations(again)) = c.call(list()).await else {
        panic!("no list")
    };
    let rows: Vec<_> = again
        .iter()
        .map(|c| (c.uuid.as_str(), c.title.as_str()))
        .collect();
    assert_eq!(rows, [(id, "Colors")]);
}

/// A headless Antigravity chat runs `agy acp` (the fake one): a prompt is echoed into the
/// transcript, a cancel ends a running turn, and a conversation resumes by its session id, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_chat_talks_acp_stops_a_turn_and_resumes_a_conversation() {
    let rig = rig().await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let home = rig.home().display().to_string();
    let create = |resume: Option<&str>| Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: home.clone(),
        agent: Agent::Antigravity,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: resume.map(str::to_owned),
        fork: false,
    };
    let Ok(Resp::Session(sid)) = c.call(create(None)).await else {
        panic!("no session")
    };
    let status = |sid| {
        let s = rig.d.store.read(|c| sessions::get_session(c, sid));
        s.unwrap().map(|s| s.status)
    };
    let idle = |what: &'static str| async move {
        within(what, async {
            loop {
                if status(sid) == Some(SessionStatus::Idle) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
    };
    idle("agy to start").await;
    // it runs; its id comes with the answer to `session/new` (a message waits for that)
    let conversation = within("agy's session id", async {
        loop {
            let row = rig.d.store.read(|c| sessions::get_session(c, sid));
            if let Some(id) = row.unwrap().unwrap().agent_sid {
                break id;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert_eq!(conversation.len(), 36, "{conversation}");

    let say = |text: &str| Req::Prompt {
        sid,
        text: text.into(),
        attachments: vec![],
        how: PromptHow::Queue,
    };
    async fn said(c: &mut Desktop, sid: Sid) -> Vec<(ItemKind, String)> {
        let page = Req::TranscriptPage {
            sid,
            before_seq: 0,
            limit: 50,
        };
        let Ok(Resp::Page { items, .. }) = c.call(page).await else {
            panic!("no transcript")
        };
        items
            .into_iter()
            .map(|i| (i.kind, i.body.unwrap_or_default()))
            .collect()
    }
    assert_eq!(c.call(say("hello")).await, Ok(Resp::Ok));
    within("the echo", async {
        loop {
            let items = said(&mut c, sid).await;
            let has = |kind, text: &str| items.iter().any(|(k, b)| *k == kind && b.contains(text));
            if has(ItemKind::UserMessage, "hello") && has(ItemKind::AssistantMessage, "echo: hello")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    idle("the turn to end").await;

    // a turn that waits for a cancel
    assert_eq!(c.call(say("slow")).await, Ok(Resp::Ok));
    within("the slow turn to run", async {
        while status(sid) != Some(SessionStatus::Working) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert_eq!(c.call(Req::Interrupt { sid }).await, Ok(Resp::Ok));
    idle("the cancel to end the turn").await;

    // a conversation of agy's goes on in a chat of its own, once
    let known = "11111111-2222-4333-8444-555555555555";
    let Ok(Resp::Session(again)) = c.call(create(Some(known))).await else {
        panic!("no resumed session")
    };
    let held = rig
        .d
        .store
        .read(|c| sessions::get_session(c, again))
        .unwrap();
    assert_eq!(held.unwrap().agent_sid.as_deref(), Some(known));
    assert_eq!(
        c.call(create(Some(known))).await.unwrap_err().code,
        ErrCode::Conflict
    );
    // not for a terminal chat
    let tui = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: home.clone(),
        agent: Agent::Antigravity,
        mode: Mode::Tui,
        label: None,
        name: None,
        prompt: None,
        model: None,
        resume: Some(known.into()),
        fork: false,
    };
    assert_eq!(c.call(tui).await.unwrap_err().code, ErrCode::Bad);
}

/// The real `agy` (the one on the developer's PATH, signed in as they are) through the daemon: one
/// tiny prompt on the cheapest model. It costs a model call, so it only runs on request:
/// `cargo test -p femmed --test front real_agy -- --ignored`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "calls the real Antigravity CLI"]
async fn real_agy_answers_a_prompt_through_the_daemon() {
    let real = std::env::var("HOME").expect("HOME");
    let tools = format!("{real}/.local/bin:/usr/bin:/bin");
    let rig = Rig::with_config(false, Waits::default(), |cfg| {
        cfg.home = PathBuf::from(&real);
        cfg.tool_path = Some(tools);
    })
    .await;
    let dev = rig.enroll("laptop");
    let mut c = rig.desktop(&dev, Cursors::default()).await;
    let create = Req::SessionCreate {
        effort: None,
        parent: None,
        cwd: rig.home().display().to_string(),
        agent: Agent::Antigravity,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt: Some("Reply with the single word ok.".into()),
        model: Some("gemini-3.8-flash-low".into()),
        resume: None,
        fork: false,
    };
    let Ok(Resp::Session(sid)) = c.call(create).await else {
        panic!("no session")
    };
    within("the real agy to answer", async {
        loop {
            let page = Req::TranscriptPage {
                sid,
                before_seq: 0,
                limit: 50,
            };
            let Ok(Resp::Page { items, .. }) = c.call(page).await else {
                panic!("no transcript")
            };
            let said = items.iter().any(|i| {
                i.kind == ItemKind::AssistantMessage
                    && i.body
                        .as_deref()
                        .is_some_and(|b| b.to_lowercase().contains("ok"))
            });
            let s = rig.d.store.read(|c| sessions::get_session(c, sid)).unwrap();
            if said && s.is_some_and(|s| s.status == SessionStatus::Idle) {
                println!("{items:#?}");
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await;
}
