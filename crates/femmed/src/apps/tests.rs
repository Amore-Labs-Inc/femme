use std::os::unix::fs::PermissionsExt;

use femme_proto::rpc::KeyOp;

use super::*;

/// A fresh folder for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("femme-apps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn found(kind: &str, host: &str, name: &str, status: &str) -> Found {
    Found {
        kind: kind.to_owned(),
        host: host.to_owned(),
        name: name.to_owned(),
        status: status.to_owned(),
        ..Found::default()
    }
}

#[test]
fn only_the_apps_routes_are_ours() {
    for ours in [
        "/api/apps",
        "/api/apps?all=1",
        "/api/apps/exposure-ai",
        "/api/apps/adopt",
    ] {
        assert!(is_ours(ours), "{ours}");
    }
    assert!(!is_ours("/api/appstore") && !is_ours("/api/team/tasks"));
    assert_eq!(feature("GET", "/api/apps"), None);
    assert_eq!(feature("patch", "/api/apps/x"), Some("apps: change"));
}

#[test]
fn a_dokploy_app_takes_its_containers_and_is_down_without_one() {
    let mut container = found("docker", "darkosxl", "web-abc", "up");
    container.rx_bytes = Some(5_000_000);
    container.image = "web-abc:latest".to_owned();
    let all = vec![
        found("dokploy", "darkosxl", "web-abc", "up"),
        found("dokploy", "darkosxl", "gone-xyz", "up"),
        found("dokploy", "darkosxl", "idle-xyz", "stopped"),
        container,
        found("docker", "darkosxl", "arena-score", "up"),
        found("docker", "agentbox", "web-abc", "up"),
    ];
    let listed = ["darkosxl".to_owned(), "agentbox".to_owned()];
    let got = fold(all.clone(), &listed);
    let status = |kind: &str, host: &str, name: &str| {
        let f = got
            .iter()
            .find(|f| f.kind == kind && f.host == host && f.name == name);
        f.map(|f| (f.status.clone(), f.rx_bytes))
    };
    assert_eq!(
        status("dokploy", "darkosxl", "web-abc"),
        Some(("up".to_owned(), Some(5_000_000)))
    );
    assert_eq!(
        status("dokploy", "darkosxl", "gone-xyz"),
        Some(("down".to_owned(), None))
    );
    assert_eq!(
        status("dokploy", "darkosxl", "idle-xyz"),
        Some(("stopped".to_owned(), None))
    );
    // Its container is the app's now; a lone container and another host's stay apps.
    assert_eq!(status("docker", "darkosxl", "web-abc"), None);
    assert!(status("docker", "darkosxl", "arena-score").is_some());
    assert!(status("docker", "agentbox", "web-abc").is_some());
    // Docker could not be read on the host: what Dokploy says stands.
    let unread = fold(all, &[]);
    let gone = unread.iter().find(|f| f.name == "gone-xyz").unwrap();
    assert_eq!(gone.status, "up");
}

