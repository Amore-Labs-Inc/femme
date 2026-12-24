//! Which person a chat belongs to, the offers to move the user to someone, and the small model
//! both this and the rounds ask for a quick judgement.

use std::time::Duration;

use femme_proto::state::{Agent, ItemKind};
use femme_proto::Sid;
use serde_json::{json, Value};

use super::rounds::{oops, say, send, text_of};
use super::{at, bad, new_id, Offer, Round, Said, State};
use crate::daemon::Daemon;
use crate::session::{find_on_path, gateway_env};

/// How long the small model may take.
const SMALL_WAIT: Duration = Duration::from_secs(60);
/// The person whose chats no Claude reads.
const NO_CLAUDE: &str = "inference";
const DEEPSEEK: &str = "deepseek/deepseek-v4.1-flash-ultrafast";

/// One question to a small model: no tools, no settings, nothing saved.
async fn small(d: &Daemon, model: &str, ask: &str) -> Option<String> {
    use tokio::io::AsyncWriteExt;
    let path = d.sessions.path(&d.cfg);
    let claude = find_on_path("claude", &path)?;
    let mut env = d.sessions.child_env(&d.cfg, &path);
    env.extend(gateway_env(&d.cfg.home, Some(model)).ok()?);
    let mut child = tokio::process::Command::new(claude)
        .args([
            "-p",
            "--output-format=json",
            "--no-session-persistence",
            "--tools=",
            "--setting-sources=",
            "--system-prompt=You sort short texts. Answer with exactly what is asked for, nothing else.",
        ])
        .arg(format!("--model={model}"))
        .current_dir(&d.cfg.state_dir)
        .envs(env)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(ask.as_bytes()).await.ok()?;
    let out = tokio::time::timeout(SMALL_WAIT, child.wait_with_output()).await;
    let out = out.ok()?.ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    if v["is_error"] == true {
        return None;
    }
    Some(v["result"].as_str()?.trim().to_owned())
}

/// Puts a chat under a person, or under nobody.
pub(super) fn file(d: &Daemon, sid: Sid, person: Option<&str>) -> Said {
    d.session(sid).map_err(oops)?;
    d.org.change(|st| {
        if st.seat_of(sid).is_some() {
            return bad("that chat is a manager's own");
        }
        match person {
            None => {
                st.filed.remove(&sid);
                // the user took it out: the small model does not put it back
                st.looked.insert(sid);
            }
            Some(p) if st.person(p).is_some() => {
                st.filed.insert(sid, p.to_owned());
            }
            Some(p) => return bad(format!("{p}: nobody by that name")),
        }
        Ok(json!({}))
    })
}

/// A chat's first turns are done: it is filed, unless it is already or belongs to its parent's
/// person. One question to the small model per chat, ever.
pub(super) async fn turn_ended(d: &Daemon, sid: Sid) {
    let Ok(s) = d.session(sid) else { return };
    let parent = |s: Sid| d.session(s).ok().and_then(|s| s.parent);
    // guests' chats are theirs, and a shell is nobody's
    let theirs = std::path::Path::new(&s.cwd).starts_with(d.cfg.home.join("guests"));
    let known = d
        .org
        .read(|st| st.looked.contains(&sid) || st.person_of(sid, parent).is_some());
    if known || theirs || s.agent == Agent::Shell || s.name.is_some() {
        return;
    }
    let said = first_words(d, sid);
    if said.is_empty() {
        return;
    }
    let ask = d
        .org
        .read(|st| question(st, s.label.as_deref(), &s.cwd, &said));
    let model = crate::models::claude_latest("haiku");
    let Some(answer) = small(d, &model, &ask).await else {
        return;
    };
    d.org.change(|st| {
        st.looked.insert(sid);
        if let Some(p) = named(st, &answer) {
            st.filed.entry(sid).or_insert(p);
        }
    });
}

/// The start of what the user wrote in a chat.
fn first_words(d: &Daemon, sid: Sid) -> String {
    let items = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 400))
        .unwrap_or_default();
    let said = items.iter().rev().filter(|i| {
        i.kind == ItemKind::UserMessage && i.parent.is_none() && !i.preview.starts_with('/')
    });
    let mut out = String::new();
    for i in said.take(4) {
        let text: String = text_of(d, i).chars().take(600).collect();
        out.push_str(&format!("- {}\n", text.replace('\n', " ")));
    }
    out
}

/// The people as the small model reads them.
fn question(st: &State, label: Option<&str>, cwd: &str, said: &str) -> String {
    let who: String = st
        .people
        .iter()
        .map(|p| format!("{}: {}\n", p.id, p.area))
        .collect();
    format!(
        "A chat has to be filed under the one person whose area it is about.\n\n{who}\n\
         The chat's title: {}\nIts folder: {cwd}\nWhat the user wrote in it:\n{said}\n\
         Answer with that person's id, one word. When it is a one-off or fits nobody clearly, \
         answer none.",
        label.unwrap_or("none yet"),
    )
}

