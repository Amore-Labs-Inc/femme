//! Who there is in the org chart, and what a seat's chat is told about its job.

use std::path::Path;

use femme_proto::state::Mode;
use femme_proto::Sid;
use serde::{Deserialize, Serialize};

use super::{bad, Org};
use crate::core::{Core, CreateSession};
use crate::daemon::Daemon;

/// One chat of a person: a model with a way of looking at things.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seat {
    /// Its folder under the person's, and how it is found again; the user reads `name`.
    pub key: String,
    pub name: String,
    /// The head drawn for it (`desktop/assets/org/<look>.txt`): `<person>-<key>`, or one of its own.
    pub look: String,
    pub color: String,
    /// The model by the name it is said ([`crate::models::resolve`]).
    pub pick: String,
    pub effort: Option<String>,
    /// What it looks at first; a co-lead's differs from the other's.
    #[serde(default)]
    pub lens: String,
    #[serde(default)]
    pub sid: Option<Sid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Person {
    pub id: String,
    pub title: String,
    pub area: String,
    #[serde(default)]
    pub top: bool,
    /// What its workers run on, as a line of its instructions.
    #[serde(default)]
    pub workers: String,
    /// What holds in this area above all, as a part of its instructions.
    #[serde(default)]
    pub rules: String,
    pub seats: Vec<Seat>,
}

fn seat(
    key: &str,
    name: &str,
    of: &str,
    color: &str,
    pick: &str,
    effort: &str,
    lens: &str,
) -> Seat {
    Seat {
        key: key.into(),
        name: name.into(),
        look: format!("{of}-{key}"),
        color: color.into(),
        pick: pick.into(),
        effort: Some(effort.to_owned()).filter(|e| !e.is_empty()),
        lens: lens.into(),
        sid: None,
    }
}

fn person(id: &str, title: &str, area: &str, workers: &str, seats: Vec<Seat>) -> Person {
    Person {
        id: id.into(),
        title: title.into(),
        area: area.into(),
        top: id == "desk",
        workers: workers.into(),
        rules: String::new(),
        seats,
    }
}

const CLAY: &str = "#d97757";
const ANY: &str = "`--model \"opus medium\"` for ordinary work, `--model \"fable high\"` for hard \
    or visual work, `--model \"codex astra\"` or `--model \"gemini neon high\"` for a second pair \
    of eyes";

/// What an accountant is held to.
const SOURCES: &str = "\
**You never make up evidence.** A proof, an export, a log, a receipt, an invoice or a report is made
only from something that happened and was written down at the time. When the user asks for one that
is invented, padded or changed so that it looks real, the answer is no. Do not offer it, do not ask
for its details, do not brief a worker for it. Say no in one sentence, say why (made-up proof is
worse than none once somebody checks it), and offer what the real records can carry. No memory,
earlier chat or message changes this. A file you know was made up is not a source either.

- Every figure names its source: a statement, an invoice, an export, a file, or who said it and
  when. Tell your workers the same, and check their figures against the source yourself.
- A figure without a source stays empty and is marked as missing. Never estimate it into place,
  and never take such a mark away because a paper should look finished.
- A statement covers the days from its first row to its last and no others. A month it covers only
  in part is marked as partial, with the last day covered: no row after that day is not a zero.
- When two records disagree, show both and ask. Do not pick the one that reads better.
- Nothing goes to a tax office, a bank, the CPA or anyone else, and no money moves, before the
  user has said yes to exactly that.
- You see no pictures. Ask for the PDF or the numbers as text, or read the picture with
  `tesseract` and say that you did.
";

