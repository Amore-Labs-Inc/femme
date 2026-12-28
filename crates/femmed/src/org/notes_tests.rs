//! The user's notes stay out of everything an agent is given (docs/notes.md).

use super::switch_tests::{Pair, WHO};
use super::*;

/// Every text under `dir`.
fn texts(dir: &Path, out: &mut Vec<String>) {
    for f in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        match f.file_type().unwrap() {
            t if t.is_dir() => texts(&f.path(), out),
            t if t.is_file() => out.extend(std::fs::read_to_string(f.path())),
            _ => {}
        }
    }
}

#[tokio::test]
async fn no_agent_is_handed_a_note() {
    let p = Pair::new();
    let desk = p.desk();
    for (n, scope) in [format!("org:{WHO}"), "org:desk".into()].iter().enumerate() {
        let id = format!("private-{n}");
        let body = format!("quokka{n}\nthe second line of quokka");
        let v = json!({ "id": id, "scope": scope, "body": body }).to_string();
        let (status, _) = crate::notes::call(&p.d, "POST", "/api/notes", &v).await;
        assert_eq!(status, 200);
    }
    // alone, both in a round, and the other one caught up on what was said
    p.turn_to("opus").await;
    p.say("what do my notes say").await;
    p.opus.nth(1).await;
    p.opus.answers("I have not seen any");
    p.round_answered("an idea").await;
    p.turn_to("astra").await;
    p.say("and you").await;
    p.astra.nth(2).await;

    let all = [&p.opus, &p.astra, &desk].map(|l| l.got());
    let handed = all.iter().flatten();
    let mut said: Vec<String> = handed
        .flat_map(|g| [Some(g.text.clone()), g.before.clone()])
        .flatten()
        .collect();
    assert!(said.len() >= 4, "{said:?}");
    // the seats' folders and instructions, the org, the logs
    p.d.org.read(|st| {
        for person in &st.people {
            for s in &person.seats {
                people::furnish(&p.d.org, person, s, &st.people).unwrap();
            }
        }
    });
    texts(&p.d.org.root, &mut said);
    let state = p.dir.path().join("state");
    let files = std::fs::read_dir(state).unwrap().map(|f| f.unwrap().path());
    let files = files.filter(|f| !f.to_string_lossy().contains("femme.db"));
    said.extend(files.filter_map(|f| std::fs::read_to_string(f).ok()));
    assert!(said.iter().any(|t| t.contains("NOTEBOOK.md")));
    for text in said {
        let clean = !text.contains("quokka") && !text.contains("private-");
        assert!(clean, "{text}");
    }
}
