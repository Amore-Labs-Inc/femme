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
    pub key: String,
    pub name: String,
    /// The head drawn for it (`desktop/assets/org/<look>.txt`).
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
        seats,
    }
}

const CLAY: &str = "#d97757";
const ANY: &str = "`--model \"opus medium\"` for ordinary work, `--model \"fable high\"` for hard \
    or visual work, `--model \"codex astra\"` or `--model \"gemini neon high\"` for a second pair \
    of eyes";

/// The people as they are at first.
fn roster() -> Vec<Person> {
    vec![
        person(
            "desk",
            "Desk",
            "money, tax, Revolut, subscriptions, mail and calendar, one-off questions, what \
             everyone is doing right now, and jobs that need two managers at once",
            ANY,
            vec![seat("opus", "Opus", "desk", CLAY, "claude opus", "medium", "")],
        ),
        person(
            "femme",
            "FEMME",
            "the FEMME app itself: desktop, phone, daemon, accounts, the agent CLIs inside it",
            ANY,
            vec![
                seat(
                    "opus", "Opus", "femme", CLAY, "claude opus", "medium",
                    "the simplest version that does what he wants, and what it touches that \
                     could break",
                ),
                seat(
                    "astra", "Astra", "femme", "#10a37f", "codex astra", "medium",
                    "how it feels to use, and the bolder version he may not have thought of",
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

/// Everyone of the roster who is not there yet, added; who is there stays as the file has them.
pub(super) fn seat_everyone(have: &mut Vec<Person>) {
    for p in roster() {
        if !have.iter().any(|h| h.id == p.id) {
            have.push(p);
        }
    }
}

/// Makes sure every seat of `person` has a chat, and says which.
pub(super) async fn open(d: &Daemon, person: &str) -> Result<Vec<Sid>, (u16, String)> {
    let _one = d.org.opening.lock().await;
    let Some(p) = d.org.read(|st| st.person(person).cloned()) else {
        return bad(format!("{person}: nobody by that name"));
    };
    let others = d.org.read(|st| st.people.clone());
    let mut sids = Vec::new();
    for s in &p.seats {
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
    let spec = crate::models::resolve(&s.pick, s.effort.as_deref()).map_err(oops)?;
    let dir = d.org.root.join(&p.id).join(&s.key);
    let model = match (&spec.model, spec.agent) {
        (None, femme_proto::state::Agent::Claude) => {
            Some(crate::models::claude_latest_in(&d.cfg.state_dir, "opus"))
        }
        (m, _) => m.clone(),
    };
    let label = match p.seats.len() {
        1 => p.title.clone(),
        _ => format!("{} · {}", p.title, s.name),
    };
    let info = d
        .create_session(CreateSession {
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
        .await
        .map_err(|e| oops(e.to_string()))?;
    Ok(info.sid)
}

/// The seat's folder: its instructions, in the file each harness reads by itself, and for the
/// Claude harness the rule that takes its editing tools away.
fn furnish(org: &Org, p: &Person, s: &Seat, others: &[Person]) -> std::io::Result<()> {
    let home = org.root.join(&p.id);
    let dir = home.join(&s.key);
    std::fs::create_dir_all(dir.join(".claude"))?;
    private(&org.root)?;
    let book = home.join("NOTEBOOK.md");
    if !book.exists() {
        std::fs::write(
            &book,
            format!("# {}\n\nNothing written down yet.\n", p.title),
        )?;
    }
    let text = instructions(p, s, others, &book);
    for name in ["CLAUDE.md", "AGENTS.md", "GEMINI.md"] {
        std::fs::write(dir.join(name), &text)?;
    }
    std::fs::write(
        dir.join(".claude/settings.json"),
        "{\n  \"permissions\": { \"deny\": [\"Edit\", \"Write\", \"NotebookEdit\", \"Agent\", \"Workflow\"] }\n}\n",
    )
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

## First, with every message: whose is it?

{chart}
Decide this from the message alone, before you look anything up. When it asks for real work on
something in another manager's area, do not start on it, not even to search. Run

    femmed org move <id> \"<why it is theirs, in a few words>\"

and end your turn with one short line. The user gets a card with Go and Stay. If they stay, do it
yourself and do not offer again for that topic. A quick question you can answer in a sentence or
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
\"<brief>\"`. Models: {workers}. Ask the worker to report with
   `femmed send <your chat> \"<text>\"`, then end your turn: its message wakes you.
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
",
        lens = s.lens,
    )
}