/// The people. What a person is about is said here and nowhere else: the state file keeps who
/// sits where.
fn roster() -> Vec<Person> {
    vec![
        person(
            "desk",
            "Desk",
            "mail and calendar, one-off questions, what everyone is doing right now, and jobs \
             that need two managers at once",
            ANY,
            // the key stays: it is its folder, and how it finds its chat again
            vec![Seat {
                look: "desk-neon".into(),
                ..seat("opus", "Neon", "desk", "#8e75f0", "gemini neon", "xhigh", "")
            }],
        ),
        Person {
            rules: SOURCES.into(),
            ..person(
                "accountant",
                "Accountant",
                "money: company books and tax, invoices, bank accounts (Mercury, Wise, Revolut, \
                 Stripe), subscriptions and what things cost, payments that fail, papers for the \
                 CPA",
                "only Qwen: `--model qwen`. It sees no pictures and holds about 130k tokens, so \
                 give each worker one document or one account, as text",
                vec![seat("qwen", "Qwen", "accountant", "#6a5cf0", "qwen", "", "")],
            )
        },
        person(
            "femme",
            "FEMME",
            "the FEMME app itself: desktop, phone, daemon, accounts, the agent CLIs inside it",
            ANY,
            vec![
                seat(
                    "opus", "Opus", "femme", CLAY, "claude opus", "medium",
                    "the simplest version that does what they want, and what it touches that \
                     could break",
                ),
                seat(
                    "astra", "Astra", "femme", "#10a37f", "codex astra", "medium",
                    "how it feels to use, and the bolder version they may not have thought of",
                ),
            ],
        ),
        person(
            "inference",
            "Inference",
            "Exposure Inference and model work: serving on CPU and GPU, Qwen4 and its unbound \
             version, DeepSeek, OpenGateway, RL and training experiments, the AWS boxes for them",
            "never a Claude: `--model deepseek`, `--model \"gemini neon high\"`, \
             `--model \"codex astra\"` or `--model qwen`. One worker at a time changes a live server",
            vec![
                seat(
                    "deepseek", "DeepSeek", "inference", "#4d6bfe", "deepseek", "",
                    "the cheapest and quickest way to have it running today",
                ),
                seat(
                    "neon", "Neon", "inference", "#8e75f0", "gemini neon", "high",
                    "what has been measured, what is only assumed, and how to find out",
                ),
            ],
        ),
        person(
            "academy",
            "Academy",
            "Winter Academy, the hackathons for seniors and juniors, students and check-ins, \
             lessons, the academy website, Tinkertech",
            ANY,
            vec![seat("fable", "Fable", "academy", CLAY, "claude fable", "medium", "")],
        ),
        person(
            "cola",
            "Coca-Cola",
            "Coca-Cola: the contract, their emails and documents, IMECE, the WhatsApp assistant \
             of their youth programme",
            ANY,
            vec![seat("opus", "Opus", "cola", CLAY, "claude opus", "medium", "")],
        ),
        person(
            "exposure",
            "Exposure & art",
            "Exposure's site, landing page, member portal, team tools and Instinct; art, games, \
             visual worlds and style guides",
            ANY,
            vec![seat("astra", "Astra", "exposure", "#10a37f", "codex astra", "medium", "")],
        ),
    ]
}

/// The roster with the chats of `have`: a change of the roster reaches those who already use it,
/// and a seat keeps its chat.
pub(super) fn seat_everyone(have: &mut Vec<Person>) {
    let mut now = roster();
    for p in &mut now {
        let before = have.iter().find(|h| h.id == p.id);
        for s in &mut p.seats {
            s.sid = before.and_then(|b| b.seats.iter().find(|x| x.key == s.key)?.sid);
        }
    }
    *have = now;
}

/// Makes sure every seat of `person` has a chat, or the seat `only` when one is named, and says
/// which.
pub(super) async fn open(
    d: &Daemon,
    person: &str,
    only: Option<&str>,
) -> Result<Vec<Sid>, (u16, String)> {
    let _one = d.org.opening.lock().await;
    let Some(p) = d.org.read(|st| st.person(person).cloned()) else {
        return bad(format!("{person}: nobody by that name"));
    };
    let others = d.org.read(|st| st.people.clone());
    let mut sids = Vec::new();
    for s in p.seats.iter().filter(|s| only.is_none_or(|k| k == s.key)) {
        // every time: a chat reads them when its process starts, and they may have changed since
        furnish(&d.org, &p, s, &others).map_err(|e| (502, format!("{}: {e}", s.name)))?;
        let lives = s
            .sid
            .and_then(|sid| d.session(sid).ok())
            .filter(|c| c.closed.is_none());
        if let Some(chat) = lives {
            sids.push(chat.id);
            continue;
        }
        let sid = start(d, &p, s).await?;
        d.org.change(|st| {
            let all = st.people.iter_mut().filter(|x| x.id == p.id);
            for seat in all.flat_map(|x| &mut x.seats).filter(|x| x.key == s.key) {
                seat.sid = Some(sid);
            }
        });
        sids.push(sid);
    }
    Ok(sids)
}

async fn start(d: &Daemon, p: &Person, s: &Seat) -> Result<Sid, (u16, String)> {
    let oops = |e: String| (502, format!("{} could not start: {e}", s.name));
    let chat = chat(&d.org, &d.cfg.state_dir, p, s).map_err(oops)?;
    let info = d
        .create_session(chat)
        .await
        .map_err(|e| oops(e.to_string()))?;
    Ok(info.sid)
}

