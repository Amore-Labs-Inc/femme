# The org chart: a few managers instead of forty chats

The user talks with a few **people**. Each person owns an area, has one or two **seats** (a seat is
an ordinary chat on one model) and a notebook of what the user wants. Every other chat is a
**branch**, filed under a person. Nothing is ever deleted or merged by this: filing is a label.

## Rules

- A manager **never builds**. It works out what the user wants, writes the brief (the user's own
  words, their screenshots by path), hands it to a worker with `femmed spawn` or `femmed send`, and
  checks what comes back against the request before the user sees it. It may read and look things up.
- A person with two seats is a pair of **co-leads**: every message goes to both, neither sees the
  other's answer, and each answers with its counterpoint, if it has a real one, and a pitch of its
  own (a **round**, below). Small things belong in a one-off chat, not here. The **switch** (below)
  can send the messages to one of them alone instead.
- Nobody disagrees for the sake of it. A counterpoint names what would go wrong and why; with
  none, the honest answer is that the idea holds. The same goes for the fight, where giving the
  other side a point is a good answer, and for whoever checks the work.
- Inference has no Claude: not in its seats, not among its workers, not as the small model that
  looks over its messages (DeepSeek does).
- The accountant is Qwen and has only Qwen workers. Every figure names its source; one without a
  source stays empty and marked as missing, and a month a statement covers in part is marked so. It
  makes up no records and takes none that were made up as a source.
- A worker whose turn failed cannot say so itself: FEMME writes its manager one line with the
  reason, and no more until a turn of the worker ends well.
- Workers are FEMME chats the user can open, never a manager's own subagents. In the
  Claude, Qwen and Antigravity harnesses a manager's editing and subagent tools are taken away
  (`.claude/settings.json`, `.qwen/settings.json` and `.agents/hooks.json` in its folder); on the
  other harnesses its instructions say so. The shell stays open on all of them. On Antigravity it
  is a list of what a manager keeps; any other tool is refused with the reason.
- These files are written when a manager is opened, and when FEMME starts for every manager who has a
  chat: what a new version says there is in the folder from its start. A running chat takes new
  hooks (Antigravity) at its next tool call; its instructions it reads only when its own process
  starts, so a manager who runs on over an update still has the old ones.
- `femmed spawn` in a manager's own folder needs `--cwd`: a worker started there would read that it
  is a manager.
- Qwen asks the user before it runs a command. A manager on Qwen may run the ones its job is made of
  without asking (`femmed org`, `chats`, `read`, `send`, `spawn`, `wait`); the rest still ask.
  Qwen's automatic memory is off for a manager: it is one memory for all Qwen chats, and a manager
  has its notebook.
- When a topic belongs to someone else, the user is offered to be moved there (an **offer**). The
  daemon sees to it: the small model looks at each message to a manager and the card shows about
  two seconds later, whatever the manager is doing (a model deep in the work does not stop to ask
  this reliably). A manager may offer by itself too. Go stops the turn that started and takes the
  message along; after Stay, that person is not offered there again for six hours. A quick
  question, a follow-up or a doubtful one is never offered.
- An offer can also be answered in words, for an app that shows no card. When the manager offered by
  itself, its last line says what each word does. Your next message in that chat, when it is only `go`
  or `stay` (also `git` or `kal`, in any case, with `.` or `!`), then does what the button does.
  After Go, typed or pressed, a line in the chat says where your message went. Anything else you
  write there is a message as always and closes the offer for words: a later `go` is a message too,
  and only the card still answers the offer. A message you had sent before the offer, and that the
  manager reads after it, closes it once it is answered; until then the word is for the offer. Only
  your own apps answer this way, never another chat.
- A Go, typed or pressed, takes along what the offer was about: not a message that still waited then.
  A manager that has read that one by now is not stopped, and when it went to both leads its round
  stays. An offer of FEMME's own look is about your newest message, read or not: whoever works on it
  stops.
- A Go or Stay that fails says why and leaves the offer open, so it can be given again. After a typed
  one the reason is a line in the chat too; the word itself stands there only once it worked. Nothing is
  stopped in the old chat before the other one is there to take the message. The message keeps its id
  with the offer: when it may have arrived after all, also over a restart, a second Go does not send
  it twice; it stands in the other chat, with a button to send it again if the agent never got it.

## People

