//! Which person a chat belongs to, the offers to move the user to someone, and the small model
//! both this and the rounds ask for a quick judgement.

use std::collections::BTreeSet;
use std::time::Duration;

use femme_proto::state::{Agent, Item, ItemKind, ItemStatus};
use femme_proto::{OpId, Sid};
use serde_json::{json, Value};

use super::rounds::{oops, ready, say, send};
use super::solo::Talk;
use super::turns::{body, text_of};
use super::{at, bad, new_id, Kept, Offer, Round, Said, State};
use crate::core::Core;
use crate::daemon::Daemon;
use crate::session::{find_on_path, gateway_env};

/// What a manager reads when the user does not take its offer to move, and has yet to be answered.
pub(crate) const STAYS: &str = "(FEMME: the user stays here";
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
        i.kind == ItemKind::UserMessage
            && i.parent.is_none()
            && !i.preview.starts_with('/')
            && !crate::sent::is_ours(&i.item_id)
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

/// The person an answer names: its first word, else the only one it names at all.
pub(super) fn named(st: &State, answer: &str) -> Option<String> {
    let low = answer.to_lowercase();
    let mut words = low
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    let first = words.next()?;
    if first == "none" {
        return None;
    }
    if let Some(p) = st.person(first) {
        return Some(p.id.clone());
    }
    let mut all: Vec<&str> = words.filter(|w| st.person(w).is_some()).collect();
    all.sort_unstable();
    all.dedup();
    match all[..] {
        [one] => Some(one.to_owned()),
        _ => None,
    }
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

/// Words too few to say whose they are ("yes, do it").
const FEW: usize = 25;
/// How long a Stay keeps the same offer away.
const STAYED_MS: i64 = 6 * 3600 * 1000;

/// Whose the user's message to a manager is, by the small model, and an offer when it is clearly
/// someone else's. A model busy with the work itself does not stop to ask this reliably, so the
/// daemon does; the agent may still offer by itself.
pub(super) async fn look(d: &Daemon, from: Sid, text: &str) {
    let text = unmarked(text).trim();
    let ours = [
        "(FEMME:",
        "[from FEMME chat",
        "[run ",
        "[check ",
        "[checked ",
        "[fight ",
        "/",
    ];
    if text.chars().count() < FEW || ours.iter().any(|o| text.starts_with(o)) {
        return;
    }
    forget_old(d, from);
    let Some((here, ask)) = d.org.read(|st| {
        let here = st.seat_of(from)?.0;
        Some((here.id.clone(), whose(st, here, text)))
    }) else {
        return;
    };
    let model = match here.as_str() {
        NO_CLAUDE => DEEPSEEK.to_owned(),
        _ => crate::models::claude_latest("haiku"),
    };
    let Some(answer) = small(d, &model, &ask).await else {
        return;
    };
    let (who, why) = answer.split_once('|').unwrap_or((&answer, ""));
    let Some(to) = d.org.read(|st| named(st, who)).filter(|to| *to != here) else {
        return;
    };
    let now = at();
    let stayed = d.org.read(|st| {
        let same = |s: &&super::Stayed| s.from == from && s.to == to && now - s.at < STAYED_MS;
        st.stayed.iter().any(|s| same(&s))
    });
    if !stayed {
        let _ = put(d, from, &to, why.trim().trim_end_matches('.'), false);
    }
}

/// What was offered for the message before is of no use for the next one. A turn that something else
/// began, a worker's report say, is looked over with the message the agent has offered for already.
pub(super) fn forget_old(d: &Daemon, from: Sid) {
    d.org
        .change(|st| st.offers.retain(|o| o.from != from || told(o, from)));
}

/// The question whose a message is, as the small model reads it.
fn whose(st: &State, here: &super::Person, text: &str) -> String {
    let who: String = st
        .people
        .iter()
        .map(|p| format!("{}: {}\n", p.id, p.area))
        .collect();
    let said: String = text.chars().take(1500).collect();
    format!(
        "The user wrote this to {}, one of the people below.\n\n{who}\nThe message:\n\"\"\"\n\
         {said}\n\"\"\"\n\nIs it work or a question that clearly belongs to another of them? \
         Answer `<id> | <why, in at most ten words>`. Answer `none` when it belongs to {}, when \
         it is a small question anyone can answer, when it goes on with something said before, \
         or when you are not sure.",
        here.id, here.id,
    )
}

/// The newest message a chat was given.
pub(super) fn newest_words(d: &Daemon, sid: Sid) -> String {
    let items = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 60))
        .unwrap_or_default();
    items
        .iter()
        .find(|i| i.kind == ItemKind::UserMessage && i.parent.is_none())
        .map(|i| text_of(d, i))
        .unwrap_or_default()
}

