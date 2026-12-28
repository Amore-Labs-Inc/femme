//! The user's notes in the store: the migration that brings the table, the feed of changes, and
//! that nothing is ever dropped.

use femme_proto::rpc::Scope;
use femme_store::notes::{get_note, list_notes, newest_rev, notes_since, Note};
use femme_store::{Error, Store};
use rusqlite::Connection;

const A: &str = "01KD0000000000000000000001";
const B: &str = "01KD0000000000000000000002";

fn get(s: &Store, id: &str) -> Note {
    s.read(|c| get_note(c, id)).unwrap().unwrap()
}

fn since(s: &Store, rev: u64, limit: usize) -> (Vec<(String, bool)>, bool) {
    let (notes, more) = s.read(|c| notes_since(c, rev, limit)).unwrap();
    let short = |n: Note| (n.body, n.deleted.is_some());
    (notes.into_iter().map(short).collect(), more)
}

#[test]
fn a_database_from_before_notes_gets_the_table_and_keeps_what_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("femme.db");
    let epoch = {
        let s = Store::open(&path).unwrap();
        s.write(|tx| tx.create_issue("acme/webshop", "older", "", 1))
            .unwrap();
        s.epoch()
    };
    {
        // as version 11 left it
        let c = Connection::open(&path).unwrap();
        c.execute_batch("DROP TABLE notes; PRAGMA user_version = 11;")
            .unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!((s.epoch(), s.rev().unwrap()), (epoch, 1));
    assert_eq!(s.read(newest_rev).unwrap(), 0);
    let made = s.write(|tx| tx.note_create(A, "org:x", "one")).unwrap();
    assert_eq!(made.rev, 2, "from the one counter");
    drop(s);
    let s = Store::open(&path).unwrap();
    assert_eq!(get(&s, A), made);
    let issues = s.read(femme_store::issues::list_issues).unwrap();
    assert_eq!(issues[0].title, "older");
}

#[test]
fn every_change_is_in_the_feed_once_at_its_newest() {
    let s = Store::open_memory().unwrap();
    s.write_at(10, |tx| tx.note_create(A, "chat:a", "one"))
        .unwrap();
    s.write_at(20, |tx| tx.note_create(B, "chat:b", "two\nmore"))
        .unwrap();
    s.write_at(30, |tx| tx.note_save(A, "# One **more**"))
        .unwrap();
    let a = get(&s, A);
    assert_eq!((a.title.as_str(), a.rev), ("One more", 3));
    assert_eq!((a.created, a.updated), (10, 30));
    let all = [("two\nmore".to_owned(), false), (a.body.clone(), false)];
    assert_eq!(since(&s, 0, usize::MAX), (all.to_vec(), false));
    assert_eq!(since(&s, 2, usize::MAX), (all[1..].to_vec(), false));
    // a page holds one at least
    assert_eq!(since(&s, 0, 1), (all[..1].to_vec(), true));
    assert_eq!(since(&s, 3, 1), (Vec::new(), false));
    // the newest change first, and a scope alone
    let ids = |scope| -> Vec<String> {
        let notes = s.read(|c| list_notes(c, scope)).unwrap();
        notes.into_iter().map(|n| n.id).collect()
    };
    assert_eq!(ids(None), [A, B]);
    assert_eq!(ids(Some("chat:b")), [B]);
    // the feed the desktop subscribes to does not carry them
    let global = s.changes_since(Scope::Global, Some(0), usize::MAX).unwrap();
    assert!(global.rows.is_empty());
}

#[test]
fn a_deleted_note_keeps_its_text_and_comes_back() {
    let s = Store::open_memory().unwrap();
    s.write_at(10, |tx| tx.note_create(A, "chat:a", "one"))
        .unwrap();
    let gone = s.write_at(20, |tx| tx.note_mark(A, true)).unwrap();
    assert_eq!((gone.deleted, gone.updated, gone.rev), (Some(20), 10, 2));
    assert!(s.read(|c| list_notes(c, None)).unwrap().is_empty());
    assert_eq!(since(&s, 1, usize::MAX).0, [("one".to_owned(), true)]);
    // years later too
    s.retain(4_000_000_000_000).unwrap();
    assert_eq!(get(&s, A), gone);

    let back = s.write_at(30, |tx| tx.note_mark(A, false)).unwrap();
    assert_eq!((back.deleted, back.body.as_str()), (None, "one"));
    s.write(|tx| tx.note_mark(A, true)).unwrap();
    let saved = s.write(|tx| tx.note_save(A, "one, more")).unwrap();
    assert_eq!(saved.deleted, None, "a save brings it back");
}

#[test]
fn a_note_is_made_once_and_only_a_note_there_is_changes() {
    let s = Store::open_memory().unwrap();
    s.write(|tx| tx.note_create(A, "chat:a", "one")).unwrap();
    let twice = s.write(|tx| tx.note_create(A, "chat:a", "two"));
    assert!(matches!(twice, Err(Error::Exists("note"))));
    assert_eq!(get(&s, A).body, "one");
    let rev = s.rev().unwrap();
    assert!(matches!(
        s.write(|tx| tx.note_save(B, "x")),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        s.write(|tx| tx.note_mark(B, true)),
        Err(Error::NotFound)
    ));
    assert_eq!(s.rev().unwrap(), rev);
}
