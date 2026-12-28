use std::path::Path;

use super::filing::{named, pairs, unmarked};
use super::people::{chat, furnish, instructions, seat_everyone};
use super::rounds::parse;
use super::*;

fn state() -> State {
    let mut st = State::default();
    seat_everyone(&mut st.people);
    st
}

#[test]
fn an_answer_is_cut_into_lines_the_user_can_pick() {
    let (roast, pitch) = parse(
        "## Counterpoint\n- the sidebar already\n  shows this\n\n## Pitch\n- one button\n* and a key\n",
    );
    assert_eq!(roast, ["the sidebar already shows this"]);
    assert_eq!(pitch, ["one button", "and a key"]);
    // bold headings, and paragraphs instead of bullets
    let (roast, pitch) =
        parse("**Counterpoint:**\nToo slow.\n\n**Pitch**\nCache it.\n\nThen measure.");
    assert_eq!(roast, ["Too slow."]);
    assert_eq!(pitch, ["Cache it.", "Then measure."]);
}

#[test]
fn an_idea_that_holds_has_no_counterpoint() {
    for none in ["none", "- none", "None.", "- *none*", "- No counterpoint."] {
        let (roast, pitch) = parse(&format!("## Counterpoint\n{none}\n## Pitch\n- do it"));
        assert!(roast.is_empty(), "{none}: {roast:?}");
        assert_eq!(pitch, ["do it"]);
    }
    // one that only starts with the word is one
    let (roast, _) = parse("## Counterpoint\n- none of the phones can draw this\n## Pitch\n- x");
    assert_eq!(roast.len(), 1);
}

#[test]
fn a_draft_before_the_answer_is_left_out() {
    let twice = "## Counterpoint\n- draft\n## Pitch\n- draft\n(fine.)## Counterpoint\n- real\n## Pitch\n- go";
    assert_eq!(parse(twice), (vec!["real".into()], vec!["go".into()]));
}

#[test]
fn an_answer_without_headings_is_all_pitch() {
    let (roast, pitch) = parse("- first\n- second");
    assert!(roast.is_empty());
    assert_eq!(pitch, ["first", "second"]);
}

fn round() -> Round {
    let side = |roast: &str, pitch: &str| json!({"state": "ready", "roast": [roast], "pitch": [pitch, "more"], "shot": ["hit"]});
    serde_json::from_value(json!({
        "id": "01MAMJNSMNQCRFREE9MTK3F9AB", "person": "femme", "text": "an idea", "at": 1,
        "stage": "blind", "sides": {"opus": side("a", "b"), "astra": side("c", "d")},
        "same": [], "kept": [], "winner": null, "notes": []
    }))
    .unwrap()
}

#[test]
fn a_blind_round_shows_who_is_ready_and_nothing_they_said() {
    let mut r = round();
    let v = r.shown();
    assert_eq!(v["sides"]["opus"]["state"], "ready");
    assert_eq!(v["sides"]["opus"]["roast"], json!([]));
    assert_eq!(v["sides"]["astra"]["pitch"], json!([]));
    assert!(!v.to_string().contains("seen"));
    r.stage = serde_json::from_value(json!("open")).unwrap();
    assert_eq!(r.shown()["sides"]["astra"]["pitch"][0], "d");
}

#[test]
fn a_shot_is_held_back_until_both_are_in() {
    let mut r = round();
    r.stage = serde_json::from_value(json!("fight")).unwrap();
    let thinking = serde_json::from_value(json!("thinking")).unwrap();
    r.sides.get_mut("astra").unwrap().state = thinking;
    let v = r.shown();
    assert_eq!(v["sides"]["opus"]["shot"], json!([]));
    // the first answers stay on show
    assert_eq!(v["sides"]["opus"]["pitch"][0], "b");
}

#[test]
fn the_file_keeps_filing_and_adds_who_is_new() {
    let dir = tempfile::tempdir().unwrap();
    let org = Org::load(dir.path(), dir.path());
    let sid = Sid::new();
    org.change(|st| {
        st.people.retain(|p| p.id != "cola");
        st.people[0].area = "what it said last month".into();
        st.people[0].seats[0].sid = Some(sid);
        st.filed.insert(sid, "femme".into());
    });
    let again = Org::load(dir.path(), dir.path());
    again.read(|st| {
        assert_eq!(st.filed.get(&sid).map(String::as_str), Some("femme"));
        // the roster says what a person is about, the file who sits there
        assert_ne!(st.people[0].area, "what it said last month");
        assert_eq!(st.people[0].seats[0].sid, Some(sid));
        assert!(st.person("cola").is_some());
        assert_eq!(st.people.iter().filter(|p| p.top).count(), 1);
    });
}