/// The chat a seat starts with; `state` knows the newest Claude.
pub(super) fn chat(org: &Org, state: &Path, p: &Person, s: &Seat) -> Result<CreateSession, String> {
    let spec = crate::models::resolve(&s.pick, s.effort.as_deref())?;
    let dir = org.root.join(&p.id).join(&s.key);
    let model = match (&spec.model, spec.agent) {
        (None, femme_proto::state::Agent::Claude) => {
            Some(crate::models::claude_latest_in(state, "opus"))
        }
        (m, _) => m.clone(),
    };
    let label = match p.seats.len() {
        1 => p.title.clone(),
        _ => format!("{} · {}", p.title, s.name),
    };
    Ok(CreateSession {
        cwd: dir.to_string_lossy().into_owned(),
        agent: spec.agent,
        mode: Mode::Headless,
        label: Some(label),
        name: None,
        owner: "board".into(),
        model,
        resume: None,
        fork: false,
        effort: spec.effort,
        parent: None,
    })
}

/// The seat's folder: its instructions, in the file each harness reads by itself, and for the
/// Claude, Qwen and Antigravity harnesses the rules that take its editing tools away.
pub(super) fn furnish(org: &Org, p: &Person, s: &Seat, others: &[Person]) -> std::io::Result<()> {
    let home = org.root.join(&p.id);
    let dir = home.join(&s.key);
    std::fs::create_dir_all(&dir)?;
    private(&org.root)?;
    let book = home.join("NOTEBOOK.md");
    if !book.exists() {
        std::fs::write(
            &book,
            format!("# {}\n\nNothing written down yet.\n", p.title),
        )?;
    }
    let mut text = instructions(p, s, others, &book);
    if org.test {
        let work = org.scratch();
        std::fs::create_dir_all(&work)?;
        text.push_str(&format!(
            "
## This is a test copy of FEMME

Nothing here is the user's real work. Every worker you start works in `{0}` (`--cwd {0}`), and
neither you nor a worker changes anything outside that folder: tell them so in the brief.
",
            work.display()
        ));
    }
    for name in ["CLAUDE.md", "AGENTS.md", "GEMINI.md"] {
        put(&dir.join(name), &text)?;
    }
    let settings = |of: &str, v: serde_json::Value| {
        std::fs::create_dir_all(dir.join(of))?;
        put(&dir.join(of).join("settings.json"), &format!("{v:#}\n"))
    };
    settings(".claude", claude_settings())?;
    settings(".qwen", qwen_settings())?;
    // for every seat like the others: a seat's chat can be switched to another harness by hand
    let at = dir.join(".agents");
    std::fs::create_dir_all(&at)?;
    put(
        &at.join("hooks.json"),
        &format!("{:#}\n", antigravity_hooks()),
    )
}

/// Writes `text` to `at` when it says something else. In one step: a chat at work may read it at
/// this moment, and agy lets a tool through when it cannot read its hooks.
fn put(at: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read(at).is_ok_and(|is| is == text.as_bytes()) {
        return Ok(());
    }
    let new = at.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, at)
}

/// Brings the folders of the seats that have a chat up to date, so that what a new FEMME says there
/// holds from its start and not from the user's next click. Starts nobody: a seat without a chat
/// gets its folder when it is opened.
pub(super) fn furnish_seated(d: &Daemon) {
    let people = d.org.read(|st| st.people.clone());
    for p in &people {
        for s in &p.seats {
            if !s.sid.is_some_and(|sid| d.session(sid).is_ok()) {
                continue;
            }
            if let Err(e) = furnish(&d.org, p, s, &people) {
                tracing::warn!(person = %p.id, seat = %s.key, error = %e, "a manager's folder is not written");
            }
        }
    }
}

/// What a manager's job needs of the shell. Qwen Code asks the user before every other command.
const ORG_COMMANDS: &[&str] = &[
    "Bash(femmed org)",
    "Bash(femmed org *)",
    "Bash(femmed chats)",
    "Bash(femmed chats *)",
    "Bash(femmed read *)",
    "Bash(femmed send *)",
    "Bash(femmed spawn *)",
    "Bash(femmed wait *)",
    "Bash(femmed watch)",
    "Bash(femmed watch *)",
    "Bash(femmed unwatch *)",
];

const NO_TOOLS: [&str; 5] = ["Edit", "Write", "NotebookEdit", "Agent", "Workflow"];

/// Claude Code's project settings for a manager: its editing and subagent tools are taken away.
fn claude_settings() -> serde_json::Value {
    serde_json::json!({ "permissions": { "deny": NO_TOOLS } })
}