/// An agent offers to move the user from its chat to `to`.
pub(super) fn offer(d: &Daemon, from: Sid, to: &str, why: &str) -> Said {
    put(d, from, to, why, true)
}

pub(super) fn put(d: &Daemon, from: Sid, to: &str, why: &str, asked: bool) -> Said {
    let parent = |s: Sid| d.session(s).ok().and_then(|s| s.parent);
    d.org.change(|st| {
        let Some(title) = st.person(to).map(|p| p.title.clone()) else {
            let all: Vec<&str> = st.people.iter().map(|p| p.id.as_str()).collect();
            return bad(format!(
                "{to}: nobody by that name. There is {}",
                all.join(", ")
            ));
        };
        if st.person_of(from, parent) == Some(to) {
            return bad("the user is there already");
        }
        // the agent has told the user of its own offer, and what a word does: the small model, which
        // thinks about the same message, comes too late with another
        let open = st.offers.iter().find(|o| told(o, from));
        if let Some(o) = open.filter(|_| !asked) {
            return Ok(json!({ "id": o.id, "title": title }));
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
            asked,
            passed: false,
            late: None,
            kept: None,
            taken: false,
        });
        Ok(json!({ "id": id, "title": title }))
    })
}

/// Whether the agent of `from` told the user of this offer, and nothing was written since.
fn told(o: &Offer, from: Sid) -> bool {
    o.from == from && o.asked && !o.passed
}

/// An offer that is being answered. Whatever becomes of the answer, it is open again when this goes,
/// unless it was [`Taken::done`].
struct Taken<'a> {
    d: &'a Daemon,
    o: Offer,
    done: bool,
}

impl Taken<'_> {
    /// Takes offer `id`; an error when it is gone, or when somebody else is just answering it.
    fn take<'a>(d: &'a Daemon, id: &str) -> Result<Taken<'a>, (u16, String)> {
        let mut found = None;
        d.org.change_if(|st| {
            let Some(o) = st.offers.iter_mut().find(|o| o.id == id) else {
                return false;
            };
            found = Some((o.taken, o.clone()));
            !std::mem::replace(&mut o.taken, true)
        });
        match found {
            None => Err((404, "that offer is gone".to_owned())),
            Some((true, _)) => Err((409, "it is being answered already".to_owned())),
            Some((false, o)) => Ok(Taken { d, o, done: false }),
        }
    }

    /// The answer worked: the offer goes.
    fn done(mut self) {
        self.done = true;
        let id = &self.o.id;
        self.d.org.change(|st| st.offers.retain(|o| o.id != *id));
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.d.org.change(|st| {
            if let Some(o) = st.offers.iter_mut().find(|o| o.id == self.o.id) {
                o.taken = false;
            }
        });
    }
}