/// Desk was an Opus. A file from then keeps its chat, which sits in the folder of its key, and takes
/// the rest from the roster; a new chat there is Neon's.
#[test]
fn desk_is_neon_now_and_keeps_its_chat_and_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let org = Org::load(dir.path(), dir.path());
    let sid = Sid::new();
    org.change(|st| {
        let s = &mut st.people[0].seats[0];
        let was = ["Opus", "desk-opus", "#d97757", "claude opus"].map(String::from);
        [s.name, s.look, s.color, s.pick] = was;
        (s.effort, s.sid) = (Some("medium".into()), Some(sid));
    });
    let again = Org::load(dir.path(), dir.path());
    let desk = again.read(|st| st.person("desk").unwrap().clone());
    let [s] = &desk.seats[..] else {
        panic!("one seat: {:?}", desk.seats)
    };
    assert_eq!((s.key.as_str(), s.sid), ("opus", Some(sid)));
    let shown = [&s.name, &s.look, &s.color];
    assert_eq!(shown, ["Neon", "desk-neon", "#8e75f0"]);

    let new = chat(&again, dir.path(), &desk, s).unwrap();
    assert_eq!(new.agent, femme_proto::state::Agent::Antigravity);
    assert_eq!(new.model.as_deref(), Some("gemini-4-neon-xhigh"));
    assert!(new.cwd.ends_with("/desk/opus"), "{}", new.cwd);
    assert_eq!(new.label.as_deref(), Some("Desk"));
}

/// The others' heads are named after person and key.
#[test]
fn only_desk_has_a_look_of_its_own() {
    for p in &state().people {
        for s in &p.seats {
            let own = s.look != format!("{}-{}", p.id, s.key);
            assert_eq!(own, p.id == "desk", "{}", s.look);
            assert_eq!(s.name.to_lowercase() != s.key, p.id == "desk", "{}", s.name);
        }
    }
}

#[test]
fn a_file_that_does_not_read_is_put_aside() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("org.json"), "{ half").unwrap();
    let org = Org::load(dir.path(), dir.path());
    org.change(|_| ());
    let bad = std::fs::read_to_string(dir.path().join("org.json.bad")).unwrap();
    assert_eq!(bad, "{ half");
}

#[test]
fn a_spawned_chat_belongs_where_its_parent_does() {
    let mut st = state();
    let (boss, worker, helper, stray) = (Sid::new(), Sid::new(), Sid::new(), Sid::new());
    assert!(!st.in_use());
    let at = st.people.iter().position(|p| p.id == "inference").unwrap();
    st.people[at].seats[0].sid = Some(boss);
    assert!(st.in_use());
    let parent = |s: Sid| {
        [(worker, boss), (helper, worker)]
            .iter()
            .find(|(c, _)| *c == s)
            .map(|(_, p)| *p)
    };
    assert_eq!(st.person_of(boss, parent), Some("inference"));
    assert_eq!(st.person_of(helper, parent), Some("inference"));
    assert_eq!(st.person_of(stray, parent), None);
    // filed by hand wins over the parent
    st.filed.insert(worker, "cola".into());
    assert_eq!(st.person_of(helper, parent), Some("cola"));
    // a loop in the data ends
    assert_eq!(st.person_of(stray, Some), None);
}

#[test]
fn the_small_models_answers_are_read_strictly() {
    let st = state();
    assert_eq!(named(&st, " Cola.\n").as_deref(), Some("cola"));
    assert_eq!(named(&st, "none"), None);
    assert_eq!(named(&st, "I think it is femme").as_deref(), Some("femme"));
    assert_eq!(named(&st, "none, or maybe femme"), None);
    assert_eq!(named(&st, "either femme or cola"), None);
    assert_eq!(pairs("A0=B1, A1=B0", 2, 2), [(0, 1), (1, 0)]);
    assert_eq!(pairs("A0=B7 none B1=A0", 2, 2), []);
}

