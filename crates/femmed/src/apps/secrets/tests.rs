use super::*;
use std::os::unix::fs::PermissionsExt;

/// A fresh state folder for one test.
fn state(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("femme-apps-secrets-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn masked<'a>(list: &'a [Masked], name: &str) -> &'a Masked {
    list.iter().find(|m| m.name == name).unwrap()
}

const TEXT: &str = "# The shop\nNODE_ENV=production\n\nDB_PASSWORD=hunter2-db\nexport PORT=3000\n";

#[test]
fn env_text_comes_back_byte_for_byte_from_its_parts() {
    let samples = [
        "",
        "\n",
        "A=1",
        "A=1\n",
        "A=1\r\nB=2\r\n# note\r\n\r\nC=3",
        "  export   KEY = spaced value  \n",
        "export=1\nexported=2\n",
        "DUP=one\nX=y\nDUP=two\n",
        "DUP=one\nDUP=two",
        "PEM=\"-----BEGIN KEY-----\nline one\nline two\n-----END KEY-----\"\nAFTER=1\n",
        "PEM=\"-----BEGIN KEY-----\r\nline\r\n-----END KEY-----\"\r\n",
        "OPEN=\"never closes\nB=2\n",
        "ESC=\"a \\\" b\"\nC=\"x\"\n",
        "Q='single'\nE=\nEQ=a=b=c\n",
        "not a line\n=nothing\n 9BAD=1\n#X=1\n",
        "\u{0}starts with nul\n\u{0}\u{0}two\nA=\u{0}\n",
        "lower.case-name=ok\nünïcode=1\nU=ünïcode\n",
    ];
    for text in samples {
        let (vars, layout) = parse(text);
        assert_eq!(render(&layout, &vars), text, "{text:?}");
    }
    // Built from pieces in many orders.
    let parts = [
        "A=1\n",
        "# c\n",
        "\n",
        "B=\"x\ny\"\n",
        "export C = 3\r\n",
        "A=2\n",
        "D=4",
        "\r\n",
    ];
    let mut seed = 7u64;
    for _ in 0..300 {
        let mut text = String::new();
        for _ in 0..6 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            text.push_str(parts[(seed >> 33) as usize % parts.len()]);
        }
        let (vars, layout) = parse(&text);
        assert_eq!(render(&layout, &vars), text, "{text:?}");
    }
}

#[test]
fn parse_takes_values_verbatim_and_the_last_of_a_duplicate() {
    let text = "export K = \"a b\"\nDUP=one\nPEM=\"x\ny\"\nDUP=two\n";
    let (vars, layout) = parse(text);
    assert_eq!(
        vars,
        vec![
            ("K".to_owned(), "\"a b\"".to_owned()),
            ("PEM".to_owned(), "\"x\ny\"".to_owned()),
            ("DUP".to_owned(), "two".to_owned()),
        ]
    );
    // The first DUP stays as a plain line; values are not in the layout.
    assert!(layout.contains("DUP=one\n"));
    assert!(!layout.contains("two") && !layout.contains("a b"));
}

#[test]
fn render_drops_gone_markers_and_adds_new_variables_at_the_end() {
    let (_, layout) = parse("# top\nA=1\nB=2");
    let vars = vec![
        ("B".to_owned(), "20".to_owned()),
        ("C".to_owned(), "3".to_owned()),
    ];
    assert_eq!(render(&layout, &vars), "# top\nB=20\nC=3\n");
}

#[test]
fn the_three_way_compare_says_which_side_changed() {
    let row = |v: Option<&str>, d: Option<&str>, s: Option<&str>| {
        let m = |x: Option<&str>| x.map_or_else(BTreeMap::new, |x| map(&[("N", x)]));
        plan(&m(v), &m(d), &m(s))["N"]
    };
    let (a, b, c) = (Some("a"), Some("b"), Some("c"));
    assert_eq!(row(a, a, a), Step::Same);
    assert_eq!(row(a, b, a), Step::Pull);
    assert_eq!(row(a, None, a), Step::PullRemoval);
    assert_eq!(row(b, a, a), Step::Push);
    assert_eq!(row(None, a, a), Step::PushRemoval);
    assert_eq!(row(b, b, a), Step::Same);
    assert_eq!(row(None, None, a), Step::Same);
    assert_eq!(row(b, c, a), Step::Conflict);
    assert_eq!(row(None, b, a), Step::Conflict);
    assert_eq!(row(b, None, a), Step::Conflict);
    // Never synced.
    assert_eq!(row(None, a, None), Step::Pull);
    assert_eq!(row(a, None, None), Step::Push);
    assert_eq!(row(a, b, None), Step::Conflict);
    assert_eq!(row(a, a, None), Step::Same);
}

