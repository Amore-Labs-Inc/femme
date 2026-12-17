//! An app's manifest: what a person or an agent knows about it and discovery cannot find out.
//!
//! One TOML file per app in `<home>/.config/femme/apps/<id>.toml`, the same fields for every
//! app. No secret goes in one. What can be looked up (status, domains, dates, the names of
//! its environment variables) is not here: it is found again each time (`found.rs`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The folder the manifests live in.
pub(crate) fn dir(home: &Path) -> PathBuf {
    home.join(".config/femme/apps")
}

/// What every new manifest starts from, with what each field is for.
pub(crate) const TEMPLATE: &str = r#"id    = ""          # stable slug, used in every command
title = ""          # one line: what it is
org   = ""          # whose it is: Exposure, Amore Labs Inc, Tinkertech, ...
group = ""          # apps that form one product share a group, e.g. "mail"
kind  = ""          # web | worker | bot | db | mail | model | machine | tool

[source]            # how discovery finds it
type  = ""          # dokploy | docker | systemd | aws-ec2 | bedrock | femme
host  = ""          # a host of hosts.toml, or aws:<region>
name  = ""          # Dokploy appName, container name, unit name, instance Name tag, model id

[repo]
path  = ""          # its checkout on this machine
github = ""

[admin]
cli   = "none"      # "none", or the command of its admin CLI
where = "container" # container | local (a script on this machine)
service = ""        # for a compose app: the service that exec and the admin CLI go to

[health]
url   = ""

[screen]
lib   = ""          # a FEMME app with its own screen: the library the desktop loads

[notes]
text  = """
"""
"#;

/// Where discovery finds the app: one kind of source, the host it is on, its name there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Source {
    /// `dokploy`, `docker`, `systemd`, `aws-ec2`, `bedrock` or `femme`.
    #[serde(rename = "type")]
    pub kind: String,
    pub host: String,
    pub name: String,
}

/// Its code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Repo {
    pub path: String,
    pub github: String,
}

/// Its admin CLI, if it has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Admin {
    /// `none`, or the command.
    pub cli: String,
    /// `container` or `local`.
    #[serde(rename = "where")]
    pub place: String,
    pub service: String,
}

impl Default for Admin {
    fn default() -> Self {
        Admin {
            cli: "none".to_owned(),
            place: "container".to_owned(),
            service: String::new(),
        }
    }
}

/// One table with one string in it (`[health] url`, `[screen] lib`, `[notes] text`).
macro_rules! one_field {
    ($name:ident, $field:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default)]
        pub(crate) struct $name {
            pub $field: String,
        }
    };
}
one_field!(Health, url, "Where to ask whether it is well.");
one_field!(Screen, lib, "Its own FEMME screen.");
one_field!(Notes, text, "What an agent must know about it.");

/// One app's manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Manifest {
    pub id: String,
    pub title: String,
    pub org: String,
    pub group: String,
    pub kind: String,
    pub source: Source,
    pub repo: Repo,
    pub admin: Admin,
    pub health: Health,
    pub screen: Screen,
    pub notes: Notes,
}

impl Manifest {
    /// Whether it names an admin CLI.
    pub(crate) fn has_admin_cli(&self) -> bool {
        !matches!(self.admin.cli.trim(), "" | "none")
    }

    /// Sets one field by the name the file gives it (`title`, `admin.cli`, `notes.text`).
    pub(crate) fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let field = match key {
            "title" => &mut self.title,
            "org" => &mut self.org,
            "group" => &mut self.group,
            "kind" => &mut self.kind,
            "source.type" => &mut self.source.kind,
            "source.host" => &mut self.source.host,
            "source.name" => &mut self.source.name,
            "repo.path" => &mut self.repo.path,
            "repo.github" => &mut self.repo.github,
            "admin.cli" => &mut self.admin.cli,
            "admin.where" => &mut self.admin.place,
            "admin.service" => &mut self.admin.service,
            "health.url" => &mut self.health.url,
            "screen.lib" => &mut self.screen.lib,
            "notes" | "notes.text" => &mut self.notes.text,
            "id" => return Err("an app's id does not change".to_owned()),
            _ => return Err(format!("no field {key}")),
        };
        value.clone_into(field);
        Ok(())
    }
}

/// Whether `id` can name an app: lower case letters, digits and dashes, starting with a letter
/// or digit, 48 at most. It is a file name and a path segment.
pub(crate) fn valid_id(id: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    (1..=48).contains(&id.len()) && id.chars().all(plain) && !id.starts_with('-')
}