/// The user pressed Go or Stay. One that fails leaves the offer open, to be answered again.
pub(super) async fn answer(d: &Daemon, id: &str, go: bool) -> Said {
    let taken = Taken::take(d, id)?;
    let o = taken.o.clone();
    if !go {
        if o.asked {
            let text = format!(
                "{STAYS}. Answer their last message yourself, and do not \
                 offer `{}` for this topic again.)",
                o.to
            );
            send(d, o.from, &text, &[], None, None)
                .await
                .map_err(oops)?;
        }
        let now = at();
        d.org.change(|st| {
            st.stayed.retain(|s| now - s.at < STAYED_MS);
            st.stayed.push(super::Stayed {
                from: o.from,
                to: o.to.clone(),
                at: now,
            });
        });
        taken.done();
        return Ok(json!({}));
    }
    let from = d.session(o.from).map_err(oops)?;
    // nothing is stopped here before there is somebody to go to
    ready(d, &o.to).await?;
    // kept: a go that failed took it out of the chat, and what waits there since is another one
    if o.kept.is_none() {
        let why = match waits(d, o.from, o.at).await {
            Some(until) => Some(stays_put(d, &o.to, &until)),
            None => lost(d, &o),
        };
        if let Some(why) = why {
            taken.done();
            return Ok(json!({ "stays": why }));
        }
    }
    let mut stopped = false;
    let kept = match o.kept {
        Some(kept) => kept,
        None => {
            // before it is stopped: a message still on its way is not in the chat
            let behind = behind(d, &o);
            let (talk, works) = leave(d, &o, &behind).await;
            stopped = works;
            let (text, blobs) = match talk {
                Some(t) => (t.text, t.blobs),
                None => {
                    let about = |i: &Item| !behind.contains(&i.item_id);
                    let text = words(d, o.from, o.at, about);
                    (text.unwrap_or_default(), Vec::new())
                }
            };
            let op = OpId::new().to_string();
            let kept = Kept { text, blobs, op };
            // before it is sent: whatever ends the sending, the next Go knows the id
            d.org.change(|st| {
                if let Some(o) = st.offers.iter_mut().find(|o| o.id == id) {
                    o.kept = Some(kept.clone());
                }
            });
            kept
        }
    };
    let note = format!(
        "{MOVED} from chat {} \"{}\": {}. `femmed read {}` shows what was said there.)",
        from.handle,
        from.label.as_deref().unwrap_or("untitled"),
        o.why,
        from.handle,
    );
    let (to, op) = ((&*o.to, None), Some(&*kept.op));
    let went = say(d, to, &kept.text, kept.blobs, &[], &note, op).await;
    let mut went = went.map_err(|(status, why)| match stopped {
        true => (
            status,
            format!("{why} (the answer in this chat was stopped)"),
        ),
        false => (status, why),
    })?;
    taken.done();
    // the chat an app opens now: of two leads the one it went to, or the first
    let sid = d.org.read(|st| {
        let (seats, alone) = (&st.person(&o.to)?.seats, st.alone(&o.to));
        let to = seats.iter().find(|s| Some(&*s.key) == alone);
        to.or(seats.first())?.sid
    });
    if let Some(sid) = sid {
        went["sid"] = json!(sid.to_string());
    }
    Ok(went)
}

/// Whether the message the user would take along waits for a Codex account, in the chat of `from` or in
/// its co-lead's when it went to both, and until when: it runs there once there is room, so moved it
/// would be answered twice.
async fn waits(d: &Daemon, from: Sid, by: i64) -> Option<String> {
    let mut sids = d.org.read(|st| {
        let seats = st.seat_of(from).map(|(p, _)| &p.seats).into_iter();
        let all = seats.flatten().filter_map(|s| s.sid);
        all.filter(|s| *s != from).collect::<Vec<_>>()
    });
    let text = last_words(d, from, by);
    sids.retain(|s| text.is_some() && last_words(d, *s, by) == text);
    sids.insert(0, from);
    for sid in sids {
        if let Some(until) = d.waits_for_account(sid).await {
            return Some(until);
        }
    }
    None
}

/// What the user reads when nothing they wrote before the offer is found any more: a later message is
/// not what it was about.
fn lost(d: &Daemon, o: &Offer) -> Option<String> {
    let talk = d
        .org
        .read(|st| st.talk_of(o.from, o.at, &BTreeSet::new()).is_some());
    if talk || last_words(d, o.from, o.at).is_some_and(|t| !t.is_empty()) {
        return None;
    }
    let name = title(d, &o.to);
    Some(format!(
        "Not moved: your question was not found any more. Send it to {name} yourself."
    ))
}

fn title(d: &Daemon, person: &str) -> String {
    let title = d.org.read(|st| st.person(person).map(|p| p.title.clone()));
    title.unwrap_or_else(|| person.to_owned())
}

/// What the user reads when a waiting message is not moved; `until` is empty when nobody knows.
fn stays_put(d: &Daemon, to: &str, until: &str) -> String {
    let until = until.split(", in ").next().unwrap_or_default();
    if until.is_empty() {
        return "Not moved: messages still wait in this chat and will be answered here.".into();
    }
    let name = title(d, to);
    format!(
        "Not moved: messages still wait in this chat for a Codex account until {until} and will be \
         answered here. To ask {name} now, write it there."
    )
}