| id | title | seats (`key`: model, effort) |
|---|---|---|
| `desk` (top) | Desk | `opus` (called Neon): gemini neon, xhigh |
| `accountant` | Accountant | `qwen`: qwen |
| `femme` | FEMME | `opus`: opus, medium · `astra`: codex astra, medium |
| `inference` | Inference | `deepseek`: deepseek · `neon`: gemini neon, high |
| `academy` | Academy | `fable`: fable, medium |
| `cola` | Coca-Cola | `opus`: opus, medium |
| `exposure` | Exposure & art | `astra`: codex astra, medium |

## Where it lives

- `<state>/org.json`: which chat sits in which seat, filing, offers, the last rounds. Who there is
  and what each owns is the roster in `crates/femmed/src/org/people.rs`; a change there reaches
  everyone at the next deploy.
- `~/org/<person>/NOTEBOOK.md`: the requirements, shared by co-leads. Private; never in a repo.
- `~/org/<person>/<seat>/`: the seat's folder. `CLAUDE.md` and `AGENTS.md` in it say who it is.
- `FEMME_ORG=<folder>` puts `~/org` elsewhere, for a throwaway daemon. The leads there are told that it
  is a test, and a chat that another chat starts must work under that folder (`<folder>/work`); any
  other folder is refused. Set it on every test daemon with real leads: without it a lead's worker
  starts in the real checkout.

## The switch: one lead alone

