//! Which words of a chat's message open the code panel: a file (`internal/config/config.go:24`,
//! `file:///w/a.go`) or a commit (`1bbd415`). Only the look of the text is judged here, as the message
//! is drawn; whether there is such a file or commit is the daemon's to say when it is clicked.

/// The scheme of a link that opens the code panel; what follows is the text to look for.
const SCHEME: &str = "femme-code:";

/// Endings that make a word without a folder a file's name. Others (`sslip.io`, `1.27.5`) are not.
const ENDINGS: &[&str] = &[
    "astro", "bash", "c", "cc", "cfg", "conf", "cpp", "cs", "css", "csv", "dart", "ex", "exs",
    "fish", "go", "gradle", "graphql", "h", "hpp", "html", "ini", "java", "js", "json", "jsonl",
    "jsx", "kt", "lock", "lua", "m", "md", "mdx", "mjs", "mod", "nix", "php", "prisma", "proto",
    "ps1", "py", "rb", "rs", "scala", "scss", "service", "sh", "sql", "sum", "svelte", "svg",
    "swift", "tf", "toml", "ts", "tsx", "txt", "vue", "xml", "yaml", "yml", "zig", "zsh",
];

/// Files that go without an ending.
const NAMES: &[&str] = &[
    "Dockerfile",
    "Makefile",
    "Justfile",
    "Caddyfile",
    "Procfile",
    "LICENSE",
];

/// `path` without a line at its end (`:24`, `:24-31`, `:24:7`, `#L24`).
fn without_line(path: &str) -> &str {
    let mut path = path;
    if let Some((head, tail)) = path.rsplit_once("#L") {
        if !tail.is_empty()
            && tail
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-' || b == b'L')
        {
            path = head;
        }
    }
    for _ in 0..2 {
        match path.rsplit_once(':') {
            Some((head, tail))
                if tail.starts_with(|c: char| c.is_ascii_digit())
                    && tail.bytes().all(|b| b.is_ascii_digit() || b == b'-') =>
            {
                path = head;
            }
            _ => break,
        }
    }
    path
}

/// Whether `word` looks like a commit's hash: 7 to 40 hex digits, letters and numbers both, so that a
/// date or `defaced` is not one.
fn is_commit(word: &str) -> bool {
    (7..=40).contains(&word.len())
        && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && word.bytes().any(|b| b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_lowercase())
}

/// Whether `word` looks like a file's path: with a folder, a name that has an ending; without one, a
/// name whose ending is a source file's.
fn is_file(word: &str) -> bool {
    let path = without_line(word);
    if path.len() > 400
        || path.contains("://")
        || path.contains(|c: char| c.is_whitespace() || "*<>|\"'`{}$()=,;".contains(c))
    {
        return false;
    }
    let (folder, name) = path.rsplit_once('/').map_or(("", path), |(f, n)| (f, n));
    if NAMES.contains(&name) {
        return true;
    }
    let Some((stem, ending)) = name.rsplit_once('.') else {
        return false;
    };
    let ending_ok = (1..=8).contains(&ending.len())
        && ending.bytes().all(|b| b.is_ascii_alphanumeric())
        && !ending.bytes().all(|b| b.is_ascii_digit());
    if folder.is_empty() && !path.starts_with('/') {
        !stem.is_empty() && ENDINGS.contains(&ending)
    } else {
        ending_ok && !folder.split('/').any(|f| f == "...")
    }
}

/// The link of a word in code (`` `config.go` ``), when a click on it opens the code panel.
pub(crate) fn link_of_code(word: &str) -> Option<String> {
    let word = word.trim();
    (is_commit(word) || is_file(word)).then(|| format!("{SCHEME}{word}"))
}

/// The link of a markdown link's address, when it names a file on the box.
pub(crate) fn link_of_address(address: &str) -> Option<String> {
    let file = address
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("file://"));
    (file || link_of_code(address).is_some()).then(|| format!("{SCHEME}{address}"))
}

/// What a link of the two above looks for; `None` for any other address.
pub(crate) fn wanted(link: &str) -> Option<&str> {
    link.strip_prefix(SCHEME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_or_a_commit_of_a_message_is_a_link() {
        for word in [
            "1bbd415",
            "0b20e54",
            "1bbd4150b20e541bbd4150b20e541bbd4150b20e",
            "migrations/001_init.sql",
            "internal/config/config.go:24-31",
            "cmd/server/main.go:12",
            "src/a.rs#L4-L9",
            "src/a.rs:4:7",
            "/home/me/w/go.mod",
            "config.go",
            "go.mod",
            "Makefile",
            "deploy/Dockerfile",
            ".github/workflows/ci.yml",
        ] {
            assert_eq!(
                link_of_code(word).as_deref().and_then(wanted),
                Some(word),
                "{word}"
            );
        }
    }

    #[test]
    fn other_words_in_code_are_not() {
        for word in [
            "go test -race -v ./...",
            "1.27.5",
            "sslip.io",
            "bb-dev.example.org",
            "eu-central-1",
            "sim/cloud",
            "GET /healthz",
            "defaced",
            "20261228",
            "22",
            "users",
            "Someone/Some-small",
            "https://example.org/a.html",
            "./...",
            "std::fs::read",
            "a = b/c.d",
            "",
        ] {
            assert_eq!(link_of_code(word), None, "{word}");
        }
    }

    #[test]
    fn a_file_address_is_a_link_and_a_web_one_is_not_ours() {
        assert_eq!(
            link_of_address("file:///w/a%20b.go")
                .as_deref()
                .and_then(wanted),
            Some("file:///w/a%20b.go")
        );
        assert!(link_of_address("docs/plan.md").is_some());
        assert!(link_of_address("https://example.org/x.html").is_none());
        assert!(link_of_address("javascript:alert(1)").is_none());
        assert_eq!(wanted("https://example.org"), None);
    }
}