/// A made-up value that looks random, built so that no literal in the source does.
fn random_looking(len: usize) -> String {
    let abc = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    (0..len)
        .map(|i| abc[(i * 7 + 3) % abc.len()] as char)
        .collect()
}

#[test]
fn names_and_values_say_whether_a_variable_is_secret() {
    let token = random_looking(32);
    let creds = format!("postgres://app:{}@db.internal:5432/shop", "hunter2");
    let redis = format!("redis://:{}@cache:6379", "hunter2");
    let table: [(&str, &str, bool); 30] = [
        ("DATABASE_URL", &creds, true),
        ("DATABASE_URL", "postgres://db.internal:5432/shop", false),
        ("REDIS_URL", &redis, true),
        ("AWS_ACCESS_KEY_ID", "made-up", true),
        ("AWS_SECRET_ACCESS_KEY", "made-up", true),
        ("AWS_REGION", "eu-north-1", false),
        ("S3_BUCKET_AVATARS", "shop-avatars-prod", false),
        ("RESEND_API_KEY", "made-up", true),
        ("NEXT_PUBLIC_SUPABASE_ANON_KEY", &token, false),
        ("VITE_API_URL", "https://api.example.com", false),
        ("PUBLIC_TOKEN", "made-up", false),
        ("NODE_ENV", "production", false),
        ("PORT", "3000", false),
        ("APP_URL", "https://shop.example.com", false),
        ("BETTER_AUTH_SECRET", "made-up", true),
        ("LIVEKIT_URL", "wss://live.example.com", false),
        ("ADMIN_EMAIL", "admin@example.com", false),
        ("DRY_RUN", "false", false),
        ("WHATSAPP_VERIFY_TOKEN", "made-up", true),
        ("linkedin_client_secret", "made-up", true),
        ("github_pat", &token, true),
        ("SESSION_SECRET", "made-up", true),
        ("TURNSTILE_SITE_KEY", "made-up", true),
        ("DAILY_CAP", "200", false),
        ("MAIL_FROM", "Shop <noreply@example.com>", false),
        ("BEDROCK_REGION", "us-east-1", false),
        ("GOOGLE_APPLICATION_CREDENTIALS", "/app/creds.json", true),
        ("SENTRY_DSN", "https://abc@sentry.example.com/1", true),
        ("SMTP_PASS", "hunter2", true),
        ("WEBHOOK_SALT", &token, true),
    ];
    for (name, value, want) in table {
        assert_eq!(looks_secret(name, value), want, "{name}");
    }
}

