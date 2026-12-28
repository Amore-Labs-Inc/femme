//! What is not shown even inside a chat's repository: files that hold keys and passwords, by their
//! names and in every commit, and whatever git is told to ignore.

use std::path::{Path, PathBuf};

use super::{blocking, git, no, place, Said};

/// Whether a file by this path is one that holds secrets.
pub(super) fn is_secret(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", &path));
    const DIRS: [&str; 4] = [".ssh", ".gnupg", ".aws", ".kube"];
    if dirs.split('/').any(|d| DIRS.contains(&d)) {
        return true;
    }
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    // `.env.example` is there to be read
    if ["example", "sample", "template", "dist"].contains(&ext) {
        return false;
    }
    const NAMES: [&str; 14] = [
        ".envrc",
        ".netrc",
        "_netrc",
        ".npmrc",
        ".pypirc",
        ".pgpass",
        ".git-credentials",
        ".htpasswd",
        "credentials",
        "secrets",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
    ];
    const KEYS: [&str; 11] = [
        "env", "pem", "key", "p8", "p12", "pfx", "ppk", "jks", "keystore", "kdbx", "tfvars",
    ];
    // the data, not the code that reads it
    let data = ["json", "yml", "yaml", "toml", "ini", "txt", "tfstate"].contains(&ext);
    let kinds = [
        "secret",
        "credential",
        ".credential",
        "client_secret",
        "service-account",
        "service_account",
    ];
    NAMES.contains(&name)
        || KEYS.contains(&ext)
        || ext == "tfstate"
        || name.starts_with(".env.")
        || data && kinds.iter().any(|k| name.starts_with(k))
}

/// Why the file on the disk is not shown: `secret` or `ignored`; `None` when it may be.
pub(super) async fn why(root: &Path, path: &str) -> Said<Option<&'static str>> {
    let (r, p) = (root.to_owned(), path.to_owned());
    // under the name it has when the links on the way are followed
    let Some(real) = blocking(move || own(&r, &p)).await? else {
        return Ok(is_secret(path).then_some("secret"));
    };
    let Some(real) = real.to_str() else {
        return no(400, "path: not UTF-8");
    };
    if is_secret(path) || is_secret(real) {
        return Ok(Some("secret"));
    }
    // `./`: a name that starts with `:` would be more than a name
    let real = format!("./{real}");
    let out = git::run(root, &["check-ignore", "-q", "--", &real], b"").await?;
    match out.code {
        Some(1) => Ok(None),
        Some(0) => Ok(Some("ignored")),
        // it does not say, so it is not shown
        _ => out.good().map(|_| Some("ignored")),
    }
}

/// `path` from the top, links on the way resolved. One in a repository inside this one is refused:
/// that one has its own list of what it ignores.
fn own(root: &Path, path: &str) -> Said<Option<PathBuf>> {
    let Some(at) = place::on_disk(root, path)? else {
        return Ok(None);
    };
    let dirs = at.ancestors().skip(1).take_while(|a| *a != root);
    if dirs.into_iter().any(place::is_top) {
        return no(
            400,
            "path: that file belongs to a repository inside this one",
        );
    }
    Ok(at.strip_prefix(root).ok().map(Path::to_owned))
}