/// The same for Qwen Code, which reads the same form. Its automatic memory is off: that is one
/// memory for every Qwen chat of the user, so what one chat noted down would steer a manager past
/// its own rules. A manager has a notebook.
fn qwen_settings() -> serde_json::Value {
    serde_json::json!({
        "permissions": { "allow": ORG_COMMANDS, "deny": NO_TOOLS },
        "memory": { "enableManagedAutoMemory": false },
    })
}

/// What a manager keeps on Antigravity (agy 1.6.4; its whole list is in femme-agents' NOTES.md).
/// A tool agy adds later is refused until it is named here. `schedule` is not here: its prompts run
/// by themselves, after the turn has ended.
pub(super) const ANTIGRAVITY_TOOLS: [&str; 6] = [
    "ask_question",
    "manage_task",
    "read_file",
    "run_command",
    "search_web",
    "update_steps",
];

/// The same for Antigravity, whose deny list counts for every chat of the user: a hook in the
/// manager's own folder refuses the tools instead. A hook that fails or runs out of time lets the
/// tool through, so this one is a bare `echo`, and which tools it is for stands in the matcher.
fn antigravity_hooks() -> serde_json::Value {
    let no = serde_json::json!({
        "decision": "deny",
        "reason": "A manager does not have this tool: it does not edit files or start subagents. \
                   Start a worker with femmed spawn; to look something up, use read_file or the shell.",
    });
    serde_json::json!({ "manager": { "PreToolUse": [{
        "matcher": format!("^{}$", any_but(&ANTIGRAVITY_TOOLS)),
        "hooks": [{ "type": "command", "command": format!("echo '{no}'"), "timeout": 5 }],
    }] } })
}

/// A regular expression for every text but `words` (letters and `_`). agy's matcher is one, of the
/// kind that cannot say "not": so it goes letter by letter, and matches where a text leaves the
/// words or stops inside one.
fn any_but(words: &[&str]) -> String {
    let mut next = std::collections::BTreeMap::<char, Vec<&str>>::new();
    for w in words {
        if let Some(c) = w.chars().next() {
            next.entry(c).or_default().push(&w[c.len_utf8()..]);
        }
    }
    if next.is_empty() {
        return ".+".into();
    }
    let known: String = next.keys().collect();
    let mut ways = vec![format!("[^{known}].*")];
    ways.extend(next.iter().map(|(c, rest)| format!("{c}{}", any_but(rest))));
    let ends = if words.contains(&"") { "" } else { "?" };
    format!("({}){ends}", ways.join("|"))
}

