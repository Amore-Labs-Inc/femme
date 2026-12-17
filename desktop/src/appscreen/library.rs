//! Which library an app's screen is, and loading it.
//!
//! The daemon says where the library is (`screen.lib` on the app's page, as its manifest
//! wrote it). The path is one on this machine, which may not be the daemon's: it is checked
//! here, and what is wrong with it is said in plain words.

use femme_app_host::AppLibrary;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What the app's page says about its screen: the app's title and the library's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    pub lib: String,
}

/// Reads an app's page (`GET /api/apps/<id>`). `Err` is what to tell the person.
pub fn page(id: &str, status: u16, body: &str) -> Result<Page, String> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    if status != 200 {
        let why = v["error"].as_str().unwrap_or("no such app");
        return Err(format!("the daemon has no page for {id}: {why}"));
    }
    let lib = v["screen"]["lib"].as_str().unwrap_or_default();
    if lib.is_empty() {
        return Err(format!(
            "{id} has no screen: its manifest names no library under [screen]"
        ));
    }
    let title = v["title"]
        .as_str()
        .filter(|t| !t.is_empty())
        .unwrap_or(id)
        .to_owned();
    Ok(Page {
        title,
        lib: lib.to_owned(),
    })
}

/// The file a manifest's `screen.lib` names on this machine: `~` is this user's home, and a
/// relative path is refused (relative to what? the manifest is on the daemon's machine).
pub fn resolve(lib: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let path = match (lib.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        (Some(_), None) => return Err(format!("{lib}: this user has no home folder to find ~ in")),
        (None, _) => PathBuf::from(lib),
    };
    if !path.is_absolute() {
        return Err(format!(
            "{lib}: the screen's library must be a full path (or start with ~/)"
        ));
    }
    Ok(path)
}

/// The libraries loaded so far, by path. A library is never unloaded (its engine's threads
/// live as long as FEMME), so loading a path again must give the one already there.
#[derive(Default)]
pub struct Loaded(HashMap<PathBuf, AppLibrary>);

impl Loaded {
    /// The library at `path`, loaded now or before. `Err` is what to tell the person.
    pub fn open(&mut self, path: &Path) -> Result<AppLibrary, String> {
        if let Some(library) = self.0.get(path) {
            return Ok(library.clone());
        }
        if !path.is_file() {
            return Err(format!(
                "{}: no such file on this machine (build the app here first)",
                path.display()
            ));
        }
        // SAFETY: the person put this path in the app's manifest: running it is the request.
        // It is native code with FEMME's rights (docs/femme-apps.md, "Trust").
        let library = unsafe { AppLibrary::open(path) }.map_err(|e| e.to_string())?;
        self.0.insert(path.to_owned(), library.clone());
        Ok(library)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gives_the_title_and_the_library() {
        let body = r#"{"id":"town","title":"Town","screen":{"lib":"~/town/libtown.so"}}"#;
        let page = page("town", 200, body).unwrap();
        assert_eq!(page.title, "Town");
        assert_eq!(page.lib, "~/town/libtown.so");
        // Untitled: the id stands in.
        let untitled = r#"{"id":"town","title":"","screen":{"lib":"/a/b.so"}}"#;
        let page = super::page("town", 200, untitled).unwrap();
        assert_eq!(
            (page.title.as_str(), page.lib.as_str()),
            ("town", "/a/b.so")
        );
    }

    #[test]
    fn a_page_without_a_library_says_so() {
        let none = page("mail", 200, r#"{"id":"mail","title":"Mail"}"#).unwrap_err();
        assert!(none.contains("no screen"), "{none}");
        let gone = page("nope", 404, r#"{"error":"no app nope"}"#).unwrap_err();
        assert!(gone.contains("no app nope"), "{gone}");
        assert!(page("x", 502, "not json").is_err());
    }

    #[test]
    fn a_path_is_this_machines() {
        let home = Path::new("/home/someone");
        assert_eq!(
            resolve("~/town/libtown.so", Some(home)).unwrap(),
            PathBuf::from("/home/someone/town/libtown.so")
        );
        assert_eq!(
            resolve("/opt/a.so", None).unwrap(),
            PathBuf::from("/opt/a.so")
        );
        assert!(resolve("target/libtown.so", Some(home))
            .unwrap_err()
            .contains("full path"));
        assert!(resolve("~/a.so", None).is_err());
        // "~name" is not this user's home: it is not guessed at.
        assert!(resolve("~other/a.so", Some(home)).is_err());
    }

    #[test]
    fn a_missing_or_foreign_file_is_refused_in_words() {
        let mut loaded = Loaded::default();
        let gone = loaded.open(Path::new("/nowhere/libtown.so")).err().unwrap();
        assert!(gone.contains("no such file"), "{gone}");
        // A file that is not a library at all.
        let not_a_library = loaded.open(Path::new("/etc/hostname")).err().unwrap();
        assert!(not_a_library.contains("could not load"), "{not_a_library}");
    }
}