#[test]
fn an_import_lists_secrets_masked_and_plain_values_open() {
    let s = state("import");
    let steps = absorb(&s, "shop", TEXT).unwrap();
    assert!(steps.values().all(|st| *st == Step::Pull));
    let list = list(&s, "shop").unwrap();
    assert_eq!(list.len(), 3);
    let db = masked(&list, "DB_PASSWORD");
    assert!(db.secret && db.value.is_none());
    assert_eq!((db.len, db.state, db.has_prev), (10, "synced", false));
    let env = masked(&list, "NODE_ENV");
    assert_eq!(env.value.as_deref(), Some("production"));
    assert_eq!(
        get(&s, "shop", "DB_PASSWORD").unwrap().as_deref(),
        Some("hunter2-db")
    );
    assert_eq!(env_text(&s, "shop").unwrap(), TEXT);
    // Absorbing the same text again changes nothing.
    assert!(absorb(&s, "shop", TEXT)
        .unwrap()
        .values()
        .all(|st| *st == Step::Same));
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn put_keeps_the_old_value_and_undo_puts_it_back() {
    let s = state("undo");
    absorb(&s, "shop", TEXT).unwrap();
    put(&s, "shop", "DB_PASSWORD", "s3cr3t-value", None).unwrap();
    let l = list(&s, "shop").unwrap();
    let db = masked(&l, "DB_PASSWORD");
    assert_eq!((db.state, db.has_prev, db.secret), ("to push", true, true));
    assert_eq!(undo(&s, "shop").unwrap(), vec!["DB_PASSWORD"]);
    assert_eq!(
        get(&s, "shop", "DB_PASSWORD").unwrap().as_deref(),
        Some("hunter2-db")
    );
    assert_eq!(
        masked(&list(&s, "shop").unwrap(), "DB_PASSWORD").state,
        "synced"
    );
    // A new variable is guessed, and undoing it takes it away.
    put(&s, "shop", "NEW_TOKEN", "s3cr3t-value", None).unwrap();
    assert!(masked(&list(&s, "shop").unwrap(), "NEW_TOKEN").secret);
    undo(&s, "shop").unwrap();
    assert_eq!(get(&s, "shop", "NEW_TOKEN").unwrap(), None);
    assert!(put(&s, "shop", "BAD NAME", "x", None).is_err());
    assert!(set_flag(&s, "shop", "NODE_ENV", true).unwrap());
    assert!(masked(&list(&s, "shop").unwrap(), "NODE_ENV")
        .value
        .is_none());
    assert!(!set_flag(&s, "shop", "NOPE", true).unwrap());
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn a_removal_is_a_tombstone_until_pushed() {
    let s = state("remove");
    absorb(&s, "shop", TEXT).unwrap();
    assert!(remove(&s, "shop", "DB_PASSWORD").unwrap());
    assert!(!remove(&s, "shop", "DB_PASSWORD").unwrap());
    let l = list(&s, "shop").unwrap();
    assert_eq!(masked(&l, "DB_PASSWORD").state, "removed, to push");
    let text = env_text(&s, "shop").unwrap();
    assert_eq!(
        text,
        "# The shop\nNODE_ENV=production\n\nexport PORT=3000\n"
    );
    let steps = absorb(&s, "shop", TEXT).unwrap();
    assert_eq!(steps["DB_PASSWORD"], Step::PushRemoval);
    pushed(&s, "shop").unwrap();
    assert!(list(&s, "shop")
        .unwrap()
        .iter()
        .all(|m| m.name != "DB_PASSWORD"));
    assert!(absorb(&s, "shop", &text)
        .unwrap()
        .values()
        .all(|st| *st == Step::Same));
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn a_change_in_dokploy_is_pulled_with_the_old_value_kept() {
    let s = state("pull");
    absorb(&s, "shop", TEXT).unwrap();
    let edited = TEXT.replace("hunter2-db", "hunter3-db") + "ADDED=1\n";
    let steps = absorb(&s, "shop", &edited).unwrap();
    assert_eq!(steps["DB_PASSWORD"], Step::Pull);
    assert_eq!(steps["ADDED"], Step::Pull);
    assert_eq!(
        get(&s, "shop", "DB_PASSWORD").unwrap().as_deref(),
        Some("hunter3-db")
    );
    assert!(masked(&list(&s, "shop").unwrap(), "DB_PASSWORD").has_prev);
    let mut undone = undo(&s, "shop").unwrap();
    undone.sort();
    assert_eq!(undone, vec!["ADDED", "DB_PASSWORD"]);
    assert_eq!(
        get(&s, "shop", "DB_PASSWORD").unwrap().as_deref(),
        Some("hunter2-db")
    );
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn a_conflict_stays_until_resolved() {
    let s = state("conflict");
    absorb(&s, "shop", TEXT).unwrap();
    put(&s, "shop", "DB_PASSWORD", "vault-side", None).unwrap();
    let theirs = TEXT.replace("hunter2-db", "dokploy-side");
    for _ in 0..2 {
        assert_eq!(
            absorb(&s, "shop", &theirs).unwrap()["DB_PASSWORD"],
            Step::Conflict
        );
        assert_eq!(
            get(&s, "shop", "DB_PASSWORD").unwrap().as_deref(),
            Some("vault-side")
        );
    }
    resolve(&s, "shop", "DB_PASSWORD", Some("dokploy-side"), true).unwrap();
    assert_eq!(
        absorb(&s, "shop", &theirs).unwrap()["DB_PASSWORD"],
        Step::Push
    );
    put(&s, "shop", "DB_PASSWORD", "vault-again", None).unwrap();
    let other = TEXT.replace("hunter2-db", "dokploy-again");
    assert_eq!(
        absorb(&s, "shop", &other).unwrap()["DB_PASSWORD"],
        Step::Conflict
    );
    resolve(&s, "shop", "DB_PASSWORD", Some("dokploy-again"), false).unwrap();
    assert_eq!(
        get(&s, "shop", "DB_PASSWORD").unwrap().as_deref(),
        Some("dokploy-again")
    );
    assert_eq!(
        absorb(&s, "shop", &other).unwrap()["DB_PASSWORD"],
        Step::Same
    );
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn a_push_writes_the_layout_back_with_new_values() {
    let s = state("push");
    absorb(&s, "shop", TEXT).unwrap();
    put(&s, "shop", "DB_PASSWORD", "s3cr3t-value", None).unwrap();
    put(&s, "shop", "EXTRA", "1", Some(false)).unwrap();
    let text = env_text(&s, "shop").unwrap();
    assert_eq!(
        text,
        "# The shop\nNODE_ENV=production\n\nDB_PASSWORD=s3cr3t-value\nexport PORT=3000\nEXTRA=1\n"
    );
    pushed(&s, "shop").unwrap();
    assert!(list(&s, "shop")
        .unwrap()
        .iter()
        .all(|m| m.state == "synced"));
    assert!(absorb(&s, "shop", &text)
        .unwrap()
        .values()
        .all(|st| *st == Step::Same));
    assert_eq!(env_text(&s, "shop").unwrap(), text);
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn only_secrets_are_scrubbed_with_their_old_values_too() {
    let s = state("all");
    absorb(
        &s,
        "shop",
        "DB_PASSWORD=\"hunter2-db\"\nNODE_ENV=production\n",
    )
    .unwrap();
    put(&s, "shop", "DB_PASSWORD", "s3cr3t-value", None).unwrap();
    let all = all_values(&s).unwrap();
    let has = |v: &str| all.contains(&("shop/DB_PASSWORD".to_owned(), v.to_owned()));
    assert!(has("s3cr3t-value") && has("\"hunter2-db\"") && has("hunter2-db"));
    assert!(all.iter().all(|(l, _)| l == "shop/DB_PASSWORD"));
    let empty = state("all-empty");
    assert!(all_values(&empty).unwrap().is_empty());
    let _ = fs::remove_dir_all(&empty);
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn the_file_holds_no_value_in_the_clear_and_is_private() {
    let s = state("disk");
    absorb(&s, "shop", TEXT).unwrap();
    put(&s, "shop", "DB_PASSWORD", "s3cr3t-value", None).unwrap();
    let bytes = fs::read(file(&s)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    for v in ["hunter2-db", "s3cr3t-value", "production", "The shop"] {
        assert!(!text.contains(v), "{v}");
    }
    let mode = fs::metadata(file(&s)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // A value moved to another variable does not open.
    let mut whole = read(&s).unwrap();
    let env = whole.apps.get_mut("shop").unwrap();
    let moved = env.vars["DB_PASSWORD"].clone();
    env.vars.insert("NODE_ENV".to_owned(), moved);
    keys::write_private(&file(&s), &serde_json::to_vec(&whole).unwrap()).unwrap();
    assert!(get(&s, "shop", "NODE_ENV").is_err());
    let _ = fs::remove_dir_all(&s);
}

#[test]
fn changes_from_many_threads_all_land() {
    let s = state("threads");
    std::thread::scope(|t| {
        for i in 0..8 {
            let s = &s;
            t.spawn(move || put(s, "shop", &format!("V{i}"), "hunter2-x", None).unwrap());
        }
    });
    assert_eq!(list(&s, "shop").unwrap().len(), 8);
    let _ = fs::remove_dir_all(&s);
}