/// The person an answer names, if it names one.
pub(super) fn named(st: &State, answer: &str) -> Option<String> {
    let word = answer
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    st.person(&word).map(|p| p.id.clone())
}

/// The counterpoints of a round that say the same thing, as pairs of line ids.
pub(super) async fn same(d: &Daemon, r: &Round) -> Vec<[String; 2]> {
    let sides: Vec<(&String, &Vec<String>)> = r.sides.iter().map(|(k, s)| (k, &s.roast)).collect();
    let [(a, left), (b, right)] = sides[..] else {
        return Vec::new();
    };
    if left.is_empty() || right.is_empty() {
        return Vec::new();
    }
    let list = |mark: char, lines: &[String]| -> String {
        let all = lines.iter().enumerate();
        all.map(|(i, l)| format!("{mark}{i}: {l}\n")).collect()
    };
    let ask = format!(
        "Two people commented on the same idea without seeing each other's words.\n\nFirst:\n{}\n\
         Second:\n{}\nWhich comments make the same point? Answer with pairs like A0=B1, separated \
         by spaces, or none. Only pairs that name the same problem count, not the same topic.",
        list('A', left),
        list('B', right),
    );
    let model = match r.person.as_str() {
        NO_CLAUDE => DEEPSEEK.to_owned(),
        _ => crate::models::claude_latest("haiku"),
    };
    let answer = small(d, &model, &ask).await.unwrap_or_default();
    pairs(&answer, left.len(), right.len())
        .into_iter()
        .map(|(i, j)| [format!("{a}:roast:{i}"), format!("{b}:roast:{j}")])
        .collect()
}

/// `A0=B1 A2=B0` as indexes, those that exist.
pub(super) fn pairs(answer: &str, left: usize, right: usize) -> Vec<(usize, usize)> {
    answer
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter_map(|p| {
            let (a, b) = p.split_once('=')?;
            let n = |s: &str, mark: char| s.trim().strip_prefix(mark)?.parse::<usize>().ok();
            Some((n(a, 'A')?, n(b, 'B')?))
        })
        .filter(|(i, j)| *i < left && *j < right)
        .collect()
}

/// An agent offers to move the user from its chat to `to`.
pub(super) fn offer(d: &Daemon, from: Sid, to: &str, why: &str) -> Said {
    let parent = |s: Sid| d.session(s).ok().and_then(|s| s.parent);
    d.org.change(|st| {
        if st.person(to).is_none() {
            let all: Vec<&str> = st.people.iter().map(|p| p.id.as_str()).collect();
            return bad(format!(
                "{to}: nobody by that name. There is {}",
                all.join(", ")
            ));
        }
        if st.person_of(from, parent) == Some(to) {
            return bad("the user is there already");
        }
        // one card per chat: a newer offer replaces the older
        st.offers.retain(|o| o.from != from);
        let id = new_id();
        st.offers.push(Offer {
            id: id.clone(),
            from,
            to: to.to_owned(),
            why: why.chars().take(200).collect(),
            at: at(),
        });
        Ok(json!({ "id": id }))
    })
}

/// The user pressed Go or Stay.
pub(super) async fn answer(d: &Daemon, id: &str, go: bool) -> Said {
    let taken = d.org.change(|st| {
        let at = st.offers.iter().position(|o| o.id == id)?;
        Some(st.offers.remove(at))
    });
    let Some(o) = taken else {
        return Err((404, "that offer is gone".to_owned()));
    };
    if !go {
        let text = format!(
            "(FEMME: the user stays here. Answer their last message yourself, and do not offer \
             `{}` for this topic again.)",
            o.to
        );
        send(d, o.from, &text, &[]).await.map_err(oops)?;
        return Ok(json!({}));
    }
    let said = last_words(d, o.from);
    let from = d.session(o.from).map_err(oops)?;
    let text = format!(
        "{said}\n\n(FEMME: the user was moved here from chat {} \"{}\": {}. `femmed read {}` \
         shows what was said there.)",
        from.handle,
        from.label.as_deref().unwrap_or("untitled"),
        o.why,
        from.handle,
    );
    say(d, &o.to, &text, Vec::new(), &[]).await
}

/// The last thing the user wrote in a chat, without a round's mark.
fn last_words(d: &Daemon, sid: Sid) -> String {
    let items = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 1000))
        .unwrap_or_default();
    let text = items
        .iter()
        .filter(|i| i.kind == ItemKind::UserMessage && i.parent.is_none())
        .map(|i| text_of(d, i))
        .find(|t| !t.starts_with("(FEMME:") && !t.starts_with("[from FEMME chat"))
        .unwrap_or_default();
    unmarked(&text).to_owned()
}

/// `[round k3f9ab]` and its line off the front.
pub(super) fn unmarked(text: &str) -> &str {
    let marked = text.starts_with("[round ") || text.starts_with("[fight ");
    match text.split_once('\n') {
        Some((_, rest)) if marked => rest,
        _ => text,
    }
}
