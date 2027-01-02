//! `stamp`: whether a file a page shows was written since.

use super::*;

#[tokio::test]
async fn any_file_the_chat_may_read_has_a_stamp_that_changes_with_it() {
    let b = Box::new();
    let desk = b.home.join("desk");
    std::fs::create_dir(&desk).unwrap();
    let sid = b.chat("desk", &desk, None).to_string();
    let of = |path| [("sid", sid.as_str()), ("path", path)];

    // No repository anywhere, and not in the chat's own folder either.
    std::fs::write(b.home.join("the report.md"), "one").unwrap();
    let whole = b.home.join("the report.md").display().to_string();
    let first = b.good("stamp", &of(&whole)).await;
    assert!(first["stamp"].is_string(), "{first}");
    assert_eq!(b.good("stamp", &of("~/the report.md")).await, first);

    std::fs::write(b.home.join("the report.md"), "one and two").unwrap();
    assert_ne!(b.good("stamp", &of(&whole)).await, first);

    assert_eq!(b.status("stamp", &of("gone.md")).await, 404);
    assert_eq!(b.status("stamp", &of("/etc/hostname")).await, 400);
    assert_eq!(b.status("stamp", &of("../the report.md")).await, 400);
    assert_eq!(b.status("stamp", &of("")).await, 400);

    // Nothing of a file outside home, by a link in it either, and not whether there is one.
    let outside = b.home.parent().unwrap().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("there.md"), "mine").unwrap();
    std::os::unix::fs::symlink(&outside, desk.join("way out")).unwrap();
    std::os::unix::fs::symlink(outside.join("there.md"), desk.join("out.md")).unwrap();
    for path in ["way out/there.md", "out.md"] {
        assert_eq!(b.status("stamp", &of(path)).await, 400, "{path}");
    }
    let asked = ["there.md", "nothing.md"].map(|n| outside.join(n).display().to_string());
    let there = b.get("stamp", &of(&asked[0])).await;
    assert_eq!(there, b.get("stamp", &of(&asked[1])).await);
    assert_eq!(there.0, 400);
}