/// The user goes elsewhere with their message: whoever works on it here stops, both leads if it
/// was a round, and the round goes, or the message to one lead alone, which is given back. Also
/// whether somebody was stopped. What is `behind` the offer stays here: its round too, and a lead
/// that has read it works on.
async fn leave(d: &Daemon, o: &Offer, behind: &BTreeSet<String>) -> (Option<Talk>, bool) {
    let from = o.from;
    let (talk, sids) = d.org.change(|st| {
        if let Some(t) = st.leave_talk(from, o.at, behind) {
            return (Some(t), vec![from]);
        }
        let Some((id, sids)) = st.seat_of(from).map(|(p, _)| {
            let all = p.seats.iter().filter_map(|s| s.sid).collect();
            (p.id.clone(), all)
        }) else {
            return (None, vec![from]);
        };
        if let Some(rounds) = st.rounds.get_mut(&id) {
            let about = |r: &Round| !behind.contains(&r.mark("round"));
            if let Some(i) = rounds.iter().rposition(about) {
                if rounds[i].untouched() {
                    let r = rounds.remove(i);
                    st.not_owed(&r.id);
                }
            }
        }
        (None, sids)
    });
    let mut stopped = false;
    for sid in sids {
        let works = d
            .session(sid)
            .is_ok_and(|s| s.status == femme_proto::state::SessionStatus::Working);
        if works && !has_read(d, sid, behind) {
            match d.interrupt(sid).await {
                Ok(()) => stopped = true,
                Err(e) => tracing::debug!(%sid, %e, "not stopped"),
            }
        }
    }
    (talk, stopped)
}

/// The last thing the user had written in a chat at the time `by`, without a round's mark: what came
/// after an offer is not what it was about. Not a command: an app puts an `/effort` of its own behind
/// a message.
fn last_words(d: &Daemon, sid: Sid, by: i64) -> Option<String> {
    words(d, sid, by, |_| true)
}

/// What the user had sent before the offer `o` and its agent had not read then, by their items and
/// what they were sent under, and by the mark of a round: an agent that offers by itself speaks of
/// what it has read. None when that leaves nothing the offer could be about.
fn behind(d: &Daemon, o: &Offer) -> BTreeSet<String> {
    let read = |i: &Item| match body(d, i)["read_at"].as_i64() {
        Some(at) => at <= o.at,
        None => i.status == ItemStatus::Completed,
    };
    if !o.asked || words(d, o.from, o.at, read).is_none() {
        return BTreeSet::new();
    }
    let all = before(d, o.from, o.at).into_iter().filter(|i| !read(i));
    all.flat_map(|i| names(d, &i)).collect()
}

/// What a message goes by: its item, what it was sent under, and the mark of its round, which is the
/// same in both leads' chats.
fn names(d: &Daemon, i: &Item) -> Vec<String> {
    let op = body(d, i)["op"].as_str().map(str::to_owned);
    let text = text_of(d, i);
    let mark = text.split_once(']').map(|(mark, _)| format!("{mark}]"));
    let mark = mark.filter(|m| m.starts_with("[round "));
    op.into_iter()
        .chain(mark)
        .chain([i.item_id.clone()])
        .collect()
}

/// Whether the agent of chat `sid` has read one of `behind` by now.
fn has_read(d: &Daemon, sid: Sid, behind: &BTreeSet<String>) -> bool {
    let read = |i: &Item| i.status == ItemStatus::Completed || !body(d, i)["read_at"].is_null();
    let is_one = |i: &Item| names(d, i).iter().any(|n| behind.contains(n));
    !behind.is_empty()
        && before(d, sid, i64::MAX)
            .iter()
            .any(|i| read(i) && is_one(i))
}

fn words(d: &Daemon, sid: Sid, by: i64, counts: impl Fn(&Item) -> bool) -> Option<String> {
    let all = before(d, sid, by).into_iter().filter(counts);
    all.map(|i| text_of(d, &i))
        .filter(|t| !t.starts_with("(FEMME:") && !t.starts_with("[from FEMME chat"))
        .find(|t| !crate::sent::is_command(d, t))
        .map(|t| unmarked(&t).to_owned())
}

/// The messages a chat had at the time `by`, newest first.
fn before(d: &Daemon, sid: Sid, by: i64) -> Vec<Item> {
    let items = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 1000));
    let mut all = items.unwrap_or_default();
    all.retain(|i| i.kind == ItemKind::UserMessage && i.parent.is_none() && i.ts <= by);
    all.retain(|i| !crate::sent::is_ours(&i.item_id));
    all
}

/// How the note starts that goes with a message the user was moved with.
const MOVED: &str = "\n\n(FEMME: the user was moved here";

/// What the user wrote, of a message as a chat got it: `[round k3f9ab]` and its line off the
/// front, FEMME's note off the end.
pub(super) fn unmarked(text: &str) -> &str {
    let text = text.split_once(MOVED).map_or(text, |(said, _)| said);
    let marked = text.starts_with("[round ") || text.starts_with("[fight ");
    match text.split_once('\n') {
        Some((_, rest)) if marked => rest,
        _ => text,
    }
}