Above the message box of a pair is the switch: Astra | Fight | Opus, with both leads' heads. It always
shows who gets the next message. Its value is kept per person on the daemon (`to` in `GET /api/org`: a
seat's `key`, or `fight`, the default), so it survives a restart and stays until the user moves it.

- `run with X` moves the switch to X by itself. From then on every message goes to X only, in the
  same view and history. X answers like an ordinary chat: no round mark, no counterpoint and pitch.
- Moving the switch wakes nobody and stops nothing. A turn that is already running is left to finish;
  the switch counts from the next message.
- Each message to one lead is kept as a **talk** (`talks` in `GET /api/org`), read back from that
  lead's own chat, so its answer is there after a restart. A message the user types straight into a
  lead's own chat counts as missed by the other lead (see the catch-up).
- A lead that cannot answer (its limit is reached, or the turn failed) says so in the view with the
  reason and a `say it again` button, and the switch stays where it is. The message is never passed to
  the other lead and never lost.
- A lead whose agent ended twice within 30 seconds, or would not start, has given up: nothing runs in
  its chat and nothing starts by itself. A message to it, or one still waiting there, says at once that
  it did not get it and why (a round's side too), and is kept with the button. `say it again` starts
  the lead once for that message, also after a restart of the daemon; if that does not help, the
  message says so again and nothing more is tried until the next press. A message typed into that
  lead's own chat does not start it: it is refused with the reason and the way to the button.
- A lead that finds several messages waiting may read them in one go and answer them in one. The
  answer stands under the last; the ones before it say "Answered together with your next message"
  and lead there, and until then they are at work like that one. If it ends in an error, a stop or
  without a word, so do they. A reply shared with a worker's report stands under the user's message.
  In a round, such an answer counts when it has the form asked for; else that side has none.
  This is said only when one agent process read both messages and was still there after the answer:
  every process has a name (`run`), which its read marks and the ends of its turns carry. A box that
  went down in between leaves a message read and never answered, and that one says so.
- A restart of the daemon (every deploy is one) loses no message. What is still to be handed to a
  lead's chat is on a list in the state (`owed`: talks, a round's and a fight's messages, a run, a
  check and what it found) from the moment it is taken until the chat has it, and the next daemon
  goes on there: once each, in order. A message leaves a row in the chat under the id it was sent
  with, which tells whether it had arrived. A row the agent never got (the daemon stopped between
  the two) is replaced and sent, once the chat is back and the agent has not read it for 3 seconds.
  Where the chat does not say (nothing for 10 seconds after it is back, or not back after 2 minutes)
  the message is not sent again by itself: it stands as failed, with the button. So it does after ten
  minutes in which the chat stayed at work, and after the 10 seconds in one that waits for an answer: the
  messages after it are not held up. A chat that was still starting is asked five seconds after its
  first word, over a second restart too.
  A `/` command leaves no row: one that was on its way is not sent again by itself but stands as
  failed, with the button.
- A message taken back in the lead's own chat (Esc right after sending) ends as stopped in the talk,
  with the button; one that was typed there goes. In a round that side has no answer.
- A message the user moves to another person (Go on an offer) leaves the talk for good. Its row stays
  in the chat (`left` in the state keeps it from coming back), and one not sent yet is not sent.
  One that waits for a Codex account, or for its turn behind others there, cannot be moved: Go says so
  in the chat and changes nothing else; the offer is over, and `/api/org/offer` answers 409 with the line.
  The same when the question is not found any more: a message written after the offer never goes instead.
- Only a `/` command is a command. A message that begins with a path (`/usr/lib is full`) is saved,
  shown and answered like any other.
- A message to one lead does not need the other one: it goes though the other cannot start.
- While in solo, the check after a run still happens, but what it finds goes to the lead who ran it,
  who tells the user. The other lead does not speak up in the view.

### The catch-up

A lead the user talks to alone does not hear the round, so the other one is caught up when it is next
spoken to. FEMME copies over what it has not seen, once: the user's messages and the other lead's
answers, as they were, under the heading that they are a record of what was said, not requests to act
on. No lead summarises itself, and tool calls are left out. The lead uses what it reads there without
mentioning it, unless the user asks where it knows something from.

- The record keeps the newest part, up to about 24,000 characters. What was left out is named, with
  `femmed read <chat>` to read it.
- Nothing blind is given: while a round is blind, no lead gets the other's answer to it; a fight shot
  still on is held back as well. A lead in a round never sees the other's answer before its own.
- After a `/clear` the other lead's chat is read from its new beginning. The position is a number in
  that chat and the numbers begin again, so the chat's oldest item is kept with it (`first`).
- The position is kept per lead (`caught` in the state), with the messages the last parts went with.
  A part counts once its message was read. One that was refused, taken back or sent again from the
  lead's own chat (which sends the message alone) gave nothing, and its record goes with the next
  message.

## The API (over `Req::BoardApi`, so an older daemon answers 404 and the app hides the org)

`GET /api/org?since=<rev>&wait=<seconds, 25 at most>`: everything; held until `rev` moves.

```json
{ "v": 1, "rev": 12,
  "people": [ { "id": "femme", "title": "FEMME", "area": "the app itself", "top": false,
      "seats": [ { "key": "opus", "name": "Opus", "look": "femme-opus", "color": "#d97757",
                   "model": "claude-opus-5-6", "effort": "medium", "sid": "01M...",
                   "state": "none|asleep|idle|working|waiting" } ],
      "branches": ["01M..."] } ],
  "filed": { "<sid>": "femme" },
  "archive": ["<sid>"],
  "watch": {"<sid>": [...]},
  "offers": [ { "id": "01M...", "from": "<sid>", "to": "cola", "why": "the contract is theirs",
                "at": 1798136000000 } ],
  "rounds": { "femme": [ { "...": "a round, oldest first, the last 20" } ] } }
```

A round:

```json
{ "id": "01M...", "person": "femme", "text": "what the user said", "at": 1798136000000,
  "stage": "blind|open|fight|running",
  "sides": { "opus": { "state": "thinking|ready|failed", "roast": ["line"], "pitch": ["line"],
                       "shot": ["line"] },
             "astra": { "...": "same" } },
  "same": [ ["opus:roast:0", "astra:roast:1"] ],
  "kept": ["opus:pitch:0", "astra:roast:1"],
  "winner": null,
  "notes": [ { "seat": "opus", "text": "markdown", "at": 1798136000000 } ] }
```

- A line's id is `<seat>:<roast|pitch|shot>:<index>`. A line is markdown.
- `blind`: a side that is `ready` carries no lines yet; both flip at once when neither is
  `thinking`. `peek` opens it early.
- `roast` holds the counterpoints. Empty on a side that is `ready` means it has none.
- `same`: counterpoints that say the same thing though neither side saw the other.
- `shot`: what each side said in the fight, once it has seen the other.
- In `fight` a side that is `thinking` is still taking its shot; both shots show at once too.
- `notes`: what the winner reported and the checker found after `run`.

| Call | Body | Does |
|---|---|---|
| `POST /api/org/say` | `{person, text, files: [{name, blob}], to?, id?}` | co-leads: starts a round, or with the switch on one of them, a talk to that one; one seat: prompts it. `to` is what the switch showed. A message sent twice under one `id` is taken once. The app sends a failed message under the same id again only while its words stand untouched in the box; edited, emptied or typed anew they are a new message. When the message shows among the talks or rounds after all, the box lets go of it and of the error. Without an answer in time the box says that the message may have arrived, and, only until the words, the files or the switch change, that sending it again as it is will not make it arrive twice. Text or a file is enough. Answers `{round}`, `{talk}` or `{sid}` |
| `POST /api/org/talk` | `{person, to}` | moves the switch: a seat's `key`, or `fight`. Wakes nobody. Answers `{to, rev}`: the switch stands there from that `rev` on |
| `POST /api/org/again` | `{talk}` | says a failed or stopped talk again, to the same lead |
| `POST /api/org/keep` | `{round, line, on}` | puts a line in the plan, or takes it out |
| `POST /api/org/peek` | `{round}` | opens a blind round early |
| `POST /api/org/fight` | `{round}` | shows each side the other's answer; each takes one shot |
| `POST /api/org/run` | `{round, winner?}` | the winner (default: the side with more kept lines) briefs a worker; the other checks |
| `POST /api/org/offer` | `{id, go: bool}` | go: the user's message moves to that person, and the answer's `sid` is the chat it went to; stay: the asking chat answers it |
| `GET /api/org/small` | `?since=&wait=` | `{rev, people, filed, archive, watch, offers}` for the phone: people without `branches`, each seat with `since` (ms: its turn's start, or its last item) and `line` (its newest words or tool call; empty in a blind round), each offer with the person's `title`; no rounds or talks |
| `POST /api/org/file` | `{sid, person}` | files a chat (`person: null`: nowhere) |
| `POST /api/org/open` | `{person}` | makes sure its seats have chats; answers `{sids}` |

A file is `{name, blob}` with the blob's hash in hex, uploaded first (`Req::BlobPut`), or a path on
the box as a string. An offer's `from` may be either seat of a pair of co-leads.

A talk, in `talks` per person: `{ "id", "seat", "text", "files", "at", "state":
"waiting|working|done|stopped|failed", "said": [{ "text", "at" }], "why", "with" }`.
`with` is the talk whose answer is the one to this too (empty when that one is not on show). A person's `to` is the
switch (`fight` or a seat's `key`).

An error is `{ "error": "words for the user" }` with a 4xx status.

## The archive

Most open chats are workers somebody else started and the user never spoke to. The lists of the apps put
those away under a row `Archive`; which they are is worked out in the daemon (`org/archive.rs`), so
that every app says the same. An open chat stands on the list while one of these holds, and is in the
archive otherwise:

- the user wrote in it in the last three days. Another chat's message, the task a chat was started
  with by another one, a teammate's message and what FEMME writes itself (a timer, a limit that is
  over) are not the user's word, nor are a `/` command and a button. An answer to a question of the
  chat is;
- it works, or waits for the user's answer;
- it holds a message that the agent has not read, or the user's last one never got there;
- it has a goal that is not met, or something running in the background;
- something happened in it in the last six hours: a worker that is done does not vanish at once;
- it is a manager's own, or runs in a terminal (what is typed there is not known).

Nothing is closed, changed or deleted by it: a chat in the archive opens, answers and is found as
before, and is back on the list as soon as one of these holds again. `femmed chats` shows all.

The apps get it as `archive` in both answers below `filed`, under the same `rev`: open chats only, never a
manager's. The daemon looks at a chat when its state changes or a message is saved in it, and at all
of them once a minute, for what only time moves; `rev` goes up when the archive changed, and no
session's row does. Without the field (an older daemon) nothing is away. When the user wrote is not
kept anywhere, it is read from the messages, which have an index of their own; when they answered a
question is, in `org.json`.

## Watches

A chat keeps an eye on another one (`femmed watch`, `crates/femmed/src/org/watch.rs`; what the user
sees of it is in `docs/desktop-ui.md`). The watches are part of the org's state file, and what
happened is read from what the watched chat has stored: the end of its newest turn, whether anything
was said in it, the chat's status, and for Codex the line about messages that wait for an account.
Each watch keeps what it has told, so one event wakes once, over a restart too, and what happened
while the daemon was away is told after it.

- Something counts once the chat has rested for 3 seconds, so that one that goes on with the next
  message has not stopped; a limit after 20, since FEMME may move the chat to another account. One
  that goes on there by itself was never out. Codex chats do; a Claude chat stands still until the
  next message, also when cswap has moved the box to an account with room.
- Antigravity ends a turn that its quota broke off like a good one, and writes `⚠ Individual quota
  reached. … Resets in 50h15m5s.` as a message of its own behind it. Such a turn counts as out of
  tokens, with the time it names; the same words quoted in an answer, or in a turn on another engine,
  do not. Code: `agy_quota` in `crates/femmed/src/org/watch/event.rs`.
- A turn that ended because one answer reached the most its model may write at once is trouble too: the
  chat shows as stopped, and the line names the `femmed send … "go on"` that continues it. Not when it
  went on by itself. pi, Claude and the agents over ACP (Antigravity, opencode) say so; Codex does not.
- A chat that was told to be out of tokens and works again is told once: the one that watches may have
  taken over. A try that fails at the same limit within 20 seconds does not count, and is not told
  either: out of tokens is news once, and again only after the chat has worked in between. The chip
  has it at once, without the 20 seconds. A watch set on a chat that is out already
  says so in its answer, and wakes when that chat works again.
- While the watching chat works, or waits for an answer, its news wait. A question that was answered
  and a limit that is over by then are not told any more. Each line says when it happened.
- The message starts with `(FEMME:` like every note of FEMME's, so it is never taken for the user's.
  It is sent under an id of its own, which tells the next daemon whether it arrived.
- `/compact` and FEMME's own steps around it are no turns.

Both `GET /api/org` and `GET /api/org/small` have them under the same `rev`, by the chat that watches;
a daemon from before has no such field:

    "watch": {"<sid>": [{"id": "...", "chat": "<watched sid>", "name": "Tide", "state": "working",
                         "note": "...", "trouble": false, "wait": true}]}

Each list comes in the order the apps show it: what needs a look first (`out`, `stopped`, `asks`),
then the rest (`working`, `idle`), and in both groups by when the watch was set.
`state` is one of these, or empty when it is not known yet. `wait` is
there only for a `femmed wait` that runs now, which has no `×`.

| Call | Body | What it does |
|---|---|---|
| `POST /api/org/watch` | `{by, on, note?, trouble?}` | sets a watch, or gives the one that is there a new note; 409 for a ring or more than 20 |
| `POST /api/org/unwatch` | `{id}` | the user's `×`: the chat hears of it with its next message. One that is gone already is no error |
| `POST /api/org/unwatch` | `{by, on}` | the chat ends its own watch |
| `POST /api/org/waits` | `{id, by, chats: [{chat, name, state}]}` | a running `femmed wait` says so every 4 seconds; no chats: it ended |

## Commands for the agents

- `femmed org`: who there is, what each owns, which chats are filed there.
- `femmed org move <person> "<why>"`: offers the user to move there. The agent then ends its turn
  with one line that says to whom, and that `go` or `stay` answers it.
- `femmed org say <person> "<text>"`: says something to a person as the user would.
- `femmed org file <chat> <person>`: files a chat.
- `femmed org notebook [--set]`: prints the notebook of the seat it runs in, or replaces it with stdin.

Nothing is filed, and no model asked, until the user has opened someone's chat. From then on a
new chat is filed after its first turn, by the small model, among the areas above. A chat
spawned by a manager or a branch is filed where its parent is.

## Looks

A seat's look is `<person>-<key>` unless the roster names another (Desk's is `desk-neon`). A head is
a text grid, `desktop/assets/org/<look>.txt`: a palette (`<char> #rrggbb`, one per line),
a blank line, then the rows, one character per pixel, `.` clear. 32 wide, 32 to 40 high. The box is
22 rows high: what is above that, counted from the bottom, pokes out of it. `<look>-b.txt`, when there, is the second
frame of the idle animation.

## Scenes

The select screen is a picture of a place where everybody sits at their tables. A scene is a folder,
`desktop/assets/scenes/<name>/`: `scene.json` and the PNGs it names. `build.rs` embeds every folder
there is; its name in `SCENES` (`desktop/src/org/scene/pick.rs`) switches it on, and it needs
no other code. The app reads every size from the files, and every position from the scene on show: two
scenes share nothing, not the seats, the number of places at a table or the way the arrow keys go.

- **Pixels.** Everything is drawn at one art pixel a pixel and enlarged by whole steps of the screen's
  pixels (2 to 6) in the background when the screen opens. The seats, names and marks lie within the
  middle 480x330; what is outside may be cut off, and the colour of the top left corner goes on around it.
- **`scene.json`.** `size`; `atlas`, the sheet everybody is on; `sprites`, by a lead's `<person>/<seat>` or
  a worker's engine (`claude`, `codex`, `antigravity`, `qwen`, `opencode`, `pi`, `other`), each with an
  `anchor` (the feet) and frames (`src`: x, y, width, height; `ms`) for `working`, `idle`, `waiting`,
  `asleep`; `aliases` (`none` is `idle`) and `fallback` for a state with no frames; `groups`, by person,
  with `leads`, `slots` (the workers' places in the order they fill) and `more`, where the count goes; a
  place has `foot`, `label`, `mark` (the last two are middles) and `hit`; `draw`, the painting order with
  `z`; `loops`; `eggs`; `marks` (`focus`, `waiting`).
- **Who sits where.** A lead by person and seat key, a worker by the engine of its chat, `other` for one
  the scene does not know. When the screen opens those who wait for the user get the first places, then
  those who work, then the newest; whoever sits keeps the place until the screen is closed, and an empty
  one goes to somebody who stands. The rest are counted at `more`: no branch is left out without a word.
  A seat the scene has no name for (a manager moved to another model) takes that person's free place,
  drawn as a worker of the engine they are on now (`other` for one nobody knows), not with the face of
  the model before; the places stay put while the screen is open, also when a chat's state changes.
- **Keys.** Arrows go to the nearest person in that direction; Tab and Shift+Tab go round that person's
  chats and `+N`. Enter opens what has the cursor. Down with nobody below goes into that person's chats,
  and the arrows then walk the open list. A line under the picture (name, area, model and effort, state,
  number of chats, "waits for you") is one row, and two rows under 1200 px wide.
  Enter on a lit `+N` opens its list whichever way it is lit. The open list is the person's it was opened
  for: it closes when they are gone. A name the list would cover moves just past its near edge.
- **Names.** A name stands at its place's `label`: above the mark, or beside or below the person where it
  lies on nobody, on no mark and on no count. One that would (a longer name than the scene meant) goes
  above the mark. A manager with no chat yet is `not started` in the line below only.
- **Stopped chats.** `crashed` and `failed` sit with those who wait, stand in the waiting pose with its
  `!`, count in the `+N` mark when hidden, say their word on the line and are red, in the tree too.
  `paused` and `interrupted` are mostly the user's own stop: at rest in the idle pose, seated after the
  working ones and before the sleeping, no `!`, not red; only the line says the word. A chat that has
  ended (`closed`) sleeps. Two seats of a pair are named without the pair's name, so `Inference · Neon`
  is `Neon` under the pair.
- **Movement.** A still picture that is quietly alive. One conductor (`desktop/src/org/scene/clock.rs`)
  decides who moves, for every scene, whatever its art brings:
  - Everybody and everything rests on the first frame of its state or loop. The poses alone tell the
    states apart, and a new state shows at once. The raised arm and the `!` stay up and still.
  - Nothing moves in the first 2 s. Then one person has a turn every 5 to 9 s: who is at rest blinks once
    (the state's second frame), who works, waits or sleeps shows that frame two or three times within
    about a second. The next one is across the room, never the same one twice in a row, and over some
    minutes everybody has a turn.
  - One loop at a time plays 2 to 3 s, whole rounds, then the surroundings are still for 3 to 6 s. A loop
    with one frame is a still.
  - So at most two things move, a person and a loop, at least 120 art pixels apart and never at one table.
  - The pointer and the cursor move nobody. With "reduce motion" and in low power only new states show.
  - The one timer is set by a drawn frame and sleeps until the picture changes. There is none while the
    screen is closed, hidden, minimised, under the board or a picture, or while a list is open; after
    that it begins with the 2 s again and catches up on nothing. An unfocused window goes on.
- **Loops and eggs.** At most ten loops. An egg plays once for its trigger (`plays` for another number) and
  is not there otherwise: `rare` (one at a time, after `everyMs`, by default two to six minutes), `hover`
  or `click` on its `hit`. A rare one waits until everything rests; a found one plays at once. Nothing
  else moves while an egg plays. A person is always in front of an egg for the mouse.
- **Which one.** `christmas` from 20 December to 6 January, else `bento` from 11:30 to 14:30, else
  `coffee`; one that is not drawn yet is passed over. With two or more, a word in the title bar goes
  through the others and back to `auto`, another scene at every click (kept in `~/.local/state/femme/org-scene`). It never changes by itself
  while the screen is open.
- **When it is not shown.** A scene that does not read whole (the log says why), a person it has no table
  for (the log says why too), or a window with less than 960x660 device pixels for it: the tree. The pictures and their
  textures are given back when the screen closes, and the timer goes with them.

To look at it without a daemon: `FEMME_ORG_FIXTURE=quiet|busy|waiting|crowd femme-desktop`
(`newcomer`: somebody the picture has no place for, so the tree).