#[test]
fn a_manifest_finds_its_app_and_the_rest_get_ids_from_their_names() {
    let mut mail = Manifest {
        id: "mail-server".to_owned(),
        ..Manifest::default()
    };
    mail.source = manifest::Source {
        kind: "dokploy".to_owned(),
        host: "darkosxl".to_owned(),
        name: "stalwart-ekh7qq".to_owned(),
    };
    let lost = Manifest {
        id: "platform".to_owned(),
        ..Manifest::default()
    };
    let named = |name: &str, label: &str| Found {
        label: label.to_owned(),
        ..found("dokploy", "darkosxl", name, "up")
    };
    let apps = join(
        vec![mail, lost],
        vec![
            named("stalwart-ekh7qq", "stalwart"),
            named("tinkertech-platform-znnaq1", "platform"),
            named("yc-q4zlca", "YC Applications"),
            found("docker", "agentbox", "wilo-flume", "up"),
            Found {
                label: "Image: small web UI".to_owned(),
                ..found("systemd", "agentbox", "imagegen", "up")
            },
            found("aws-ec2", "aws:us-east-1", "bench", "stopped"),
            found("aws-ec2", "aws:us-east-2", "bench", "stopped"),
        ],
    );
    let ids: Vec<(&str, bool, bool)> = apps
        .iter()
        .map(|a| (a.id.as_str(), a.manifest.is_some(), a.found.is_some()))
        .collect();
    assert_eq!(
        ids,
        vec![
            // Two machines with one name tag are both there.
            ("bench", false, true),
            ("bench-2", false, true),
            // A unit is called by its name; its description is its title.
            ("imagegen", false, true),
            ("mail-server", true, true),
            // The manifest `platform` names nothing that was found, and keeps its id.
            ("platform", true, false),
            ("tinkertech-platform-znnaq1", false, true),
            ("wilo-flume", false, true),
            ("yc-applications", false, true),
        ]
    );
    let now = Utc::now();
    assert_eq!(
        apps[4].json(now, false, &traffic::Usage::default())["status"],
        "not found"
    );
    assert_eq!(
        apps[7].json(now, true, &traffic::Usage::default())["title"],
        "YC Applications"
    );
}

/// A home with a hosts file that looks nowhere, and a fresh look kept in the state folder.
fn kept(name: &str, apps: &[Found]) -> (PathBuf, PathBuf) {
    let root = scratch(name);
    let (home, state) = (root.join("home"), root.join("state"));
    let dir = manifest::dir(&home);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("hosts.toml"),
        "[host.box]\ndocker = false\nservices = false\ncaddy = false\n",
    )
    .unwrap();
    std::fs::create_dir_all(state.join("apps")).unwrap();
    let snap = Snapshot {
        at: Utc::now().to_rfc3339(),
        found: apps.to_vec(),
        problems: Vec::new(),
    };
    std::fs::write(cache(&state), serde_json::to_vec(&snap).unwrap()).unwrap();
    (home, state)
}

