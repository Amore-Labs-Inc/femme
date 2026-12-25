//! Stamps the binary with the commit it was built from: `env!("FEMME_COMMIT")`, a short sha.
//!
//! The sources, in order: the `FEMME_COMMIT` environment variable (the PC's updater builds from
//! `git archive`, so there is no `.git` to ask, and passes the commit it extracted), else
//! `git rev-parse --short HEAD`, else `dev`. The menu compares it with the commit the box runs.
//!
//! It also embeds the org chart's heads: whatever `assets/org/*.txt` there is, so a head that is
//! drawn later needs no line of code (`src/org/head.rs`), and its scenes the same way: every folder
//! of `assets/scenes` (`src/org/scene.rs`).

use std::path::Path;
use std::process::Command;

/// A short sha is seven characters; a full one from the environment is cut to that.
const SHORT: usize = 7;

fn main() {
    println!("cargo:rerun-if-env-changed=FEMME_COMMIT");
    let commit = from_env().or_else(from_git).unwrap_or_else(|| "dev".into());
    println!("cargo:rustc-env=FEMME_COMMIT={commit}");
    embed_heads();
    embed_scenes();
}

/// Writes `$OUT_DIR/org_scenes.rs`: for every folder of `assets/scenes` its name and its files, each
/// with its name. Only what a scene is made of: its `scene.json` and pictures.
fn embed_scenes() {
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it");
    let out = std::env::var("OUT_DIR").expect("cargo sets it");
    let dir = Path::new(&root).join("assets/scenes");
    println!("cargo:rerun-if-changed={}", dir.display());
    let sorted = |dir: &Path| {
        let mut all: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .collect();
        all.sort();
        all
    };
    let mut code = String::from("&[\n");
    for scene in sorted(&dir).iter().filter(|p| p.is_dir()) {
        let name = scene.file_name().and_then(|n| n.to_str());
        code += &format!("    ({:?}, &[\n", name.expect("a plain name"));
        for file in sorted(scene) {
            let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name == "scene.json" || name.ends_with(".png") {
                code += &format!("        ({name:?}, include_bytes!({file:?}).as_slice()),\n");
            }
        }
        code += "    ]),\n";
    }
    code += "]\n";
    std::fs::write(Path::new(&out).join("org_scenes.rs"), code).expect("write the scenes");
}

/// Writes `$OUT_DIR/org_heads.rs`: a slice of `(name, text)` for every `assets/org/*.txt`.
fn embed_heads() {
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it");
    let out = std::env::var("OUT_DIR").expect("cargo sets it");
    let dir = Path::new(&root).join("assets/org");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    files.sort();
    let entries: String = files
        .iter()
        .filter_map(|p| Some((p.file_stem()?.to_str()?, p.to_str()?)))
        .map(|(name, path)| format!("    ({name:?}, include_str!({path:?})),\n"))
        .collect();
    let code = format!("&[\n{entries}]\n");
    std::fs::write(Path::new(&out).join("org_heads.rs"), code).expect("write the heads");
}

/// The environment's commit, when it is set and looks like one.
fn from_env() -> Option<String> {
    let v = std::env::var("FEMME_COMMIT").ok()?;
    let v = v.trim();
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(v[..v.len().min(SHORT)].to_ascii_lowercase());
    }
    // Not a sha (a tag, `local`): taken as it is when it is plain text.
    is_word(v).then(|| v.to_owned())
}

/// Letters, digits and `._-` only: it ends up in a `cargo:` line and in the UI.
fn is_word(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 32
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `git rev-parse --short=7 HEAD` in the crate's directory, and the files that move HEAD watched.
fn from_git() -> Option<String> {
    let sha = git(&["rev-parse", &format!("--short={SHORT}"), "HEAD"])?;
    watch_head();
    is_word(&sha).then_some(sha)
}

/// Rerun when HEAD moves: a branch switch changes `HEAD`, a commit on the branch changes the ref
/// file it names (or `packed-refs` after a gc). `--git-path` also finds them in a linked worktree,
/// where `.git` is a file and HEAD lives under the main repository's `worktrees/<name>`.
fn watch_head() {
    let mut paths = Vec::new();
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        if let Ok(text) = std::fs::read_to_string(&head) {
            if let Some(name) = text.trim().strip_prefix("ref: ") {
                paths.extend(git(&["rev-parse", "--git-path", name]));
            }
        }
        paths.push(head);
    }
    paths.extend(git(&["rev-parse", "--git-path", "packed-refs"]));
    for p in paths.iter().filter(|p| Path::new(p).exists()) {
        println!("cargo:rerun-if-changed={p}");
    }
}

/// One line of `git <args>`'s output, `None` when git is missing, fails or says nothing.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let line = text.trim();
    (out.status.success() && !line.is_empty()).then(|| line.to_owned())
}
