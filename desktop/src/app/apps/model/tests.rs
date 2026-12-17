//! The apps card's rules, against `fixture.json`.

use super::*;

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn list() -> List {
    parse_list(&fixture()["list"].to_string()).unwrap()
}

#[test]
fn the_list_is_read_and_an_app_without_an_id_is_left_out() {
    let l = list();
    assert_eq!(l.problems, vec!["mail: could not be reached"]);
    assert!(l.apps.iter().all(|a| !a.id.is_empty()));
    let ex = l.apps.iter().find(|a| a.id == "acme-site").unwrap();
    assert_eq!(ex.place, "web1");
    assert_eq!(ex.org, "Acme");
    assert_eq!(ex.env_vars, Some(6));
    assert!(ex.in_use && !ex.admin_cli);
    assert!(parse_list("{}").is_err());
    assert!(parse_list("nope").is_err());
}

#[test]
fn apps_group_by_org_else_by_where_and_how_femme_apps_last() {
    let l = list();
    let g = grouped(&l.apps, Show::All, "");
    let names: Vec<&str> = g.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Acme",
            "Globex Inc",
            "AWS machines",
            "box2 · services",
            "web1 · Dokploy",
            "FEMME apps"
        ]
    );
    let acme = &g[0].1;
    let ids: Vec<&str> = acme.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, vec!["acme-site", "boardgame", "survey"]);
}

#[test]
fn in_use_hides_the_rest_and_the_counts_say_both() {
    let l = list();
    let (in_use, all) = counts(&l.apps);
    assert_eq!((in_use, all), (7, 9));
    let shown: usize = grouped(&l.apps, Show::InUse, "")
        .iter()
        .map(|(_, a)| a.len())
        .sum();
    assert_eq!(shown, in_use);
}

#[test]
fn the_filter_looks_at_names_places_and_domains() {
    let l = list();
    let ids = |f: &str| -> Vec<String> {
        grouped(&l.apps, Show::All, f)
            .into_iter()
            .flat_map(|(_, a)| a.into_iter().map(|a| a.id.clone()))
            .collect()
    };
    assert_eq!(ids("ACADEMY"), vec!["acme-site"]);
    assert_eq!(ids("  stalw "), vec!["stalwart"]);
    assert_eq!(ids("box2"), vec!["wilo-flume"]);
    assert!(ids("zzz").is_empty());
    assert_eq!(ids("").len(), 9);
}

#[test]
fn a_status_is_a_mark_and_a_word() {
    for s in [
        "up",
        "down",
        "stopped",
        "error",
        "deploying",
        "scheduled",
        "unreachable",
    ] {
        let m = mark(s);
        assert_eq!(m.word, s);
        assert_ne!(m.glyph, "·");
    }
    assert_eq!(mark("").word, "unknown");
    assert_eq!(mark("weird").word, "weird");
    assert_eq!(mark("weird").tone, Tone::Unknown);
}

