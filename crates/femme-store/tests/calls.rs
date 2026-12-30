//! The model calls in the store: the table older daemons do not mind, one row a call however often and
//! from wherever it is read.

use femme_proto::state::{Agent, Attention, Mode, Session, SessionStatus};
use femme_proto::{Id, Sid};
use femme_store::calls::{calls_since, engine, has_calls, ModelCall};
use femme_store::Store;
use rusqlite::Connection;

fn chat(s: &Store) -> Sid {
    let row = Session {
        id: Id::new(),
        handle: String::new(),
        rev: 0,
        name: None,
        owner: "board".into(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        cwd: "/work/acme".into(),
        label: None,
        agent_sid: None,
        model: None,
        status: SessionStatus::Idle,
        attention: Attention::None,
        created: 1,
        closed: None,
        permission: None,
        context: None,
        effort: None,
        goal: None,
        bg_tasks: Vec::new(),
        parent: None,
    };
    s.write(|tx| tx.insert_session(&row)).unwrap().id
}

fn call(sid: Sid, id: &str, at: i64, live: bool) -> ModelCall {
    ModelCall {
        id: id.into(),
        sid,
        at,
        live,
        engine: engine(Agent::Claude).into(),
        model: "claude-opus-5-6".into(),
        effort: None,
        calls: 1,
        api_ms: Some(9000),
        ttft_ms: live.then_some(1000),
        decode_ms: live.then_some(8000),
        decode_tokens: live.then_some(900),
        output: 900,
        thinking: Some(100),
        input: 2,
        cache_read: 50_000,
        cache_write: 700,
    }
}

#[test]
fn a_call_counts_once_and_the_live_one_stays() {
    let s = Store::open_memory().unwrap();
    let sid = chat(&s);
    let rev = s.rev().unwrap();
    let put = |c: &[ModelCall]| s.write(|tx| tx.put_calls(c)).unwrap();
    let old = [call(sid, "a", 10, false), call(sid, "b", 20, false)];
    assert_eq!(put(&old), 2);
    assert_eq!(
        put(&old),
        0,
        "a second reading of the transcripts adds nothing"
    );
    assert_eq!(put(&[call(sid, "a", 11, true)]), 1);
    assert_eq!(
        put(&[call(sid, "a", 12, true), call(sid, "a", 10, false)]),
        0
    );
    let all = s.read(|c| calls_since(c, 0)).unwrap();
    assert_eq!(all, [call(sid, "a", 11, true), call(sid, "b", 20, false)]);
    assert_eq!(s.read(|c| calls_since(c, 12)).unwrap().len(), 1);
    assert_eq!(s.rev().unwrap(), rev, "nothing for the clients to fetch");
}

#[test]
fn a_database_from_before_gets_the_table_and_an_older_daemon_opens_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("femme.db");
    drop(Store::open(&path).unwrap());
    let c = Connection::open(&path).unwrap();
    c.execute_batch("DROP TABLE model_calls").unwrap();
    assert!(!has_calls(&c).unwrap());
    drop(c);
    let s = Store::open(&path).unwrap();
    assert!(s.read(has_calls).unwrap());
    // one from before refuses a version above 11
    let version: i64 = s
        .read(|c| Ok(c.pragma_query_value(None, "user_version", |r| r.get(0))?))
        .unwrap();
    assert_eq!(version, 11);
}