#[test]
fn a_moved_message_leaves_its_mark_behind() {
    assert_eq!(unmarked("[round k3f9ab]\nfix it\nnow"), "fix it\nnow");
    assert_eq!(unmarked("fix it\nnow"), "fix it\nnow");
    let moved = "[round k3f9ab] quick\nfix it\n\n(FEMME: the user was moved here from chat x)";
    assert_eq!(unmarked(moved), "fix it");
}

#[test]
fn a_co_lead_is_told_about_rounds_and_a_single_manager_is_not() {
    let st = state();
    let book = Path::new("/home/x/org/femme/NOTEBOOK.md");
    let of = |id: &str| {
        let p = st.person(id).unwrap();
        instructions(p, &p.seats[0], &st.people, book)
    };
    let femme = of("femme");
    assert!(femme.contains("[round …]") && femme.contains("disagree for the sake of it"));
    assert!(femme.contains("`cola` (Coca-Cola)") && !femme.contains("- `femme`"));
    assert!(!of("cola").contains("[round …]"));
    assert!(of("inference").contains("never a Claude"));
    let accountant = of("accountant");
    assert!(accountant.contains("only Qwen") && accountant.contains("stays empty"));
    assert!(accountant.contains("marked as partial"));
    // the model there is an uncensored one: what it must not do comes before everything else
    let never = accountant.find("never make up evidence").unwrap();
    assert!(never < accountant.find("whose is it?").unwrap());
    assert!(!of("cola").contains("above all"));
}

#[test]
fn a_seats_folder_takes_the_editing_tools_away_in_both_harnesses() {
    let dir = tempfile::tempdir().unwrap();
    let mut org = Org::load(dir.path(), dir.path());
    org.root = dir.path().join("org");
    let st = state();
    let p = st.person("accountant").unwrap();
    furnish(&org, p, &p.seats[0], &st.people).unwrap();
    let rules = |file: &str| -> serde_json::Value {
        let at = org.root.join("accountant/qwen").join(file);
        serde_json::from_str(&std::fs::read_to_string(at).unwrap()).unwrap()
    };
    let (claude, qwen) = (rules(".claude/settings.json"), rules(".qwen/settings.json"));
    for r in [&claude, &qwen] {
        let deny = r["permissions"]["deny"].as_array().unwrap();
        assert!(["Edit", "Write", "Agent"]
            .iter()
            .all(|t| deny.contains(&json!(t))));
    }
    // Qwen asks before a command; a manager's own ones go through, and only those
    let allow = qwen["permissions"]["allow"].as_array().unwrap();
    assert!(allow.contains(&json!("Bash(femmed spawn *)")));
    assert!(allow
        .iter()
        .all(|a| a.as_str().unwrap().starts_with("Bash(femmed ")));
    for private in ["keys", "apps", "*"] {
        assert!(!allow
            .iter()
            .any(|a| a.as_str().unwrap().contains(&format!("femmed {private}"))));
    }
    assert!(claude["permissions"].get("allow").is_none());
    // one memory for all of the user's Qwen chats: not for a manager
    assert_eq!(qwen["memory"]["enableManagedAutoMemory"], json!(false));
}

/// On Antigravity a hook refuses every tool that is not on the manager's list, also one nobody has
/// heard of. Every seat has the file: a chat can be switched to Antigravity by hand.
#[test]
fn every_seat_has_the_hook_that_refuses_what_a_manager_may_not_use() {
    let dir = tempfile::tempdir().unwrap();
    let mut org = Org::load(dir.path(), dir.path());
    org.root = dir.path().join("org");
    let people = org.read(|st| st.people.clone());
    let mut files = std::collections::BTreeSet::new();
    for p in &people {
        for s in &p.seats {
            furnish(&org, p, s, &people).unwrap();
            let at = org.root.join(&p.id).join(&s.key);
            files.insert(std::fs::read_to_string(at.join(".agents/hooks.json")).unwrap());
        }
        assert!(!org.root.join(&p.id).join(".agents").exists());
    }
    assert!(!org.root.join(".agents").exists());
    assert_eq!(files.len(), 1);
    let v: serde_json::Value = serde_json::from_str(files.first().unwrap()).unwrap();
    let rule = &v["manager"]["PreToolUse"][0];

    let refused = |tool: &str| {
        let mut grep = std::process::Command::new("grep")
            .args(["-qE", rule["matcher"].as_str().unwrap()])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        writeln!(grep.stdin.take().unwrap(), "{tool}").unwrap();
        grep.wait().unwrap().success()
    };
    for t in people::ANTIGRAVITY_TOOLS {
        assert!(!refused(t), "{t}");
        // a longer or a shorter name is another tool
        assert!(
            refused(&format!("{t}s")) && refused(&t[..t.len() - 1]),
            "{t}"
        );
    }
    let others = [
        "write_file",
        "edit_file",
        "invoke_subagent",
        "define_subagent",
        "manage_subagents",
        "send_message",
        "swarm",
        "schedule",
        "run_workflow",
        "delete_file",
        "notebook_edit",
        "mcp_x_read_file",
        "call_mcp_tool",
        "a_tool_of_tomorrow",
        "x",
        "_",
    ];
    for t in others {
        assert!(refused(t), "{t}");
    }

    // what the harness gets when it runs the command as it stands in the file
    let out = std::process::Command::new("sh")
        .args(["-c", rule["hooks"][0]["command"].as_str().unwrap()])
        .output()
        .unwrap();
    let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(out.status.success());
    assert_eq!(said["decision"], "deny");
    assert!(said["reason"].as_str().unwrap().contains("femmed spawn"));
}