#[test]
fn a_detail_has_its_actions_and_its_delete_plan() {
    let d = parse_detail(&fixture()["detail"]["acme-site"].to_string()).unwrap();
    assert_eq!(d.actions, vec!["deploy", "redeploy", "restart", "stop"]);
    let plan = d.delete.clone().unwrap();
    assert!(plan.volumes);
    assert_eq!(plan.what.len(), 3);
    assert_eq!(admin_line(&d), None);
    assert!(d.notes.starts_with("One Next.js app"));
    let s = parse_detail(&fixture()["detail"]["stalwart"].to_string()).unwrap();
    assert_eq!(s.delete, None);
    assert_eq!(
        admin_line(&s).as_deref(),
        Some("admin CLI: stalwart-cli (in container)")
    );
    // `delete: {}` without a sentence is no delete row either.
    let odd = parse_detail(r#"{"id": "x", "delete": {"what": []}}"#).unwrap();
    assert_eq!(odd.delete, None);
}

#[test]
fn delete_needs_the_sentence_exactly() {
    let plan = DeletePlan {
        sentence: "delete survey for good".into(),
        what: vec![],
        volumes: false,
    };
    assert!(may_delete("delete survey for good", &plan));
    for typed in [
        "",
        "delete survey for good ",
        " delete survey for good",
        "Delete survey for good",
        "delete survey for goo",
    ] {
        assert!(!may_delete(typed, &plan), "{typed:?}");
    }
    let empty = DeletePlan::default();
    assert!(!may_delete("", &empty));
    let body: Value = serde_json::from_str(&delete_body("delete survey for good", true)).unwrap();
    assert_eq!(body["confirm"], "delete survey for good");
    assert_eq!(body["volumes"], true);
}

#[test]
fn env_keeps_no_secret_value_and_counts_conflicts() {
    let env = parse_env(&fixture()["env"].to_string()).unwrap();
    assert!(env.imported);
    let db = env.vars.iter().find(|v| v.name == "DATABASE_URL").unwrap();
    assert!(db.secret && db.value.is_none());
    // A secret whose answer carried a value anyway keeps none.
    let leaky =
        parse_env(r#"{"vars": [{"name": "K", "secret": true, "value": "s3cr3t-v4lue"}]}"#).unwrap();
    assert_eq!(leaky.vars[0].value, None);
    assert!(!format!("{leaky:?}").contains("s3cr3t"));
    let node = env.vars.iter().find(|v| v.name == "NODE_ENV").unwrap();
    assert_eq!(node.value.as_deref(), Some("production"));
    assert_eq!(conflicts(&env), 1);
    assert_eq!(env_state(&env), "conflict: 1");
    assert_eq!(state_word("to_push").as_deref(), Some("to push"));
    assert_eq!(state_word("synced"), None);
    let calm = Env {
        imported: true,
        vars: vec![Var {
            name: "A".into(),
            state: "synced".into(),
            ..Var::default()
        }],
    };
    assert_eq!(env_state(&calm), "in sync");
}

#[test]
fn events_come_newest_first_as_one_line_each() {
    let ev = parse_events(&fixture()["events"].to_string()).unwrap();
    assert!(ev.windows(2).all(|w| w[0].rev > w[1].rev));
    let e = Event {
        rev: 1,
        ts: "2026-12-16T15:42:00Z".into(),
        kind: "deploy_failed".into(),
        detail: "push to main".into(),
    };
    assert_eq!(
        event_line(&e, 0),
        "12-16 15:42 deploy failed (push to main)"
    );
    assert_eq!(
        event_line(&e, 3 * 3600),
        "12-16 18:42 deploy failed (push to main)"
    );
    assert_eq!(civil(0), (1970, 1, 1));
    assert_eq!(civil(20_804), (2026, 12, 17));
}

#[test]
fn a_reveal_failure_does_not_repeat_the_answer() {
    assert_eq!(parse_revealed(r#"{"value": "abc"}"#).unwrap(), "abc");
    let e = parse_revealed(r#"{"valu": "s3cr3t-v4lue"}"#).unwrap_err();
    assert!(!e.contains("s3cr3t"));
}

#[test]
fn bodies_and_paths() {
    assert_eq!(seg("a b/c"), "a%20b%2Fc");
    assert_eq!(app_path("acme-site", "/env"), "/api/apps/acme-site/env");
    assert_eq!(events_path("x"), "/api/apps/events?app=x&last=20");
    let b: Value = serde_json::from_str(&env_body("A", "1", None, true)).unwrap();
    assert!(b.get("secret").is_none());
    let b: Value = serde_json::from_str(&env_body("A", "1", Some(true), false)).unwrap();
    assert_eq!(b["secret"], true);
    assert_eq!(b["deploy"], false);
    assert!(valid_name("DATABASE_URL") && valid_name("_X1"));
    assert!(!valid_name("") && !valid_name("1A") && !valid_name("lower"));
    assert_eq!(parse_done(r#"{"done": "restarted"}"#), "restarted");
    assert_eq!(parse_done("junk"), "done");
}

#[test]
fn errors_read_plainly_and_an_old_daemon_is_named() {
    let e = answer(Ok(Resp::BoardApi {
        status: 403,
        body: r#"{"error": "only a device"}"#.into(),
    }))
    .unwrap_err();
    assert_eq!(e.status, Some(403));
    assert_eq!(e.why, "only a device");
    let old = answer(Ok(Resp::BoardApi {
        status: 404,
        body: r#"{"error": "not an apps route"}"#.into(),
    }))
    .unwrap_err();
    assert!(old.why.starts_with("daemon too old"));
    let older = answer(Err("Bad: path must be under /api/accounts".into())).unwrap_err();
    assert!(older.why.starts_with("daemon too old"));
    assert_eq!(
        answer(Ok(Resp::BoardApi {
            status: 500,
            body: String::new()
        }))
        .unwrap_err()
        .why,
        "HTTP 500"
    );
}

#[test]
fn the_status_line_says_where_and_when() {
    let l = list();
    let ex = l.apps.iter().find(|a| a.id == "acme-site").unwrap();
    let at = crate::accounts::clock::parse_iso("2026-12-17T13:33:30Z").unwrap();
    assert_eq!(
        status_line(ex, at + 86_400),
        "● up · web1 · deployed 1d ago"
    );
}

#[test]
fn domain_and_flag_bodies() {
    let b: Value = serde_json::from_str(&domain_body("a.example", Some(80), None)).unwrap();
    assert_eq!(b["host"], "a.example");
    assert_eq!(b["port"], 80);
    assert!(b.get("service").is_none());
    let b: Value = serde_json::from_str(&domain_body("a.example", None, Some("web"))).unwrap();
    assert!(b.get("port").is_none());
    assert_eq!(b["service"], "web");
    assert_eq!(flag_body(false), r#"{"secret":false}"#);
    assert_eq!(sync_body("pull"), r#"{"side":"pull"}"#);
    assert_eq!(parse_port(""), Ok(None));
    assert_eq!(parse_port(" 80 "), Ok(Some(80)));
    assert!(
        parse_port("0").is_err() && parse_port("http").is_err() && parse_port("70000").is_err()
    );
    assert!(valid_host("femme-canary.example.org"));
    assert!(!valid_host("localhost") && !valid_host("a b.org") && !valid_host(".a.org"));
    assert!(!valid_host("https://a.org"));
}

#[test]
fn a_compose_app_asks_which_service() {
    assert_eq!(
        services_asked("which service gets it? one of: web, worker."),
        Some(vec!["web".to_owned(), "worker".to_owned()])
    );
    assert_eq!(services_asked("only Dokploy apps have domains"), None);
    assert_eq!(services_asked("which service gets it? one of: "), None);
}

#[test]
fn a_write_says_how_the_app_took_it() {
    let b = r#"{"written": ["A"], "pulled": [], "applied": "restart"}"#;
    assert_eq!(parse_applied(b).as_deref(), Some("restart"));
    assert_eq!(
        parse_applied(r#"{"written": ["A"], "applied": null}"#),
        None
    );
    assert_eq!(parse_applied("junk"), None);
}

#[test]
fn a_femme_app_is_called_that_and_not_unknown() {
    let town = App {
        source: "femme".into(),
        ..Default::default()
    };
    let m = mark_of(&town);
    assert_eq!((m.glyph, m.word.as_str()), ("", "FEMME app"));
    assert!(status_line(&town, 0).starts_with("FEMME app"));
    // Anything else with no status is still unknown, and a FEMME app with one shows it.
    assert_eq!(mark_of(&App::default()).word, "unknown");
    let up = App {
        source: "femme".into(),
        status: "up".into(),
        ..Default::default()
    };
    assert_eq!(mark_of(&up).word, "up");
}
