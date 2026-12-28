//! The versions of the file on show: stepping through them, and putting one back.

use super::*;

impl Panel {
    pub(in crate::code) fn read_log(&mut self, cx: &mut Context<Self>) {
        let (Some(repo), Some(path)) = (&self.repo, &self.path) else {
            return;
        };
        let query = [
            ("root", repo.root.as_str()),
            ("path", path),
            ("limit", COMMITS),
        ];
        self.log = Some(self.ask::<Log>(
            model::path("log", &query),
            |p, said, _| {
                // Without a history the versions the panel saw itself are still there.
                p.commits = said.map(|s| s.commits).unwrap_or_default();
                p.list_versions();
            },
            cx,
        ));
    }

    /// Makes the version line again; the version on show stays the one on show.
    pub(in crate::code) fn list_versions(&mut self) {
        let Some(file) = self.whole_path() else {
            return;
        };
        let on_show = self.versions.get(self.at).map(Version::key);
        self.versions = self.seen.versions(&file, &self.commits);
        self.at = self
            .versions
            .iter()
            .position(|v| Some(v.key()) == on_show)
            .unwrap_or(0);
    }

    /// Steps to version `at` of the line (0 is now).
    pub(in crate::code) fn set_version(&mut self, at: usize, cx: &mut Context<Self>) {
        self.menu = None;
        self.confirm = false;
        if at == self.at || at >= self.versions.len() {
            cx.notify();
            return;
        }
        if self.stepped_from.is_none() {
            self.stepped_from = self.versions.get(self.at).cloned();
        }
        self.at = at;
        self.landed = None;
        self.version_text = None;
        self.put_away(cx);
        self.read_file(cx);
        cx.notify();
    }

    /// Whether the version on show can be put back: it is not what the file is now.
    pub(in crate::code) fn can_restore(&self) -> bool {
        let readable = self.shown.as_ref().is_some_and(|s| s.why.is_none());
        self.at > 0 && readable && self.version_text.is_some() && self.version_text != self.now_text
    }

    /// The user said yes: the version on show takes the file's place, if the file is still the one
    /// they saw.
    pub(in crate::code) fn restore(&mut self, cx: &mut Context<Self>) {
        self.confirm = false;
        let (Some(repo), Some(path), Some(text)) = (&self.repo, &self.path, &self.version_text)
        else {
            return;
        };
        let expect = match &self.now_text {
            Some(now) => Sha256::digest(now.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            None => "none".to_owned(),
        };
        let of = self.versions[self.at].clone();
        let mut body = serde_json::json!({
            "root": repo.root, "path": path, "text": &**text, "expect": expect,
        });
        // From a commit it is written as git checks it out, with the line ends it has on the disk.
        if let Version::Commit(c) = &of {
            body["rev"] = c.hash.clone().into();
            body["name"] = c.path.as_ref().unwrap_or(path).clone().into();
        }
        let said = self.wire.ask(
            self.sid,
            "POST",
            "/api/code/restore".to_owned(),
            body.to_string(),
            cx,
        );
        let path = path.clone();
        self.restoring = Some(cx.spawn(async move |this, cx| {
            let said = said.await;
            let answered = said.is_ok();
            let said = answer::<serde_json::Value>(said);
            this.update(cx, |p, cx| {
                p.restoring = None;
                match said {
                    Ok(_) => {
                        p.note = Some(format!("put back: {}", version_name(&of)).into());
                        p.at = 0;
                        p.version_text = None;
                        p.changed(cx);
                    }
                    // It may have been put back all the same: what is on the disk now is read again.
                    Err(why) if !answered => {
                        let name = path.rsplit('/').next().unwrap_or(&path);
                        p.note = Some(
                            format!(
                                "the box did not answer ({why}): whether {name} was put back is not \
                                 known. It is read again; look at it before you go on"
                            )
                            .into(),
                        );
                        p.changed(cx);
                    }
                    Err(why) => p.note = Some(format!("not put back: {why}").into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}