#[test]
fn a_seats_folder_is_told_from_a_place_to_work_in() {
    let dir = tempfile::tempdir().unwrap();
    let mut org = Org::load(dir.path(), dir.path());
    org.root = dir.path().join("org");
    let people = org.read(|st| st.people.clone());
    let p = &people[0];
    furnish(&org, p, &p.seats[0], &people).unwrap();
    let seat = org.root.join(&p.id).join(&p.seats[0].key);
    std::fs::create_dir_all(org.root.join("work/repo")).unwrap();
    std::fs::create_dir_all(dir.path().join("repo")).unwrap();
    assert!(seat_in(&org.root, &seat) && seat_in(&org.root, &seat.join(".claude")));
    for free in ["org", "org/work", "org/work/repo", "repo"] {
        assert!(!seat_in(&org.root, &dir.path().join(free)), "{free}");
    }
}

#[test]
fn files_are_uploads_or_paths() {
    let hex = "0f".repeat(32);
    let v = json!({"files": ["/tmp/a.png", {"name": "b.png", "blob": hex}]});
    let (blobs, paths) = files(&v).unwrap();
    assert_eq!(paths, ["/tmp/a.png"]);
    assert_eq!(blobs[0].blob, [15u8; 32]);
    for bad in ["zz".repeat(32), "0f".into(), "é".repeat(32)] {
        assert!(files(&json!({"files": [{"name": "x", "blob": bad}]})).is_err());
    }
}

#[test]
fn only_its_own_paths_are_the_orgs() {
    assert!(is_ours("/api/org") && is_ours("/api/org?since=1") && is_ours("/api/org/say"));
    assert!(!is_ours("/api/organs"));
    assert_eq!(feature("POST", "/api/org/fight"), Some("org: fight"));
    assert_eq!(feature("GET", "/api/org"), None);
}

#[test]
fn a_round_the_user_worked_with_is_not_thrown_away() {
    let mut r = round();
    assert!(r.untouched());
    r.kept.push("opus:pitch:0".into());
    assert!(!r.untouched());
}

#[test]
fn a_round_opened_early_is_still_looked_over_once_both_are_in() {
    let stage = |s: &str| serde_json::from_value(json!(s)).unwrap();
    let mut r = round();
    r.sides.get_mut("astra").unwrap().state = serde_json::from_value(json!("thinking")).unwrap();
    assert!(!r.all_in());
    r.stage = stage("open"); // a peek
    assert!(!r.all_in());
    r.sides.get_mut("astra").unwrap().state = serde_json::from_value(json!("ready")).unwrap();
    assert!(r.all_in());
    r.stage = stage("fight");
    assert!(!r.all_in());
}

/// An app that knows the org at 0 waits too; one that knows nothing yet is answered at once.
#[test]
fn a_question_is_held_from_any_revision() {
    assert_eq!(super::holds("since=0&wait=25"), Some((0, 25)));
    assert_eq!(super::holds("wait=90&since=7"), Some((7, super::WAIT_MAX)));
    assert_eq!(super::holds("wait=25"), None);
    assert_eq!(super::holds(""), None);
}