/// An id made from a name (`YC Applications` is `yc-applications`).
pub(crate) fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(48);
    out.trim_end_matches('-').to_owned()
}

/// Every manifest in `dir`, by id, and what was wrong with the files that are not one.
pub(crate) fn load_all(dir: &Path) -> (Vec<Manifest>, Vec<String>) {
    let (mut apps, mut wrong) = (Vec::new(), Vec::new());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (apps, wrong);
    };
    for path in entries.flatten().map(|e| e.path()) {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(id) = name.strip_suffix(".toml") else {
            continue;
        };
        if id == "hosts" || id.starts_with('_') {
            continue;
        }
        let read = std::fs::read_to_string(&path).map_err(|e| e.to_string());
        match read.and_then(|t| toml::from_str::<Manifest>(&t).map_err(|e| e.to_string())) {
            Ok(m) if m.id == id && valid_id(id) => apps.push(m),
            Ok(m) => wrong.push(format!("{name}: its id is {:?}, not {id:?}", m.id)),
            Err(e) => wrong.push(format!("{name}: {}", e.lines().next().unwrap_or(""))),
        }
    }
    apps.sort_by(|a, b| a.id.cmp(&b.id));
    (apps, wrong)
}

/// Writes a new app's manifest as the template with its id filled in, so the file says what
/// each field is for.
pub(crate) fn save_new(dir: &Path, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(format!("{id:?} is not an app id (a-z, 0-9, dashes)"));
    }
    let text = TEMPLATE.replacen("id    = \"\"", &format!("id    = {id:?}"), 1);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{id}.toml")), text).map_err(|e| e.to_string())
}

/// Writes one manifest (through a temporary file, so a reader never sees half of one).
pub(crate) fn save(dir: &Path, m: &Manifest) -> Result<(), String> {
    if !valid_id(&m.id) {
        return Err(format!("{:?} is not an app id (a-z, 0-9, dashes)", m.id));
    }
    let text = toml::to_string_pretty(m).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".{}.tmp", m.id));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(format!("{}.toml", m.id))).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_is_a_manifest_and_says_no_admin_cli() {
        let m: Manifest = toml::from_str(TEMPLATE).unwrap();
        assert_eq!(m.admin, Admin::default());
        assert!(!m.has_admin_cli());
        // A file with one field is a manifest too: every table and field has a default.
        let short: Manifest = toml::from_str("id = \"x\"").unwrap();
        assert_eq!(short.admin.cli, "none");
    }

    #[test]
    fn a_manifest_is_written_and_read_back_and_a_wrong_file_is_named() {
        let dir = std::env::temp_dir().join(format!("femme-apps-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut m = Manifest {
            id: "stalwart".to_owned(),
            ..Manifest::default()
        };
        m.set("admin.cli", "stalwart-cli").unwrap();
        m.set(
            "notes",
            "Mail for Amore Labs Inc.\nWebmail is `roundcube`.\n",
        )
        .unwrap();
        assert!(m.set("id", "other").is_err() && m.set("nope", "x").is_err());
        save(&dir, &m).unwrap();
        std::fs::write(dir.join("other.toml"), "id = \"not-other\"").unwrap();
        std::fs::write(dir.join("broken.toml"), "id = ").unwrap();
        std::fs::write(dir.join("_template.toml"), TEMPLATE).unwrap();
        std::fs::write(dir.join("hosts.toml"), "").unwrap();
        save_new(&dir, "town").unwrap();
        let (apps, wrong) = load_all(&dir);
        let town = Manifest {
            id: "town".to_owned(),
            ..Manifest::default()
        };
        assert_eq!(apps, vec![m.clone(), town]);
        assert!(m.has_admin_cli());
        assert_eq!(wrong.len(), 2, "{wrong:?}");
        assert!(save(
            &dir,
            &Manifest {
                id: "../x".to_owned(),
                ..Manifest::default()
            }
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_becomes_an_id() {
        assert_eq!(slug("YC Applications"), "yc-applications");
        assert_eq!(slug("cemberkearslan.com"), "cemberkearslan-com");
        assert_eq!(slug("  Voice AI  (Inbound) "), "voice-ai-inbound");
        assert!(valid_id("exposure-ai") && !valid_id("Exposure") && !valid_id("-x"));
        assert!(!valid_id("") && !valid_id("a/b") && valid_id(&slug(&"x".repeat(80))));
    }
}