#[tokio::test]
async fn the_command_lists_shows_adopts_and_keeps_notes() {
    let mut web = found("dokploy", "darkosxl", "web-abc", "up");
    web.label = "exposure-ai".to_owned();
    web.rx_bytes = Some(998_000_000);
    web.domains = vec![
        "exposureai.org".to_owned(),
        "academy.exposureai.org".to_owned(),
    ];
    web.env_names = vec!["DATABASE_URL".to_owned()];
    let mut old = found("dokploy", "darkosxl", "old-xyz", "stopped");
    old.label = "ispark".to_owned();
    old.created = "2026-01-01T00:00:00Z".to_owned();
    let (home, state) = kept("cli", &[web, old]);
    let ask = |ask| cli(&home, &state, ask);

    let list = ask(Ask::List {
        all: false,
        fresh: false,
        json: false,
    })
    .await
    .unwrap();
    assert_eq!(
        list,
        "exposure-ai  up  darkosxl  up, 998 MB received since start  exposureai.org +1"
    );
    let every = ask(Ask::List {
        all: true,
        fresh: false,
        json: false,
    })
    .await
    .unwrap();
    assert!(
        every.contains("ispark       stopped  darkosxl  not in use"),
        "{every}"
    );

    let page = ask(Ask::Show {
        id: "exposure-ai".to_owned(),
        json: false,
    })
    .await
    .unwrap();
    assert!(page.contains("admin CLI: none (no admin CLI)"), "{page}");
    assert!(page.contains("env (1): DATABASE_URL") && page.contains("manifest: none yet"));
    assert!(ask(Ask::Show {
        id: "nope".to_owned(),
        json: false
    })
    .await
    .is_err());

    let adopted = ask(Ask::Adopt).await.unwrap();
    assert!(adopted.starts_with("wrote 2 manifests"), "{adopted}");
    assert_eq!(
        ask(Ask::Adopt).await.unwrap(),
        "every app found has a manifest"
    );
    let dir = manifest::dir(&home);
    assert!(dir.join("exposure-ai.toml").exists() && dir.join("ispark.toml").exists());

    let id = || "exposure-ai".to_owned();
    ask(Ask::Notes {
        id: id(),
        set: Some("One Next.js app.".to_owned()),
        append: None,
    })
    .await
    .unwrap();
    let notes = ask(Ask::Notes {
        id: id(),
        set: None,
        append: Some("DB is Aurora.".to_owned()),
    })
    .await
    .unwrap();
    assert_eq!(notes, "One Next.js app.\nDB is Aurora.");
    assert_eq!(
        ask(Ask::Notes {
            id: id(),
            set: None,
            append: None
        })
        .await
        .unwrap(),
        notes
    );
    let edited = ask(Ask::Edit {
        id: id(),
        fields: vec![
            "admin.cli=exposure-admin".to_owned(),
            "org=Exposure".to_owned(),
        ],
    })
    .await
    .unwrap();
    assert!(
        edited.contains("admin CLI: exposure-admin (container)")
            && edited.contains("org: Exposure")
    );
    assert!(ask(Ask::Edit {
        id: id(),
        fields: vec!["id=other".to_owned()]
    })
    .await
    .is_err());

    ask(Ask::New {
        id: "town".to_owned(),
    })
    .await
    .unwrap();
    assert!(ask(Ask::New {
        id: "town".to_owned()
    })
    .await
    .is_err());
    assert!(ask(Ask::New {
        id: "Bad Id".to_owned()
    })
    .await
    .is_err());
    let doctor = ask(Ask::Doctor).await.unwrap();
    // `--fresh` looked again and the hosts file looks nowhere: the manifests name nothing.
    assert!(
        doctor.starts_with("3 apps, 0 in use, 0 without a manifest"),
        "{doctor}"
    );
    assert!(doctor.contains("! exposure-ai: its manifest names dokploy web-abc on darkosxl"));
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

#[tokio::test]
async fn without_a_hosts_file_nothing_is_looked_at() {
    let root = scratch("nohosts");
    let list = cli(
        &root.join("home"),
        &root.join("state"),
        Ask::List {
            all: true,
            fresh: true,
            json: false,
        },
    )
    .await
    .unwrap();
    assert!(
        list.starts_with("no apps") && list.contains("hosts.toml: no machine is looked at"),
        "{list}"
    );
    assert!(!cache(&root.join("state")).exists());
    let _ = std::fs::remove_dir_all(root);
}

/// The whole look, against a fake `ssh` that answers as Dokploy's panel and Docker would.
#[tokio::test]
async fn a_look_asks_the_panel_and_docker_over_ssh_and_no_value_is_kept() {
    let root = scratch("look");
    let (home, state) = (root.join("home"), root.join("state"));
    let dir = manifest::dir(&home);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        dir.join("hosts.toml"),
        "[host.prod]\nssh = \"prod\"\ndokploy = \"http://127.0.0.1:3000\"\ndokploy_key = \"FAKE_DOKPLOY\"\nservices = false\ncaddy = false\n",
    )
    .unwrap();
    crate::keys::apply(
        &state,
        KeyOp::Put {
            name: "FAKE_DOKPLOY".to_owned(),
            about: String::new(),
            value: "panel-key-123".to_owned(),
        },
    )
    .unwrap();
    let mark = "--femme-apps-next--";
    std::fs::write(
        root.join("projects"),
        format!("[{{\"name\":\"P\",\"environments\":[{{\"applications\":[{{\"applicationId\":\"a1\"}}],\"compose\":[]}}]}}]\n200\n{mark}\n"),
    )
    .unwrap();
    std::fs::write(
        root.join("ones"),
        format!("{{\"applicationId\":\"a1\",\"name\":\"shop\",\"appName\":\"shop-abc\",\"applicationStatus\":\"done\",\"createdAt\":\"2020-01-01T00:00:00Z\",\"env\":\"TOKEN=s3cr3t-value\\n\",\"domains\":[{{\"host\":\"shop.example\"}}],\"deployments\":[]}}\n200\n{mark}\n"),
    )
    .unwrap();
    std::fs::write(
        root.join("docker"),
        "{\"Names\":\"shop-abc.1.x\",\"Image\":\"shop-abc:latest\",\"State\":\"running\",\"CreatedAt\":\"2020-01-02 00:00:00 +0000 UTC\",\"Labels\":\"com.docker.swarm.service.name=shop-abc\",\"Ports\":\"\"}\n--femme-apps-stats--\n{\"Name\":\"shop-abc.1.x\",\"NetIO\":\"12MB / 3MB\",\"MemUsage\":\"50MiB / 1GiB\"}\n",
    )
    .unwrap();
    // The fake: the last argument is the script; the panel's key must have come on stdin.
    let fake = root.join("ssh");
    std::fs::write(
        &fake,
        "#!/bin/sh\nhere=$(dirname \"$0\")\nfor last; do :; done\ncase \"$last\" in\n*curl*) cfg=$(cat)\n  case \"$cfg\" in *panel-key-123*) ;; *) echo no key >&2; exit 9;; esac\n  case \"$cfg\" in *project.all*) cat \"$here/projects\";; *) cat \"$here/ones\";; esac;;\n*docker*) cat \"$here/docker\";;\n*) exit 8;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("FEMME_APPS_SSH", &fake);

    let list = cli(
        &home,
        &state,
        Ask::List {
            all: true,
            fresh: true,
            json: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        list,
        "shop  up  prod  up, 12.0 MB received since start  shop.example"
    );
    let kept = std::fs::read_to_string(cache(&state)).unwrap();
    assert!(
        kept.contains("TOKEN") && !kept.contains("s3cr3t-value") && !kept.contains("panel-key-123")
    );
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_second_look_writes_down_what_happened_and_the_days_traffic() {
    let root = scratch("log");
    let (home, state) = (root.join("home"), root.join("state"));
    let mut web = found("docker", "box", "web", "up");
    web.rx_bytes = Some(1_000);
    let look = |at: &str, f: &Found| Snapshot {
        at: at.to_owned(),
        found: vec![f.clone()],
        problems: Vec::new(),
    };
    let first = look("2026-12-17T09:00:00+00:00", &web);
    log(&home, &state, None, &first);
    assert!(
        events::read(&state, 0, 10).is_empty(),
        "the first look says nothing"
    );
    let mut later = web.clone();
    later.status = "stopped".to_owned();
    later.rx_bytes = Some(4_000);
    log(
        &home,
        &state,
        Some(&first),
        &look("2026-12-17T09:02:00+00:00", &later),
    );

    let (status, body) = call(&home, &state, "GET", "/api/apps/events?since=0&last=5", "").await;
    let got: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status, 200);
    assert_eq!(got["events"][0]["app"], "web");
    assert_eq!(got["events"][0]["kind"], "stopped");
    let text = cli(
        &home,
        &state,
        Ask::Events {
            last: 5,
            json: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(text, "2026-12-17 09:02  web  stopped  was up");
    let usage = traffic::Usage::load(&state);
    assert_eq!(usage.received(&traffic::key(&web), "2026-12-17"), 3_000);
    // A machine that could not be read this time: its apps are not called removed.
    let unread = Snapshot {
        at: "2026-12-17T09:04:00+00:00".to_owned(),
        found: Vec::new(),
        problems: vec!["box: Docker: no answer in 45 s".to_owned()],
    };
    log(&home, &state, Some(&first), &unread);
    assert_eq!(events::read(&state, 0, 10).len(), 1);
    let _ = std::fs::remove_dir_all(root);
}