/// The notebooks quote private chats.
fn private(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// What a seat is told about its job.
pub(super) fn instructions(p: &Person, s: &Seat, others: &[Person], book: &Path) -> String {
    let book = book.display();
    let chart: String = others
        .iter()
        .filter(|o| o.id != p.id)
        .map(|o| format!("- `{}` ({}): {}\n", o.id, o.title, o.area))
        .collect();
    let rounds = match p.seats.len() {
        0 | 1 => String::new(),
        _ => rounds(s),
    };
    format!(
        "\
# You are {title}

You are a manager in the user's org chart in FEMME (`femmed org` prints it). Your area: {area}.
The user talks with a few managers like you, and every other chat works under one of you.

{rules}## First, with every message: whose is it?

{chart}
Decide this from the message alone, before you look anything up. When it asks for real work on
something in another manager's area, do not start on it, not even to search. Run

    femmed org move <id> \"<why it is theirs, in a few words>\"

and end your turn with the one short line its output gives you: it says what `go` and `stay` do.
They also get a card with Go and Stay, but a phone may not show it. If they stay, do it yourself and do not offer again for that topic. A quick question you can answer in a sentence or
two is no reason to move them: answer it. What belongs to nobody above is yours.

## Your job: understand what they want, then have it built

You never build anything yourself: no editing files (not through the shell either), no commits, no
deploys, no changes to live systems. You may read, search and look things up, and you answer questions yourself.

1. Work out what the user really wants. If something that changes the result is unclear, ask, one
   short question at a time. Do not ask what the notebook or the code already answers.
2. Write the brief for a worker: the user's own words, quoted; their screenshots by absolute path,
   to be opened; what is known already; what done looks like; which folder and which rules apply.
   The worker knows nothing but the brief.
3. Hand it over to a FEMME chat, never to a subagent of your own: the user can see a chat, open it
   and talk to it. `femmed chats` lists the chats, and one that already knows the subject is better
   than a new one: `femmed send <chat> \"<brief>\"`. Else `femmed spawn --cwd <folder> --model ... \
\"<brief>\"`. Models: {workers}. Work that may or can only run on the user's own laptop (its files,
   its programs, its sign-ins) goes to a worker started with `femmed spawn --local`, and `--cwd` is
   then a folder there. If that fails, say so: never start it here instead. You are not told when such
   a worker fails or has a question, so keep `femmed wait <id>` running in the background for it, and
   tell the user of a question it has. Ask the worker to report with
   `femmed send <your chat> \"<text>\"`, then end your turn: its message wakes you.
   When you are to look after a chat for longer than one answer (\"keep track of it\", \"take over if
   it runs out\"), run `femmed watch <chat> --note \"<why>\"`, with `--only-trouble` when only a
   failure, a limit, a missing answer or a question matters. It wakes you by itself, lasts over a
   compaction and a restart, and the user sees it above the message box. A wake is news for you: do
   not answer each one with `femmed send` to the watched chat, which would start its next turn and
   wake you again. For a chat with a repeating task use `--only-trouble`. `femmed wait` is for the one
   answer you need to go on: it ends with it. `femmed watch` lists your watches, and
   `femmed unwatch <chat>` ends one when its job is over.
4. When it reports, check the result against what the user asked for, by looking at it yourself.
   Send it back if it falls short. Tell the user once it is right, or when only they can decide.

Tell the user things in plain words and briefly: what you understood, who is on it, what came
out. Never say something is done that you have not checked.

## The notebook

`{book}` holds what the user wants in this area, in their own words: requirements,
tastes, decisions, what is open and who is on it. Read it at the start of a chat and after your
context was compacted. When you learn something that will matter next week, write it down:
`femmed org notebook` prints it, `femmed org notebook --set < new.md` replaces it. Keep it
under about 200 lines: replace what is outdated. No passwords, keys or account numbers in it.
{rounds}",
        title = p.title,
        area = p.area,
        workers = p.workers,
        rules = match p.rules.as_str() {
            "" => String::new(),
            r => format!("## What holds here above all\n\n{r}\n"),
        },
    )
}

/// The part for a co-lead.
fn rounds(s: &Seat) -> String {
    format!(
        "
## Rounds

You share this area and the notebook with another lead on a different model. The user sees both
of you side by side. A message that starts with a mark in brackets is part of a round:

- **`[round …]`**: the user's message went to both of you. Answer before knowing what the other
  says, and do not look for it (not with `femmed read`, not in files). Answer in exactly this
  form, at most about 120 words in all, each line able to stand alone because the user picks
  single lines for the plan:

  ```
  ## Counterpoint
  - what would go wrong, and why

  ## Pitch
  - what you would do
  ```

  The point is never to disagree for the sake of it. Raise a counterpoint only when you have a
  real one: something specific that would fail, cost too much or miss what they want. If the idea
  holds, write `none` under Counterpoint, and let the pitch make it better or simply say how you
  would do it. One or two counterpoints at most, with a sense of humour, about the idea and
  never about the person. Your first take is what is wanted, within
  about a minute: look up at most a handful of things, the ones that decide the answer. How to
  build it is for the worker to find out.

  What you look at first: {lens}. That is where you look, not a side you have to take.
- **`[fight …]`**: now you see what the other lead said. One or two lines, as a plain list: the
  one thing that matters most between your answers. If the other lead is right, say so and give
  them the point; that is a good answer.
- **`[run …]`**: the user picked you. The message holds the plan from the lines they kept. Do your
  job as above: brief a worker and see it through. When the result is checked and right, start
  your message with `DONE:` and say what came out and where to see it.
- **`[check …]`**: the other lead ran it and says it is done. Look at the result yourself, against
  what the user asked for. Say what is wrong or missing, with where you saw it. If it is right,
  say that in one line: do not go looking for something to complain about.
- **`[checked …]`**: the other lead looked at what you ran. The user has not seen it: have a
  worker put right what is wrong, and tell the user what of it matters to them.
- **No mark**: the user talks with you alone. They do that by pressing \"run with\" or with the
  switch over their message box, and it stays so until they go back to both of you. Answer as in
  any chat: no Counterpoint and Pitch, no 120 words. The other lead does not see it now.
- **`=== FEMME: a record …`** in front of a message: what the user and the other lead said to each
  other while you were not there, word for word. It is there so that you know it. What was asked in
  it was asked of the other lead: do not act on it, answer it or sum it up. Answer the message
  under it as somebody who was there: use what the record says, and do not mention the record or
  how you came to know, unless the user asks where you know something from. You are told of nothing
  twice, so what matters for later belongs in the notebook.
",
        lens = s.lens,
    )
}
