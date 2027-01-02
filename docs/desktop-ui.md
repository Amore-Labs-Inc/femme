# Desktop UI redesign (2026-11-03)

The user's words: "we have to redesign the ui from scratch … transcript mock part delete from
existence … lanes i dont need … left sidebar should be open and closeable and only include my current
active sessions … on the right a hoverable side bar that opens terminal and files, files if i press a
file i can see its rendering (pdf renderer image renderer etc) … in the center the terminal box with
preopened claude code whenever i kick open the app, if there was no claude before it should just be a
terminal, only my input should be visible there, all my images that i attach to the input should be
seen there and hoverable, and the output streamed where the transcript is."

Built by parallel agents, one module each, in their own git worktrees. This file is the contract.
Keep it current: when your module's public API changes, edit your section in the same commit.

## Layout

```
┌──────────────────────────────────────────────────────────────────────────────────┐
│ [femme ▾]  quic 23 ms                                   (nothing else up here)   │  top bar, 36 px
├──────────┬───────────────────────────────────────────────────────┬───────────────┤
│ sessions │  transcript (claude session)  OR  terminal (shell)    │ ▸ terminal    │
│  ● one   │  …streams from the daemon…                            │ ▸ files       │
│  ○ two   │                                                       │               │
│          ├───────────────────────────────────────────────────────┤  (hover strip │
│[ctrl-sh-b]│ composer: text + attachment thumbnails   [send]      │   opens panel)│
└──────────┴───────────────────────────────────────────────────────┴───────────────┘
```

- **Top bar**: the `femme` wordmark is a button: hover or click opens a dropdown (version, check for
  updates, pull requests, accounts, dark mode, reconnect, quit). It must *look* clickable (border/hover state), not like decor.
  The link status stays next to it. No lanes, no palette button, no panel buttons.
- **Notifications**: a session that finishes (`finished`) or gets stuck on a question or
  permission (`needs you`) raises a desktop notification through `notify-send`, named after the
  session; not for the session on show while the window is active. The phone gets the same through
  ntfy (Me tab → Push through ntfy, with the ntfy app subscribed to the topic shown there).
- **Low power** (a Raspberry Pi, or `FEMME_LOW_POWER=1` as a flag, in the environment or in
  `~/.config/femme/desktop.env`; `=0` keeps it off): gpui redraws the whole window on every
  change, so `desktop/src/power.rs` holds bursts (the daemon's events, a terminal's frames) to
  one frame per 50 ms (33 ms everywhere else), turns motion off, draws the desk flat without the
  dot grid, ticks the "thinking… 42s" line every 2 s and lets an unfocused window animate at 10
  fps. The status line says `· low power`. The QUIC readout moves in 5 ms steps and never
  redraws an inactive window. Left as is: the composer's cursor blink (2 frames/s while it has
  the keyboard).
- **Local sessions**: the laptop is a second box. The desktop starts `femmed local` (a daemon
  with its own store in `~/.local/state/femme-local`, one unix socket, nothing public) and shows its
  sessions in the same list with a `local` pill after the name; their terminal tabs end in
  `· local`, and the top bar reads `quic 23 ms · local` (`· local: off` while that daemon is down).
  The sidebar's `+` menu offers `this laptop` as the place of a claude or deepseek chat. Every
  request goes to the box of its session; the phone never sees local sessions (it cannot reach the
  laptop). Design: docs/plan-local.md.
- **Phone notifications used up**: ntfy takes a limited number of messages a day. With fewer than 20 left
  the top bar says `Phone notifications are nearly used up until about 22:20`, and `are used up` when
  none is left: until that time look here for chats that wait. The phone app says the same on its home
  tab. Nothing shows when your own ntfy server gives no count (docs/notifications.md).
- **Left**: sessions only (live ones), newest first, current one marked, grouped by folder (with an
  org, first by person: **Org chart** below) under a header that says the folder's way from home (`~/Documents/Web_Apps/Platform`). A row is named
  by its chat's title: Claude Code's own for a conversation that ran in its TUI (`ai-title` in the
  transcript, or the user's `/rename`), and for a headless chat one a fork of the conversation
  gives after its first turn (`headless/title.rs`, the small model, nothing saved); the agents
  API's name and a label already set win; a reopened conversation keeps the name its last chat
  had (any agent); a chat with no title yet shows its folder. A row is one
  line: the status dot, the title, and at the right end the model's tile (`ui/brand.rs`), an 18 px
  ruled square in the colour of the maker's logo with the maker's mark (Claude, DeepSeek, OpenAI,
  Gemini on its blue-to-purple gradient, Inkling as its four black dots, SubQ as its five
  coloured squares; a letter for a terminal and a maker the table does not know). The tile
  is read from the session's model, not its agent, so it changes when the model is switched
  mid-chat (`/model deepseek`); its tooltip is the model's id. `ctrl-shift-b` and a thin edge
  handle collapse/expand it. The title bar's `+` is the one place a chat starts
  (`sidebar/new.rs`): a menu of two rows. `new chat` starts a headless Claude chat in the home
  directory on femme at once (on this laptop when only `femmed local` is up).
  `previous chat…` lists past chats (below). The model is picked in the chat with `/model`
  (typed, or picked from the `/` menu): it opens a picker over the input
  (`composer/model_pick.rs`), grouped by engine, with the chat's own model marked `now`: Claude
  (opus, sonnet, haiku, fable, each named with the version the daemon starts it on: `opus 5.6`.
  The app asks the daemon for that list when it connects and each time the picker opens, so the
  night a newer model ships the rows name it without a restart; a daemon too old to answer
  leaves the versions built into the app), Codex (gpt astra, terra, sol, luna, and `codex` on Codex's
  default), Gemini (gemini neon, carbon, hydrogen, orchestrator (neon), orchestrator (carbon):
  Antigravity's, as `agy models` lists them), others (deepseek, qwen4 35b (exposure), subq
  savant, inkling 2 mini (uncensored)). Claude's, Codex's and Gemini's tiers then ask their effort; Claude's and Codex's
  levels carry their maker's own description (Claude Code's `/effort` wording, `codex debug
  models`), Gemini's are names only (agy describes none): low to xhigh on neon and hydrogen, low to
  high on carbon, none on the orchestrators. An Antigravity chat is marked on its tier
  (`gemini-4-neon-high` is gemini neon). Codex's levels are per model (`slash::levels`): `ultra`
  (above `max`, runs subagents on its own) on astra, terra, sol and codex, not luna; `persistent`
  (keeps working until the task is done, up to 24 h) on astra, 6.3 being the newest. Arrows move, Enter or a
  click picks, Left goes back from the efforts, Esc closes. What it sends is the prompt the menu
  rows sent (`composer/slash.rs`). A Claude chat switches between Claude's models and deepseek
  itself; a Codex chat switches between Codex's models in place with one prompt,
  `/model astra high` (the daemon picks the newest version Codex lists); an Antigravity chat
  switches between Gemini's models in place the same way, `/model neon high` or
  `/model orchestrator-neon` (agy's `session/set_model`). Another engine (codex, subq savant,
  inkling), a Codex model picked outside a Codex chat, a Gemini model outside an Antigravity chat, or any
  model picked in another non-Claude chat, moves the chat to that engine with its history
  (below); a chat that has not run a turn yet (no prompt sent yet) is instead closed and a new one
  on that model opens in its folder on its box (a new Antigravity chat starts on the Gemini model
  picked; a new Codex chat is then sent the `/model`;
  inkling's on this laptop, whatever box the chat was on: the Local models switch serves it
  there). In a Claude chat `/model maker/model`
  typed whole switches Claude Code to any OpenGateway model. `codex` is a headless Codex chat
  (`codex app-server`, `crates/femme-agents/src/codex.rs`) on the model and ChatGPT login Codex has
  on that machine. `subq savant` is a
  headless opencode chat (`opencode acp`, `crates/femme-agents/src/opencode.rs`) on
  `subq/subq-savant-1.4`, with the key opencode has on that machine. Inkling is pi's `inkling`
  provider, the Local models switch's server on the laptop (Strata or llama.cpp).
  Qwen is Exposure's own harness, Qwen Code on Exposure Inference's Qwen4 35B A3B
  (`Agent::Qwen`, `exposure-qwen --acp` on the shared ACP driver, `crates/femme-agents/src/qwen.rs`),
  installed on the box by `curl -fsSL https://exposureai.org/install-qwen.sh | sh -s -- exp_live_...`
  (the token is the vault's `EXPOSURE_INFERENCE_KEY`); its servers start on demand, so a cold first
  answer takes about a minute. Its approval mode is a session option (Exposure's default auto-edit:
  a shell command comes as a question).
  `antigravity`
  starts a headless chat on Google's Antigravity CLI (`agy acp --dangerously-skip-permissions`, the
  Agent Client Protocol over stdio; `crates/femme-agents/src/agy.rs`) on the model agy starts with:
  like a Claude chat it never stops to ask for a permission, a message sent while it works waits
  for the turn to end (ACP has no steering), and a question it asks in text is answered by the
  next message. `femmed` resumes one by its ACP session id (`SessionCreate.resume`, headless). `previous chat…`
  asks the box (`femme` or `this laptop`) while both are connected, then lists that machine's Claude Code conversations no FEMME chat
  holds (`Req::Conversations { limit: 200 }`: the ones run in a plain terminal, and those of closed
  chats), grouped by project, projects and the chats within them newest first, a heading per
  project. Conversations of any age are there: Claude Code deletes a transcript 30 days after its
  last write by default, and FEMME sets `cleanupPeriodDays` to 3650 in `~/.claude/settings.json`
  on the box (`server/bootstrap.sh`) and on the laptop (`laptop/sync.sh`) to keep them
  (`server/claude-settings.jq`). The project is the known project folder in the chat's path (a shared folder such as
  `Documents/Web_Apps` or home names none), else a known project named in its title, else `other`;
  typing filters the list to chats whose project or title contains the text (Backspace edits it). A
  chat row shows its title (`untitled` without one), then age (`3 m`, `2 h`, `4 d`),
  `in a terminal · opens a copy` while a Claude process still has it open, and folder (`~` for home). Picking one
  starts a headless Claude chat in its folder with `resume: <uuid>` (and `fork` when open), whose
  transcript shows the history; a refusal goes to the status line like any failed start. The same
  list holds pi's sessions, the deepseek and inkling chats (`Req::PiConversations { limit: 200 }`,
  asked at once), merged by age and marked `pi` after theirs (`2 h · pi · ~/femme`); picking one
  starts a headless pi chat with `resume: <session id>`, on the model it last ran on, never a copy: the
  transcript shows the branch the session was left on (`~/.pi/agent/sessions/*/<time>_<id>.jsonl`), the chat
  goes by the session's name or first message, and a session another chat holds is refused (`Conflict`).
  An older daemon that knows no pi request still lists its Claude conversations. `looking…`,
  `no past chats here` and a failed request (both refused) show as rows. A new chat
  is shown once made; one request at a time (the `+` dims meanwhile). Up/Down/Enter/Esc drive the menu wherever the keyboard
  is, a press outside closes it. The foot keeps only the `ctrl-shift-b` hint; the empty list points
  at the `+`. A folder header's `+` starts a Claude chat in that folder. Nothing else on the left (no accounts, no lanes). From a shell on the box,
  `femmed open [--cwd <dir>]` starts the same kind of session, and `femmed open --resume <uuid>`
  goes on with an existing Claude conversation (`~/.claude/projects/*/<uuid>.jsonl`): the chat
  shows what it holds, in its own folder unless `--cwd` says otherwise; one another Claude has open
  is refused until that one exits. A resumed conversation keeps the model and effort it last ran
  on (its transcript's last reply), and a chat keeps its effort across restarts. After a new
  Claude Code is installed (the nightly upgrade), a Claude chat moves to it by itself, as
  `/restart` does in the terminal: once it has been quiet for an hour
  (`FEMME_UPGRADE_IDLE_SECS`) with nothing a restart would lose (no turn, question, background
  task, goal, wakeup, scheduled task or held message), its process starts again on the same
  conversation, model and effort, and a row says `Claude Code 2.1.330 → 2.1.331`.
- **Moving a chat to another engine.** `/model <engine>` in a chat that has run turns (picked from
  the menu or typed: `codex`, `antigravity`, `subq`, `inkling`, `pi`, and from a chat on another
  engine `opus high`, `deepseek`, ...) moves that chat there: it stays one row in the sidebar,
  with its title and folder, the transcript goes on under a line `Moved to codex`, and the tile
  changes to the new maker. Nothing new goes over the wire: the app sends the prompt `/model
  codex` and the daemon does the rest (`crates/femmed/src/headless/handoff.rs`), so a typed one
  works the same. It happens between turns: while a turn runs the line under the input says to
  wait for it or interrupt it. The new engine is given what was said, from FEMME's own transcript:
  the user's and the agent's messages whole, each past tool call as a short note in the agent's
  text (its input, the start of its output). Claude Code, pi and Codex get it as a conversation
  file in their own format and resume it, so the model reads real past turns; Antigravity and
  opencode keep theirs in a store nothing else may write, so the history rides in front of the
  chat's next message (the transcript shows the message as typed). A history too big for the
  engine's window comes along as a summary of its older part (made on Claude's small model, as
  a compaction is) and the newest turns as they were said. The transcript then says `Moving to
  codex: the conversation is long, its older part is being summarized (120 seconds at most)`
  while it is made (a long one in up to six pieces side by side: a 4,200-item chat took 18 s),
  and the `Moved to` line says the older part came as a summary, or that it was left out when
  no summary could be made. It works on any chat with a transcript, whenever it was started:
  the history is read from FEMME's store, so a chat from before this feature, one reopened from
  `Previous chat` and one spawned by another chat move the same way (what moves is what the
  transcript holds: of a Claude conversation reopened when it was already over 4 MiB, that is
  its end). A chat shown as a terminal and a shell do not move (`a terminal chat stays on its
  engine: FEMME keeps no transcript of a terminal to bring along`), and a chat that is
  starting, restarting or compacting says to try again when it is idle.
  Moving back to an engine the chat ran on before goes on with that engine's own conversation,
  which is told what was said since. A message sent while the chat moves is the new engine's
  first. An engine that does not start leaves the chat failed with the reason; `/model` moves it
  on from there too. inkling is served on this laptop only: picked in a chat on the box it says
  so instead. Known limits: Codex's own TUI shows none of the history FEMME wrote for it (the
  model has it), and thinking, pictures and subagents' transcripts do not come along.
- **Spawned chats**: inside a chat, `femmed spawn --model "<name>" [--model ...] [--effort <level>]
  [--cwd <dir>] "<task>"` starts one headless chat per model on the task and prints `<id> <name>`
  for each. A name is as it is said (`opus 5.5 max`, `subq savant`, `gemini 4 neon`, `deepseek`;
  `crates/femmed/src/models.rs` turns it into the harness, its model id and the effort, each with
  a default). Unlike a subagent a spawned chat is a session: it is listed under the chat that
  spawned it (indented; a chevron on the parent folds them and says how many), stays when its turn
  ends, and can be gone on with. `femmed wait <id>...` prints each one's last answer as its turn
  ends (or that it waits on a question, failed or was closed), for up to `--timeout` seconds
  (540), then names the ones still working. A spawned chat is in its parent's project even when
  it was started in another folder (`--cwd`); one whose parent is closed is listed on its own.
- **Quiet rows**: a message that another chat sent (`femmed send`), and a line of FEMME's own, is not
  drawn as yours. It is one grey row: who says it and the first words, `greenhouse plan: The beds are
  drawn…`, or for FEMME what happened, `stone paths ran out of tokens`, and when (`FEMME · ` stands
  before the first words of a line that has no such few words). A click
  opens it whole, a second one closes it. Pictures in it stay visible, and several in a row are
  several rows. It can be selected like any text; a closed row that is selected to its end is copied
  whole. ArrowUp and Esc pass over such a message: it is not yours to edit. What FEMME tells an agent
  under a message of yours is such a row under it. A text of this kind that you paste into an app
  yourself, or share from the phone, stays yours; for messages from before 2027-01-01, and over the
  app's ssh link, that cannot be told, and it is a grey row. One over 4 KB is a grey row until its
  text is loaded, and ArrowUp and Esc pass over it. The agent reads all of it as before. Code:
  `crates/femmed/src/quiet.rs`, `desktop/src/transcript/quiet.rs`.
- **Watches**: inside a chat of any harness, `femmed watch <chat> [--note "why"] [--only-trouble]`
  keeps an eye on another chat and wakes this one with one line when a turn there ends, fails, ends
  without an answer, stands still for want of tokens (and whether another account has room) or
  waits for an answer, and once more when one that was out of tokens works again;
  `--only-trouble` leaves out the turns that end well and those you stopped. It lasts over
  compactions and restarts until `femmed unwatch <chat>`, your `×`, or one of the two is closed;
  `femmed watch` alone lists the chat's own. What happens while the watching chat works comes as one
  message when its turn ends. Above the message box of a chat that watches stands `watching` and a
  small chip for each: `Tide · working` (or `idle`, `asks`, `stopped`, `out of tokens`), what needs a
  look first. Its note is the tooltip,
  a click opens the watched chat, and the `×` ends the watch: the chat is not woken for that, it
  hears of it with its next message. A `femmed wait` shows the same way while it runs, without the
  `×`; one that was killed is gone within 12 seconds. The chips stay in one row; those that do not
  fit are behind a `+3`. Nothing stands there when nothing is watched. A chat on the laptop cannot be
  watched from the server (`femmed wait` works for it), a chat cannot watch itself, and two cannot
  watch each other, nor in a ring. Code: `crates/femmed/src/org/watch.rs`,
  `desktop/src/composer/watches.rs`.
- **Spawned chats on the laptop**: `femmed spawn --local ...`, in a chat on the server, starts the
  chats in the laptop's own `femmed local` instead: with its files, its programs and its own
  sign-ins. For work that may or can only run there. They stand under the chat that started them,
  with the `local` pill, and are opened, written to, stopped and closed like any other. `--cwd` is a
  folder on the laptop, looked up there (`~` is its home); without it, the path the command runs in,
  when the laptop has it too. The server goes there over the link `pc` uses (`ssh pc`), so nothing
  new listens and it can do no more than `pc` can; the task travels on stdin. It needs FEMME open on
  the laptop. A laptop that is asleep, away or without FEMME is an error at once (exit code 1), and
  the chat is never started on the server instead. `femmed wait`, `read`, `send`, `stop` and `close`
  take the ids and handles of these chats too (a label means a chat of the server first), and `femmed chats` lists them with `(local: on the laptop)`: only
  those that a chat of the server started, never the ones you opened on the laptop yourself. The
  laptop is asked only while such a chat may be open (a note in the server's state folder,
  `laptop-chats`), for 5 seconds at most; when it does not answer, the server's own chats are listed
  at once and one line says that the laptop's are not shown (what `ssh` itself said of the link:
  `FEMME_LINK_DEBUG=1 femmed chats`). When
  the link drops, a message is sent again under the same number, which the laptop runs once; if the
  link stays away the command says that it is not known whether it arrived. A chat there reports
  back with `femmed send`, over the ssh name the desktop app has for the server (`FEMME_SSH` in
  `desktop.env`): only that command, and only to the chat that started it. When the server cannot be
  reached it is told `not sent`, and its last message is there for `femmed wait` and `read`. What it
  spawns itself starts on the laptop too, with `--local` or without. Closing the app (an update does)
  does not end what these chats are doing: each agent runs beside the app, and the app takes them
  back when it opens. `femmed wait` sits out a restart; after 15 seconds it says that FEMME on the
  laptop was closed and ends with exit code 1, and run again later it finds the answer. A chat that
  has a question or needs a permission shows it with its choices in `femmed wait` and `read`: you
  answer it in the app. Code: `crates/femmed/src/laptop.rs`.
- **Several chats on screen**: drag a chat's row from the sidebar onto the centre and it opens
  beside the one shown, in a tile of its own: its name and model tile, its transcript, its own
  composer (`app/split.rs`). While it is dragged a chip follows the pointer and the centre is
  outlined. Up to five beside the selected chat, in rows of three. Each added tile has a `×` in
  its top left corner that closes the tile (the chat goes on). The first tile is the chat the
  sidebar has selected, with the right-hand panels as before; selecting a chat that is in a tile
  makes it the first tile, and a chat that closes takes its tile with it. Tiles are not kept
  across a restart of the app.
- **A picture beside the chat**: every picture in a chat (a `femmed show` picture, or one attached
  to a message) has a small `open beside` button under its lower edge, always shown (on an 88 px
  attachment it reads `beside`; a click on the picture still opens the lightbox). The button opens
  the picture in a tile on the centre's right half (`app/dock.rs`): the chat and its tiles keep the
  left half, the message box narrows with the chat, and the picture is fitted whole under a dark
  title bar with its name. The edge between them drags; the width is kept while the app runs, and is
  not capped at the right panels' 480 px. The `×` at the right of the title bar closes it, and so
  does the picture's own button, which reads `close` and stays pressed while its picture is on
  screen. Esc closes it only while the tile has the keyboard (a click on the picture gives it the
  keyboard): Esc in the message box still stops a turn, and an open right panel still takes Esc
  first. A second picture replaces the one there, so there is never more than one. A restart of the
  app clears it. Opening and closing keep the draft, its attachments and the place in the
  transcript; the floating right panels open over it.
  The chats come first: both halves keep 480 px, so in a centre narrower than 966 px (a smaller
  window, a wider sidebar), or with six chats on screen, the picture steps aside and comes back by
  itself when there is room. It also leaves the screen with its chat and returns with it. A hidden picture
  holds no texture but stays decoded, so it comes back with nothing to read or copy. While it is away, or when there is no room to begin with, the button opens the lightbox. Videos
  do not open beside. The co-leads' view draws no pictures, so it has none.
  The picture zooms and pans (`zoom.rs` holds the maths, `app/dock.rs` the tile). The wheel and a
  trackpad pinch zoom about the pointer; `−`, the percentage, `+` and `fit` sit in the title bar, and
  100% is one picture pixel per real screen pixel, whatever the display's scale. From 100% up the buttons stop at whole steps (100,
  200, 300 …); the wheel may stop between them. The range runs from fitted to eight times the real
  size, and a small picture may go further (at least twice its fitted size). A press in the picture
  and a drag moves it: a press that moves less than 4 px is a click, which takes the keyboard as it
  always did. Two clicks in place in a row fit the picture, though the hand moves a little
  between them; a drag, or the release of one, never starts that pair, so letting go after a drag does not reset the view. The picture stays in view, and one smaller than the tile in a
  direction stays centred there. From 100% up the pixels are drawn hard-edged (a nearest-neighbour
  copy made for the tile's size, because the toolkit has no sharp scaling); below it the picture is
  smoothed. While the view moves the picture is smoothed too: it turns hard-edged once the view has
  stood still for a tenth of a second, so a drag makes no copy per frame. With the keyboard on the picture: `+` and `-` step, `0` fits, and the arrows look the way they point, as a scroll does: right shows more of the right side.
  A new picture starts fitted; the same picture keeps its zoom while it steps aside or its chat is
  away, and a closed and reopened one starts fitted. A resized tile keeps a fitted picture fitted and
  otherwise keeps the middle. The wheel over the picture does not scroll the chat; over the chat it
  does not zoom. An SVG shows the pictures it carries in itself; files and addresses it names are not read,
  and nothing is unpacked: a packed one (svgz) is shown as a file, with the words "a packed SVG is not
  shown", and an SVG that has a packed one in it says the same (`viewer/svg_alone.rs`). A drawing (an SVG) has
  no pixels of its own and is drawn fitted, without zoom. A picture that moves is smoothed at every size.
- **Chats talk to each other**: from a shell in any chat, whatever harness runs it (Claude Code,
  opencode, pi, Antigravity, Codex), `femmed chats` lists the open chats, `femmed read <chat>`
  prints one's latest messages, `femmed send <chat> "<text>"` sends it a message (after its
  current turn; `--now` stops the turn and delivers at once), `femmed stop <chat>` stops its
  turn as Esc does, and `femmed close <chat>` ends it for good (a killed agent process is
  started again by its holder; a closed chat is not). A stop that comes before the agent has
  begun the message, or while it still starts, is kept for that message alone: it is stopped as
  soon as it begins, and whatever is written after the stop runs. While a chat moves to
  another engine a message that waits for that one cannot be stopped yet: the stop says so. `<chat>` is an id, a handle or a label only
  one open chat has. A sent message opens with the sender's handle and the command that answers
  it, and a spawned chat's task ends with a line naming its parent and these commands, so an
  agent that has never heard of FEMME can still reply. The same tools are `femmed mcp`'s
  (`crates/femmed/src/mcp.rs`).
- **Fork**: a row's right-click menu reads `rename`, `fork`, `close`; `fork` shows on every chat of
  any engine (Claude, Codex, pi, Antigravity, opencode), dimmed until the chat has a conversation,
  and never on a shell or a terminal chat. It makes a new headless chat on the same engine that
  starts as a copy of it, `<title> · fork` in the same folder, same model and effort, the original
  untouched, no worktree. Each engine makes the copy its own way: Claude copies the conversation
  file, Codex forks its thread (`thread/fork`), pi forks its session (`--fork`), Antigravity and
  opencode fork theirs (ACP `session/fork`); FEMME copies the transcript to match. A message the
  agent had not taken yet when the copy was made is left out of it, and a turn running then is not
  disturbed. `/fork [prompt]` typed in a chat does the same and gives the copy the prompt; the
  original shows `forked into <title>`. A terminal chat is refused with `a terminal chat is not
  forked`. From a shell, `femmed open --fork [--resume <uuid>]
  [--prompt <text>]`; without `--resume`, run inside a FEMME chat, it forks that chat.
  While `femmed local` is connected and the box has an ssh alias, the menu's `fork` asks a second
  question, as the `+` menu asks for the box: `fork on femme` or `fork on this laptop` (the chat's
  own machine first). The other machine has no copy of the conversation, so the desktop carries
  the transcript there first over the ssh alias (`sidebar/carry.rs`: `ssh -C`, one end is a local
  file since the app runs on the laptop; the status line says `copying the conversation to …`,
  and why when it fails), into the same folder if that machine has it, else its home, and then
  asks that daemon for the fork. Only the transcript is carried, not the files the chat edited.
- **Centre**: for a Claude/Codex/Pi session the transcript (top) + composer (bottom). For a shell
  session the terminal pane fills it. The transcript shows what the agent streams: the user's own
  messages (with their attachments as thumbnails, hover = preview), assistant text as markdown, tool
  calls folded, questions as answerable rows. A link in the markdown, and a bare `http://` or
  `https://` address in its text, opens in the system's browser on a click (the pointer turns to a
  hand over it): the words of a link are the target, not the dim address after them, and only web
  and mail addresses go there. A link to a file opens beside the chat ("A file beside the chat"); a
  `javascript:` or app-scheme link is shown, not followed.
  An `Artifact` call (Claude Code's page on claude.ai; FEMME's Claude chats run with
  `CLAUDE_CODE_ARTIFACT=1`) is one line, `artifact · <title> ↗`, whose title opens the page; a
  publish that changed an existing page adds `updated · v<N>`. Its folded body is the plain call.
  A `PushNotification` call (Claude's push to your phone, which femmed sends through ntfy, see
  [notifications.md](notifications.md)) is one line, `🔔 push · <message>`, with
  `sent to your phone` or `not sent: <reason>`.
- **An app's own screen** (`appscreen.rs`, `app/screen.rs`; docs/femme-apps.md, "Building an
  app"): `open screen` on an app in the apps card (an app whose manifest names a library under
  `[screen] lib`) puts that app's screen in the centre, in place of the session, which stays as it
  is underneath. A bar on top names the app and has `close screen`; picking a session in the
  sidebar closes it too. A click or a key on the app is the app's, which is why leaving has a
  button of its own. One screen at a time, and closed or hidden (the window on no visible
  workspace) means stopped: the app uses no GPU in the background and starts from nothing when
  shown again.
  - The app is a shared library loaded into FEMME (`femme-app-host`, which refuses another
    version of the interface). It draws on a Wayland sub-surface placed *under* FEMME's window,
    straight to the compositor from its own thread: FEMME never copies its frames. While it is
    on show the window is see-through, and the desk (`ui::DotGrid`) and the window's root leave
    the app's rectangle unpainted (`ui::Hole`), so the app shows through and every layer of
    FEMME (a card, a menu, the board) is over it like over anything else.
  - Opening goes: the app's page (`GET /api/apps/<id>`, for `screen.lib`) and the feed
    (`GET /api/apps/feed`), both over `Req::BoardApi`; the library is loaded (`~/` is this
    machine's home, a relative path is refused, a missing file is said in words); the window turns
    see-through and is one pixel taller for a moment; then the app starts on its region.
    Hyprland 0.57 keeps treating a window as opaque after it turned see-through until it has seen
    a frame of another size, and shows a black rectangle instead of the app: the extra pixel is
    that frame. Seen with software rendering (shared-memory buffers); not yet checked on a GPU.
  - While it runs: the feed is asked again with `?since=<rev>&wait=25` as soon as it is answered
    and each answer is handed to the app; the pointer, wheel, pinch, keys and focus over the
    rectangle are forwarded (positions in the app's own physical pixels; a key as the place its
    letter has on a US keyboard, since gpui names keys by letter; FEMME's own chords still work);
    the app is asked for intents every 80 ms: `open app <id>` opens that app's card over the
    screen, `close` stops the app and leaves its last words in the centre with `close screen`.
  - `FEMME_APP_SCREEN_ABOVE=1` puts the app over the window instead of under it (nothing
    see-through, no hole), for a compositor that will not show what is under a window: then
    FEMME's own layers are hidden where they overlap the app. On X11 there is no screen yet: the
    centre says so.
  - The app is native code with FEMME's rights, and a crash in it that is not a Rust panic takes
    the window down (chats live in the daemon). It is never unloaded, and keeps its GPU device
    and its engine's threads until FEMME quits.
- **Side questions (`/btw`)**: the `?` button under the board's in the right strip opens a card;
  picking `/btw` in the `/` menu, or Enter on `/btw` alone, opens the same card, and so does
  `/btw <question>` sent from the composer (the question is asked as typed). It lists the
  session's earlier questions and answers (the `btw-<id>` and `btw-<id>-a` items, newest first; a
  question whose fork still runs reads `asking…`). They sit on their own thread (`parent: "btw"`),
  so the transcript never draws them as messages of the conversation and prompt history/Enter
  steering ignore them and asks a new one from its own input: Enter
  sends `Req::Prompt{text: "/btw <question>", how: Queue}`, which the daemon answers beside the
  running turn (it never reaches the agent, so no `how` applies and the composer's "queued" notice
  excludes it). The answer is a fork of the conversation (`claude -p --resume --fork-session
  --tools=`); a fork that succeeds with no text in its result is asked once more, and one that
  still gives nothing is shown as `/btw failed: <the CLI's reason>`, never as an empty reply. Esc, the button, or a click outside closes it.
- **Code** (`docs/coding-mode.md`, `app/code_dock.rs`, `src/code/`): the `±` button under btw's, or
  `ctrl-shift-g`, opens the code beside the chat, where a picture stands too: the chat's git
  repository, or for a manager its workers', as diffs or whole files, unified or split. `coding mode`
  folds the sidebar and gives the code most of the room. The file follows the agent's edits, its
  text is selected and copied with the mouse, a click on a line number begins a comment (they go into
  the message box together, and until then outlive the chat's and the app's end), and earlier versions can be looked at and put back (it asks first). A
  commit's hash or a file's name in a message is a link there when the box has it: one click opens it
  after 0.4 s, `ctrl` and a click at once, a double click selects the word.
- **Latest edits**: a chat that works in no repository offers `the chat's latest edits` there: a card
  (560 px wide, Esc, the button or a click outside closes it) with the session's last 5 changes to
  files, newest first:
  the file, then its lines, removed in red and added in green with 2 lines of context, at most 60
  lines a change (`… N more lines`). It reads the `Edit`, `MultiEdit`, `Write`, `NotebookEdit` and
  `apply_patch` calls of the transcript (`transcript::items::edits`; a subagent's count, a failed
  call does not), fetching the input of a long one (a blob) when the card opens. It is what the
  agent said it changed, not `git diff`: a change made by hand or by a shell command is not in it.
- **Notes**: the `¶` button under diffs' opens your own notes on the chat in the window (`src/notes/`,
  what they are and who sees them in `docs/notes.md`), in a panel of the same kind as the team
  board's. It stays open while you read, write and change chats, and shows the notes of the chat you
  are in; `¶`, `×` or Esc closes it. No agent sees a note unless you tell it to look.
  - A chat with no notes opens on an empty one, ready to type in. It is made with its first letter;
    one left empty is none. A chat with notes opens on the list: title, how long ago it changed, how it
    goes on, and `2/5` for a checklist. `+ new note` makes another.
  - A manager's notes belong to the manager: both co-leads, and the versus screen, have the same ones. A
    chat that works for a manager lists its own, and under `MANAGER NOTES · <name>` the manager's, to
    read and to write in; over its first empty note `<name>'s notes · 3` goes there.
  - `all notes` has every chat's, newest first, each with whose it is, and a search box over their
    text. An opened one names its chat at the top; a click goes there and leaves the note open. It lists the
    box's notes: those on chats of this machine's own daemon are in their chats only.
  - In a note the first line is the title. A click on a tick ticks it. `[] `, `- `, `1. ` and `# `
    at the start of a line make a checklist, bullets, numbers and a heading; Enter goes on with a list, Enter
    on an empty line of it ends it, Backspace at the start of the words takes the mark away, Tab and
    Shift-Tab move a list line in and out. Bold is mod+b, italic mod+i, code mod+e, a checklist
    mod+shift+l; the row of buttons under the note does the same. The marks of bold, italic, code and
    links show only while the caret is in them. A click on a link opens it; an address pasted over words
    links them. Undo is mod+z, redo mod+shift+z.
  - Every change is saved as the typing pauses, and what the phone or another desktop writes comes in while
    the note is open. Until the box has it, what was typed is kept in
    `~/.local/state/femme/notes-unsaved.json`, written with every letter, over a restart too. With the box
    away the note says `kept here, not sent yet`, and one the box does not have yet stands in the list with
    `not sent yet`. A failed send is tried again after 4 s,
    then ever later up to a minute, and at once when the link is back. A file that does not read is put aside as `notes-unsaved.bad-<time>.json`.
    Trouble is named with the note it is about, and so is a disk that takes nothing.
  - What another device wrote comes in place by place: the caret stays among its words, and undo takes back
    what was typed here only. While an input method composes (a dead key too) nothing is sent or taken in.
  - A note that is emptied is not saved so: as long as it is open, undo has its words, and once it is left
    it counts as deleted, with the words it had, also when Backspace was held down. Cleared bit by bit with
    pauses, those are only the few that were left. A new note with a stray letter or two, not sent yet, goes
    without a trace.
  - A note that is selected whole (or cleared) and typed over keeps its old text too: once it is left without
    most of the old lines in it, that text stands under `recently deleted`, and the list says so for a few
    seconds. A few words tried in a new note and erased leave nothing.
  - `delete` takes the note away and the list offers `bring it back`. `recently deleted`, at the foot of
    `all notes`, has those of the last 30 days, each with `bring back`. Older ones are not listed; their
    text stays in the box's database.
- **Team board**: the `▤` button under diffs' opens the team's task board (`app/tasks.rs`, its
  rules in `app/tasks/model.rs`) in a panel of the same kind, 430 px wide and the height of the
  window (Esc, the button or a click outside closes it). It asks the web app through the daemon
  (`Req::BoardApi`, `GET /api/team/tasks`) each time it opens and on `refresh` in its title bar; a
  call that fails shows the board's `error` in the line under the list and keeps the last list.
  - The title bar counts the open tasks of the filter shown (`3 open · mine`). Chips under it pick
    whose tasks: `mine`, one per other member, `all`.
  - The list has three groups with a count each: `IN PROGRESS`, `TO DO`, `DONE THIS WEEK` (done in
    the last 7 days, or with no completion time). Within a group: a place set by hand first, then
    by due date, then by title. An empty group is not drawn; no tasks at all reads `nothing here`.
  - A row is a round tick (empty to do, half pink in progress, filled done), the title (struck
    through when done), `↻` for a recurring task, its category, and at the right the due date
    (`today`, `tomorrow`, `yesterday`, a weekday within 6 days, else `22 Dec`; overdue in red,
    today in pink) or, for a done task with an output link, `↗ output`, which opens it.
  - A click on the tick marks the task done, a right click puts it back to not started, each with
    a `PATCH`, shown at once and put back with the reason if the board refuses. `✎` (with the
    comment count, `✎2`) marks a task that has notes or comments.
  - A click anywhere else on a row opens the task in place of the list: `← tasks` (or Esc) goes
    back, then its title, whose · status · due, its notes (the board's `description`, an editable
    box saved with a `PATCH` when you go back or close the panel) and its comments (who · how long
    ago, then the text). The bottom input becomes a comment box: Enter or `+` posts it
    (`POST …/comments`), Shift-Enter is a new line; a refused comment comes back into the box.
  - The input at the bottom (`new task for <key>…`) adds a task with Enter or `+`, for the person
    picked, or for you under `mine` and `all`.
- **Mail and calendar**: the `@` and `⊞` buttons under the team board's open the user's Gmail and
  Google Calendar (`app/mail.rs`, `app/calendar.rs`, the shared chrome and sign-in in
  `app/gpanel.rs`) in panels of the same kind, 440 px wide until the left edge is dragged. Both
  talk to the daemon's Google sign-in (`Req::Google`, `docs/google.md`); a call that fails shows
  the daemon's words in a line at the bottom (`ok` dismisses it) and keeps what was shown.
  - Sign-in: with no account the panel says `Sign in to see your mail here.` and shows
    `Sign in with Google`; when the daemon has no Google app set up it says so and points to
    `docs/google.md`; when the daemon cannot be asked it shows its error and `try again`. Signing in
    listens once on `127.0.0.1:<free port>` of this computer, opens Google's page in the browser,
    and finishes when the browser comes back (the tab reads "Signed in to FEMME. You can close this
    tab."); while it waits the panel offers `open the page again` and `cancel`, and it gives up
    after 5 minutes. Each sign-in adds an account.
  - Mail: a pill per account (the one shown dark, its `×` signs it out; `+ account` adds one), a
    search line that takes a Gmail query on Enter (empty is the inbox) and `new`. A row is the star
    (`*`, click to star or unstar), the sender, the date (`5m`, `14:05`, `yesterday`, a weekday,
    `Dec 3`, `Dec 3 2025`), the subject and the snippet; unread rows are bold with a pink left edge.
    `more` loads the next page. A click opens the mail (marked read) with `archive`,
    `mark read`/`mark unread`, `star`/`unstar`, `trash` and `reply`; actions show at once and a
    refusal reloads the list. `new` and `reply` open a form (from, to, subject, text, `send`);
    a reply goes out from the account the mail came to, threaded. An HTML mail reads as text with
    each link's address after its words (`Download data <https://…>`) and character codes
    decoded; web addresses in a mail's text are underlined and open in the browser on a click.
    The list is asked for again
    every minute while the panel is open, keeping pages already loaded.
  - Calendar: today and the next 7 days of every account's calendars, merged, under day headings
    (`today · Wed Dec 16`, `tomorrow · …`); days with nothing are left out. A row is the time
    (`09:30–10:00`, `all day`, or `from 22:00` / `until 02:00` across midnight), the calendar's
    colour dot (its name and account on hover), the title (struck through when declined), the
    place, `↗ join` for a call, and when invited `going?` with `yes`, `no`, `maybe` (the current
    answer dark). Past events are faded. Asked for again every 5 minutes while open.
    The bottom row has one switch per account: a click hides that account's events (the switch
    turns plain and struck through) or shows them again; the choice is kept between runs in
    `calendar-hidden` beside the desktop's state files.
  - `FEMME_GOOGLE_FIXTURE=in|out|unset` puts both panels on sample data (three accounts) instead
    of the daemon, for screenshots and try-outs; its sign-in runs the whole loopback flow.
- **Apps and keys**: the `▦` button under the calendar's opens the apps FEMME knows of and the key
  vault (`app/apps.rs`; rules in `app/apps/model.rs`, the opened app in `detail.rs`, `env.rs`,
  `delete.rs`, the vault in `keys.rs`) in a panel of the same kind, 460 px wide until the left edge
  is dragged. It asks the daemon (`Req::BoardApi`, `/api/apps…`, `docs/apps.md`) when it opens,
  every 30 s while open, and on `refresh` (which asks the daemon to look again now). Text is
  selectable; a click on it does nothing: only what looks like a button acts. A call that fails
  shows its words in a line at the bottom (`ok` dismisses it); a daemon that does not know a route
  reads `daemon too old for this, update it`.
  - Two tabs, `apps` and `keys`. `apps`: `in use N` and `all N` (the list is always asked with
    `?all=1` and filtered here, so both counts are known) and a filter (id, title, name, where,
    domains). What the daemon could not reach (`problems`) is a muted `▲` line at the top. Apps are
    grouped under their organisation, else under where and how they run (`web1 · Dokploy`,
    `box2 · services`, `AWS machines`, `FEMME apps` last). A row is the status as a mark and a word
    (`● up`, `▼ down`, `○ stopped`, `▲ error`, `◐ deploying`, `◌ scheduled`, `? unreachable`), the
    id, where it runs, `open screen` for an app with a screen, and `›`, the only way to open it.
  - An opened app (`‹ apps` or Esc goes back): title, status · where · deployed when, its first two
    domains as links (`+N`), its action buttons as the daemon lists them (`stop` asks again:
    `stop? click again`), `logs`, `open screen` (a stub for now: the native app host is not built),
    and the admin command line or a muted `no admin CLI`. Then ENV (Dokploy apps only; the heading
    counts the variables and says `conflict: N`, `pushing…` or `in sync`, with `undo`; while there
    are conflicts a row under it offers `take Dokploy's` and `keep the vault's`, `env/sync` pull or
    push): each name, a plain value or `••••••••`, a state word when it is not synced, `eye` (the
    value for 30 s with `copy` and `hide`, then it is dropped from memory: `apps/secret.rs`; a copied
    value is cleared from the clipboard 30 s later if it is still there) and `edit` (a masked box for
    a secret, never filled with its value; `save`, `save + apply` which restarts or redeploys,
    `make secret` / `make plain` (`env/<NAME>/flag`; plain asks again, since it shows the value),
    `remove` on a second click); `+ add variable` (with a `[x] secret` box). Then DOMAINS, each a
    link; a Dokploy app has `remove` per domain (on a second click) and `+ add domain` (host,
    optional port; when the daemon asks which service of a compose app gets it, the services show as
    choices and the domain goes again with the one picked). Then NOTES (agents read them;
    `edit`, `save` with a `PATCH`), the last 20 EVENTS, the last 200 log lines in a scrolling block
    when `logs` is on, and at the bottom, apart, `delete…`: what goes, `also delete its data
    (volumes)` when there is any, and a field to type the sentence shown; `delete` works only when
    the text typed is the sentence exactly. Nothing is filled in.
  - `keys`: the vault's keys (`Req::Keys`), name and what each is for, with `eye` (`POST
    /api/apps/vault/<NAME>/reveal`, 30 s, `copy`), `replace` (a new value and line), `remove` (on a
    second click) and `+ add key`. A typed value leaves memory with its field once saved or given up;
    closing the panel drops every value on show.
  - `FEMME_APPS_FIXTURE=1` answers from `app/apps/fixture.json` instead of the daemon, for
    screenshots and try-outs; it keeps edits while the app runs and acts on nothing.
- **Subscriptions**: the `$` icon, third on the right strip, opens the right-hand panel's
  `subscriptions` tab (`desktop/src/subs.rs`, words in `subs/model.rs`). It asks the daemon for
  `GET /api/subscriptions` (through `Req::BoardApi`) when the tab opens (not again within a minute,
  so the pointer passing over the strip asks once), then every 10 minutes while the tab is on show.
  The header: `Subscriptions`, the monthly total per currency (`≈ $40 / mo · €18.85 / mo`, dollars
  first), `updated 5 min ago`, and `refresh` (`POST /api/subscriptions/refresh`: the daemon reads
  every source now). Then a row per subscription in the daemon's order (soonest renewal first): the
  name with its detail dim under it, the price (`$20 / mo`, `? / yr` when unknown), `renews Dec 9`
  (`renews today`, `tomorrow`, `in 3 days` within three days, and the row washed pink), or
  `ends Dec 19` in amber for one being cancelled, and a tag for who pays (`Mercury`, `Cem's card`).
  A row with a `manage_url` opens it in the browser on a click. Under the list, when the daemon
  could read it, an `AWS` block: `AWS this month: $6,473 (forecast $8,491) · paid $0, credits
  $6,473`, the month's top services, then one line per past month with a bar for its usage
  (against the biggest month shown) and `$4,934 · paid $0`. Sources that failed are one dim line at
  the bottom (`couldn't read mercury: HTTP 401`). An empty list says `No current subscriptions
  found.`; a daemon that does not know the route (404) says `this box's FEMME is older than the
  app` and nothing more.
- **Speed**: the `»` icon, fourth on the right strip, opens the `speed` tab (`desktop/src/throughput.rs`,
  words in `throughput/model.rs`): the models FEMME's chats ran on, ranked by output tokens a second
  while they write, the median over their model calls (`GET /api/throughput/<days>` through
  `Req::BoardApi`, asked when the tab opens and every 2 minutes while it shows). A period switch
  (`1d`, `7d`, `30d`, `all`). A row shows the rank, the model, its engine, a bar for that speed, and
  one line: `140 tok/s · first 1.3 s · effective 109` (the speed, the wait for the first token, and
  the speed with that wait included). `≈` marks a number worked out from the CLI's transcripts, which
  do not say when the first token came; it goes by itself once enough calls were measured live. A
  model with fewer than 20 timed calls stands grey at the end with `few samples` for a speed, no rank
  and no bar. A click on a row opens the rest, each number with its name: the fastest and slowest
  tenth of the calls, how many model calls and turns it rests on, where the time went (model, tools)
  and the tokens. The list scrolls; in a narrow panel the line wraps between its numbers. Below, when
  the box can read them: Exposure Inference's own per-server speeds; then any source that failed. A
  box older than the count per call shows the same rows without `effective`, ranked per turn. How it
  is counted: `docs/throughput.md`.
  - `FEMME_SPEED_FIXTURE=<path>` shows that JSON file, an answer of the route, for every period
    instead of asking the daemon, for screenshots and try-outs;
    `desktop/src/throughput/fixture.json` is the one the tests use.
- **Chat ↔ terminal**: the desktop has no button or shortcut for handing a Claude chat to its own TUI
  (it had `open in terminal` and mod+shift+t; both are gone). The daemon still answers
  `Req::Takeover { sid, to }`.
- **Dictation**: the menu's "Dictation" switch loads a speech model on this computer (Duyu-small:
  Turkish, English or both in one sentence; on the processor, no graphics memory) and unloads it
  again; the choice is kept in `$XDG_STATE_HOME/femme/dictation`. Its English is clearly weaker than
  its Turkish: about one English word in five comes out wrong, against one Turkish word in fifteen
  (table below), and none of its settings changes that. While it is on, holding Ctrl+Alt (and
  nothing else) in a message box records the microphone (`pw-record`), and letting go writes what
  was said at the caret, or at the end of that chat's draft when another chat is on show by then.
  The next take can be spoken while the last one is still being written; they keep their order. The
  microphone also goes off when the window is left or the chat closes with the keys still down. Esc,
  or any other key, drops the recording, and so does letting go within 0.3 s. Meanwhile the box has
  a neon border and a small moving sound wave over the input (drawn from the clock, not the
  microphone's level), which lies flat while the text is being written. The Fn key cannot be used:
  the laptop's keyboard does not report it to Linux. The model is not part of FEMME: the first
  switch-on downloads it (about 100 MB, about 20 s on a good line; about 190 MB on disk) to
  `$XDG_DATA_HOME/femme/duyu-small` (`FEMME_DUYU_DIR`): the data files of `KaanAydinli/Duyu-small`
  on Hugging Face (Apache License 2.0) at a pinned revision, each checked by SHA-256, and a Python
  of its own with pinned packages, made with `uv`, or with Python 3.12 to 3.14 where there is no
  `uv` (`desktop/src/dictation/install.py`). No code is taken from there: the engine is
  `desktop/src/dictation/engine.py`. Until it is ready the row's tooltip and Ctrl+Alt say what goes
  on ("downloading the speech model, 34 of 56 MB"). When it cannot start, a red dot, the tooltip and
  Ctrl+Alt say why; switching off and on starts clean. When the switch was left on, that download
  starts by itself with FEMME. The model is served by `desktop/src/dictation/server.py` on
  `127.0.0.1`, on whatever port is free (a line in its log says which), so another FEMME or a server
  left behind by an older one is not in the way; a recording is only ever sent to the server this
  FEMME started. The log is `femme-dictation-<pid>.log` in `$XDG_RUNTIME_DIR`, and beside it each
  take has a file of its own (`-<n>.wav`): it is deleted once it is written down, and moved to
  `$XDG_STATE_HOME/femme`, its name said, when that failed. `FEMME_DICTATION_QUANT` picks the
  precision (`int8`, `q4`, `fp32`) and `FEMME_DICTATION_LANG` the language (`mix`, `tr`, `en`,
  `auto`). What is said never leaves the computer.
  Against Odesa-1 Mini, the model before it, on the same 140 recordings on the laptop (RTX 4050;
  2026-12-28; FLEURS test clips of real speakers, the rest made with a speech program):

  | | Duyu-small, int8 | Odesa-1 Mini |
  |---|---|---|
  | words wrong, Turkish: real speakers / dictation | 6.9 % / 2.9 % | 13.9 % / 8.1 % |
  | words wrong, English: real speakers / dictation | 20.0 % / 29.9 % | 2.1 % / 3.9 % |
  | words wrong, both in one sentence | 22.5 % | 13.9 % |
  | delay after letting go, 4 s clips (median) | 0.24 to 0.26 s | 0.40 to 0.51 s |
  | time to load | 1.5 s | 16 s |
  | memory | 0.4 GB of RAM | 4.0 to 4.8 GB of graphics memory, 1.2 GB of RAM |
- **Local models**: the menu's "Local models" switch loads Inkling 2 Mini (uncensored) on this
  computer (with Strata when Strata installed it, else llama.cpp; about half a minute) and unloads
  it again; the choice is
  kept in `$XDG_STATE_HOME/femme/local-models`. While it is on, `/model inkling` in a pi chat
  (`inkling/inkling-2-mini-sq-10`) has a server at `127.0.0.1:8178`, and turning the switch on
  makes sure pi's `~/.pi/agent/models.json` has that provider pointing there: added when missing,
  repaired in place (`baseUrl`, `api`, a missing `apiKey`) when it exists, the owner's own fields
  and other models kept; `FEMME_PI_DIR` moves the folder. A models.json that is not one, or that
  cannot be written, shows a red dot and the reason while the model itself still runs. A server
  already answering on 8178 (another program, or one left by a run killed hard) is reported, not
  adopted; the pidfile `$XDG_STATE_HOME/femme/local-models.pid` lets the next run end its own
  orphan first. The engine's output is in `local-models.log` beside it. Loading is polled for 300 s:
  past that the red dot says so and the server is left running. The model is not part of FEMME.
  Strata's install comes first: its config `~/.local/share/strata/install/strata-inkling-2-mini-sq-10.json`
  (`FEMME_STRATA_CONFIG`) and its server in `~/.local/share/strata/terminal/current`, run with
  `--port 8178 --no-api-key` (the context and offload are the config's). Without it the model is
  expected for llama.cpp in `~/inkling` (`FEMME_LOCAL_MODELS_DIR`) as `llama-server` (or the one on PATH,
  `FEMME_LLAMA_SERVER`) and `inkling-2-mini-sq-10.gguf` (`FEMME_INKLING_GGUF`).
  `FEMME_INKLING_CTX` (16384) and `FEMME_INKLING_ARGS` (offload flags) tune it; `--jinja` is
  passed for tool calling. Nothing leaves the computer. The switch is on the laptop only: the model
  needs that machine's graphics card.
- **Compaction runs on Haiku**: a Claude chat's compaction, automatic or a typed `/compact`
  (same steps, started by the daemon, nothing to resume), is written by Haiku at xhigh,
  about ten times faster to finish than the chat's own model on a long conversation. Claude Code
  has no setting for it and fixes a turn's model when the turn starts, so the daemon does it in
  steps: a `PreCompact` hook (passed with `--settings`) refuses the automatic compaction, the
  daemon interrupts the turn, switches to Haiku, sends `/effort xhigh` and `/compact`, switches
  back to the chat's model and effort, and sends `Continue from where you left off.` Those
  commands show in the transcript. A message sent meanwhile waits for the last step; with `--now`
  (stop and send) the stopped turn is not taken up again. Not for
  gateway models. The hook refuses once in ten minutes per process: if the daemon does not
  compact, Claude Code's next try runs as before.
  The chat always comes back (`headless/recompact.rs`): a step waits until nothing is left in
  Claude's own queue, the steps are saved so a restarted daemon goes on with them, a model picked
  meanwhile is the one it goes back to, and a chat found on Haiku that nobody asked for is put back
  on its model and effort when its turn ends. A chat with no effort of its own goes back to
  `effortLevel` of Claude's settings, else to `auto`.
- **Compaction in pi chats** (DeepSeek and the other OpenGateway models): a typed `/compact`, with
  or without instructions after it, is sent as pi's own `compact` command (pi's RPC mode would
  otherwise pass the text to the model); messages sent meanwhile wait for it. pi also compacts by itself 16k tokens below the window it is
  told, and FEMME tells it at most 256k for a gateway model (`gateway.rs`), so a long chat
  compacts around 240k instead of running into the gateway's long-context price tier.
- **Compaction in Codex chats**: a typed `/compact` is Codex's own compaction (`thread/compact/start`;
  as a message it would be text for the model). It takes no instructions (the chat says so when some were typed), and one sent into a
  running turn waits for its end.
- **Compaction looks the same for every agent**: the strip below while it runs, then the row
  `Conversation compacted, 520k to 36k` where the agent says both sizes (`Conversation compacted`
  where it does not), the context bar down to what is left and its level-up pulse. Claude, Codex,
  pi and opencode say when one starts and ends. Antigravity says nothing: a typed `/compact`
  shows the strip, one it does by itself shows only its end, read from its token counts (a call
  without a word in the chat, then less than half the tokens and at least 10k fewer). Qwen Code
  says the start of a typed `/compress` only. One that fails says why (`Compaction failed: …`),
  and one that never ends (stopped, crashed, FEMME restarted meanwhile) takes its strip and row
  with it at the end of the turn.
- **Compaction hand-off**: while the conversation is being compacted, the transcript says so
  instead of standing on "Thinking": a ruled strip with `compacting the conversation…`, the elapsed
  time and a neon bar that fills from 0 to 100% with its number (an estimate from the clock and
  the conversation's size against how long such compactions took: no agent reports its
  progress; it reaches 95% at the expected time and never claims 100%), and for a Claude chat
  Claude's mark with `haiku 5.5 · xhigh`, who writes the summary (from the daemon's `Compacting the conversation…` row,
  or the composer's own mark for a typed `/compact`; the working line reads
  `✻ Compacting…` meanwhile). When it is done, a compaction shows as one row, `· Conversation
  compacted, 524k to 32k`. Claude Code
  restarts the model with a summary it writes itself ("This session is being continued from a
  previous conversation… Summary: …", after an `<artifact-content-authored-by-others/>` preamble
  when the conversation held artifact content): the summary is Claude's, not a message. Its
  terminal never shows it, the stream of a FEMME chat never carries it, and the transcript on disk
  (read for a resumed conversation or after a TUI phase) drops the line that holds it
  (`isCompactSummary` / `isVisibleInTranscriptOnly`).
  A summary stored as a `UserMessage` by an older daemon is still not drawn as the
  user's: the compact note and that message fold into one muted row
  (`▸ · conversation compacted · summary`), a click shows the summary. That detection is the
  template's prefix, display only.
- **Model fallback**: when Claude Code answers with another model (a model's safeguards refused
  the reply, the usage-credit gate, an overloaded model; Claude Code 2.1.321), the turn shows one
  warning row in `warn_text`, `⚠ fable 5.2 → opus 4.8 · safeguards flagged this message (cyber)`;
  a click unfolds Claude's own explanation with its link. The refused partial reply is retracted:
  its items are deleted and leave the transcript, and the composer's model label follows a switch
  that lasts the session.
- **A message from another Claude session**: Claude Code sessions on one machine message each
  other (`SendMessage` to a name `ListAgents` shows, 2.1.224+). The CLI delivers it as a *user*
  line with `origin.kind: "peer"`; the daemon stores it as `PeerMessage {from, text}` (the
  sender's name and the text without the `<cross-session-message>` framing), never as a
  `UserMessage`, so the outbox does not take a pending prompt off for it and it is not the
  user's words anywhere. The transcript draws it as a card on the *left*, headed `✉ from @name`
  in the accent colour, the text as markdown; a reply follows under it like any turn. It arrives
  mid-turn when the session was busy (a `queued_command` in a TUI transcript) and sits where it
  came. (`transcript/rows.rs` `peer_row`.)
- **A message a restart cut off**: one the daemon had saved and not handed to the agent when it
  stopped (a deploy) no longer stays `queued` for good. Once the chat is back, in any chat and for
  old ones too, it stands as not received, with `didn't get this · resend` under it.
- **The agent shows a picture**: `femmed show <file> [caption]`, run inside a session (the holder
  sets `FEMME_SID`), uploads the file (`BlobPut`) and sends `Show`; the daemon keeps a copy in
  `<state>/uploads/<sid>/` and appends an assistant item whose text is the caption plus an
  `Attached: <path>` line. The transcript draws an assistant row's `Attached:` images as 360×240
  pictures (hover = preview, right click = copy image / open), so the picture stays with the session even when the original file
  goes. Any other file shows as a chip with its name, and a click opens it beside the chat, as a link to it does: a markdown
  file (`.md`, `.markdown`) rendered, anything else (a PDF, text, source) as the files panel's viewer
  shows it, with `↓` to save it. The same holds for a file attached to a user message. Tell the agent in its CLAUDE.md: "to show the user a picture, run `femmed show <path>
  \"what it is\"`".
  A video (`.mp4`, `.mov`, `.webm`, `.mkv`, `.avi`, `.m4v`) goes up as it is when it fits one
  blob (64 MiB) and the phone can play it; one in a container iOS's player cannot open (WebM, MKV,
  AVI, VP8/VP9/AV1, or sound other than AAC/MP3) is converted on the box to an H.264/AAC MP4 with
  faststart first (`femmed show`: ffprobe decides, ffmpeg converts, the name keeps its stem). The
  transcript shows a still of it with a ▶, and a click plays it in the lightbox
  (`desktop/src/video.rs`: `ffmpeg` decodes raw frames and the sound, `pw-play` or `paplay` plays
  it). Only a real video file is opened: a playlist by a video's name is refused, as the addresses in
  it would be fetched; `femmed show` refuses it too, and tells the agent so. Nothing the app shows is fetched from the web by itself: a picture at a web
  address is its words, in messages, notes, mail, tasks and pull requests as in documents. A bigger one goes as a silent, looping animated GIF that ffmpeg makes on the box (640 px,
  the first minute, at most 200 frames).
- **Pictures and memory** (`desktop/src/picture.rs`): a chat draws small copies of its pictures, made
  off the window's thread for their box on this screen (its scale too) and freed when the chat is
  left; the hover preview's copy is made on the hover and goes with the preview. The whole picture is decoded only for the lightbox and the tile beside the chat, off the
  window's thread too, and freed when it is closed or replaced; until it is there the small copy
  stands in its place, enlarged. An animated GIF or WebP moves in both of those (not while another
  window is the active one, the system asks for less motion or the app runs in low power) and stands
  still in the chat, under a `GIF` tag; its frames are decoded one at a time and not kept (one over
  9 megapixels a frame shows its first and the title says `too large to play`). A picture
  over 8192 px a side or 50 megapixels is scaled down and the title says so (`shown at … of …`); one
  that would take more than 512 MB to read is not read and says that it is too large. Never draw a picture of the user's with
  `img(Arc<Image>)`: gpui keeps it, decoded and as a texture, until the app closes.
- **A file beside the chat** (`src/reader/`, the tile of `app/dock.rs`): a click on a link to a file in a
  message opens it in the same tile as a picture, with the same width, `×`, Esc and rules for room;
  without room it opens over the window (the lightbox). Any way to write a file counts: `file:///…`, an
  absolute path, `~/…`, a path relative to the chat's folder, with `%20` and the like, and a place at its
  end: `#heading` (the name GitHub gives it), `#L24`, `:24`, `:24:7`, `:24-31`. A relative one that is not
  there is looked for in the chat's repositories. The file is read from the machine the chat runs on, and
  only what the files panel may read: home and the chat's uploads.
  A markdown file (`.md`, `.markdown`) is rendered, in a repository too, where a `code` button in the bar
  shows it in the code panel; so is the name of one in code (`` `docs/plan.md` ``). A picture, a PDF, a
  `.txt` or `.log` opens in its viewer, a video over the window. Source and other files open the code panel
  when a repository of the chat has them, as before, and the viewer when none has.
  `↓` in the bar saves the file in this machine's Downloads folder and says where.
  In the page, text is selected and copied with the mouse, and a click on text does nothing. Its links open
  other files in the same tile, with `back` (`alt-left`) to the one before at the place it was left;
  `#heading` goes there; web links open in the browser. Pictures it names by a file are shown, and a click
  opens one by itself, with `back`; a picture on the web is not fetched, only linked. Arrow keys, page up
  and down, space, home and end scroll while the tile has the keyboard; the first Esc drops a selection.
  A page on screen asks every 3 s whether its file was written (`GET /api/code/stamp`), and reads it again
  then, at the paragraph or line that was being read: a log that grows can be read while it does. A file
  over 300 KB is read again less often the bigger it is (30 MB: every five minutes); until then
  `read again` in the bar reads it at once. Its pictures are read again only when they were written. A
  file that was deleted stays on the page, with `no longer
  there` in the bar. What cannot be shown is said in a sentence: not there (the page fills by itself once
  the file is), a folder, outside the home folder, not permitted, too big, or no connection with `try
  again`. Markdown over 2 MB shows as text. Only
  the paragraphs near the view are built (`reader/laid.rs`), so a long report scrolls like a short one.
- **The lightbox**: a click on a picture or video, in the transcript or the files panel, opens it
  over the whole window like the board. A video has play/pause, the time, a track to click or drag,
  and the sound; space, left/right (5 s) and `m` work too. `↓` in its title saves the file under
  its name in this machine's Downloads folder and says where. Esc, `‹` or the backdrop close it. A picture of a chat has an `open beside`
  button in its bar when it would fit beside the chat: it closes the lightbox and shows the picture there.
  A markdown file (`.md`, `.markdown`) clicked in the files panel opens the same way, as the page of "A
  file beside the chat": rendered (headings, lists, code blocks, tables, pictures) and scrolling, instead
  of the panel's plain-text page. There `‹` goes back to the page before while there is one, and a `×`
  closes it at once. A file has the `open beside` button too.
- **Subagents** (`Agent` tool calls): the transcript shows one thread at a time. While the turn
  has subagents, a 24 px strip sits at the foot of the transcript box, above the composer:
  `‹ main` first, then one chip per subagent (`● description 1m 12s`, grey `done` when its call has
  answered); the thread on show is lit. A chip, or `open ›` on the Agent's tool row, shows that
  subagent's items (its prompt, tool calls and text, with its own working line); `‹ main` or `Esc`
  goes back (`Esc` only interrupts the session from the main thread). The chips go when the turn
  ends, except an agent launched in the background (its items keep coming after the turn): its
  chip stays, `●` and counting, until the agent reports it stopped, as Claude Code's own list of
  background tasks does. The Agent row stays in the main thread as the way back in. The composer
  is unchanged: a message sent while a subagent is on show goes to the session as always.
- **MCP servers** (`/mcp`; `claude -p` has no `/mcp` panel and cannot run a sign-in): when a call
  to an MCP server fails because its sign-in lapsed, or Claude says a connector needs sign-in (and
  the chat's `mcp_status` confirms `needs-auth`), the daemon puts one row under it, an `Event` whose
  body names the server in `sign_in`: `<server> needs sign-in [Sign in]`. Sign in asks
  `Req::McpSignIn` and opens the claude.ai page that authorizes the connector; the button becomes
  `[Reconnect]` (`Req::McpReconnect`), which ends in `<server> connected` (normal colour) or
  `<server> still needs sign-in`, with `[Restart chat]` (`Req::McpRestart`: a new process reads the
  connectors again) as the way out. A server that is not a claude.ai connector shows the command to
  run instead (`claude mcp login <name>`). Enter on `/mcp`, or picking it in the `/` menu, opens a
  panel above the composer with every server of the chat (`Req::McpStatus`): connected `✓`, needs
  sign-in `[Sign in]`, failed `[Reconnect]`, and last, dimmed, the connectors that need sign-in and
  that the chat never tried to use (they raise no row by themselves). `/mcp` again or `✕` closes
  it. The steps are kept per chat view, not stored (`transcript/mcp.rs`).
- **Goal** (Claude's `/goal <condition>`, 2.1.319+): while the session has a goal, a 24 px strip in
  the subagent strip's dress sits at the foot of the transcript box, above the composer:
  `▸ ◎ goal · <condition, one line, cut with …> · working`, `· not met yet` after the checker said no
  (Claude goes on by itself), then `✓ goal · … · achieved` (mark and verdict in `goal_met`), which
  stays until the next prompt; `/goal clear` or `/clear` take it down at once. Hovering the strip
  shows the condition and the checker's last reason, cut at 220 px; a click opens them under the
  strip (`▾`, a scrolling card at most 220 px tall, so a long goal never pushes the transcript out
  of the pane) and the next click minimizes it again. A goal is at most 4000 characters: Claude
  refuses a longer one and the strip does not show it. Each "not yet" is also a muted row in the transcript,
  `◎ goal not met yet · <the checker's reason, whole>` (a note row shows all its lines now, not the
  first). A Monitor event (Claude's `<task-notification>` line, never a "you" bubble) is such a
  row too, `◷ <description> · <event>`: one of several lines shows the first and unfolds on a click.
  The daemon reads the verdicts from the session's transcript on disk
  (`~/.claude/projects/*/<session>.jsonl`, `goal_status` attachment lines), the only place Claude
  writes them: a headless chat's actor follows that file while a goal is set. `Session::goal` (femme-proto) carries condition, state and
  reason; the strip's colours are the `goal` and `goal_met` theme tokens.
- **Turns Claude starts itself** (Claude Code 2.1.327): a background task's end, a Monitor event
  and a scheduled run (`ScheduleWakeup`, a cron, `/loop`) each start a turn nobody typed. The
  driver says so (`AgentEvent::TurnUnprompted`), the daemon stores a `TurnStart` item for it, and
  the working line counts from that item, so such a turn shows `✻ Thinking…` like any other. A
  scheduled run also gets a muted row before it: `⏰ scheduled run` for a cron, `⏰ wakeup · <the
  reason Claude gave to ScheduleWakeup>` for a wakeup (from the stream's `command_lifecycle`
  `wakeup_source`); read back from a transcript on disk, the row comes from the fire's hidden
  prompt line or the TUI's own `Running scheduled task (<time>)` line, one row per fire.
- **Background tasks** (Claude Code 2.1.319): a Bash command or an Agent the turn waits for is a
  task (`task_started`), and its tool row shows `⇣ background` at its right while it runs. A click
  moves that task to the background (`Req::Background{sid, tool_use_id}`, Claude's `background_tasks`
  control request): the call's result says it was backgrounded, the turn goes on, and the row says
  `in background` until the task's end comes as an event (`task_notification`), which starts a turn
  of its own where Claude reads the output. `ctrl-b` (Claude Code's own key) does the same for every foreground task
  of the chat on show, as `Ctrl+B` does in Claude's own TUI.
- **Background shells and Monitors** (Claude Code 2.1.327): what goes on running across turns (a
  Bash command with `run_in_background` or moved there, a Monitor) has a chip in the strip under
  the transcript, next to the subagent chips: `⟳ description · 14m ✕` for a shell,
  `◷ description · 3m ✕` for a Monitor (the description cut to 40 characters, the whole one on
  hover; the time since the daemon first saw the task). The strip stays while any chip exists,
  also between turns. The list is Claude's own (`system/background_tasks_changed`, the whole live
  set each time, kept as `Session::bg_tasks`; a `local_agent` task has no chip here, its subagent
  chip covers it), so a chip goes when Claude no longer lists the task, and all go when the
  Claude process exits. A click on a chip opens a panel under the strip with the last 12 lines of
  the task's output, read again every 2 s (`Req::TaskOutput`, Claude's `get_task_output`: the
  last 8 KiB); a second click closes it. Only the `✕` stops the task (`Req::TaskStop`, Claude's
  `stop_task`): the chip and the panel go and the task's end row lands in the transcript.
- **Rating a turn** (`transcript/rating.rs`, for the daemon's router): the fold line of the latest
  finished turn (`worked for 3m · 12 tools`) ends in three small words, `good` `fine` `bad`,
  muted until hovered, the picked one lit (`bad` in red). They are the only controls on the line
  (each stops its click, so the fold does not open); a pick is optional, shows at once and is sent
  with `BoardApi POST /api/router/rate` `{"sid","turn","rating"}` (`turn`: the item id of the
  turn's `TurnEnd`); picking another word sends again. Older fold lines show only the word they got,
  not clickable; a turn still going and a turn with no work (no fold line) have none, nor do a
  subagent's threads. When a chat is shown, `GET /api/router/ratings?sid=` (`{"ratings":{"<turn>":
  "good"}}`) brings back what was rated. A daemon without these paths answers an error: nothing is
  shown and nothing is said.
- **A message with no answer in time**: the words stay in the box and the line under it says "No
  answer yet, it may have arrived. Send it again as it is: it will not arrive twice." A second press
  sends the same request under the same id, which the daemon takes once. The second sentence goes as
  soon as the words or the files change, because then it is a new message, and 23 hours after the
  first try, because the daemon knows an id for a day. If the message shows in the
  chat after all, the box is cleared. The box of two co-leads has the same rule (`docs/org.md`).
- **Suggestion line** (`composer/suggest.rs`): 600 ms after the last edit, a draft of at least 12
  characters (trimmed) that is not a `/` command, in a Claude chat, is sent with `BoardApi POST
  /api/router/hint` `{"sid","text"}`. An answer `{"id","effort","model","line"}` shows as one muted
  line under the input, where the red notice goes: a `tab` key and the daemon's `line`. It shows only
  while the input holds exactly the text asked about; any edit, a send or another chat drops it,
  and a 204, an error or an unreadable body is no line. Plain Tab (the `/` menu closed; the menu's
  Tab still completes) takes it, and Tab again gives it back; taken, the line turns accent-coloured
  with `✓ this message runs at <effort> · <line>`. Nothing else takes it (not Enter, not a click),
  and a suggestion not taken changes nothing. Sending with it taken in an idle chat whose effort
  differs: `/effort <suggested>`, the message, `/effort <the chat's own>` (all `Queue`, each sent
  after the previous one's answer; with the chat's effort unknown, no switch back), then
  `POST /api/router/took` `{"id"}`. A message that steers a running turn cannot change its effort:
  the suggestion just goes. The answer's `model` is not used: switching model mid-chat re-reads the
  whole conversation, and a chat is created by the `+` menu before anything can be typed into it.
  At the line's right end, its only clickable thing, `auto off` / `auto on` (lit when on) switches
  the chat shown to follow the router without asking: a suggestion then arrives already taken, and
  Tab still gives it back for that message; it is applied as above (on send, idle chat, switch
  back after). Per chat, off by default, kept across restarts as an empty `drafts/<sid>.auto`
  beside the chat's draft (`composer/disk.rs`); each switch is logged as `router auto: on|off`.
- **Esc in the message box** (`composer/esc.rs`): Esc ends one thing, and only a bare Esc with
  nothing to end interrupts a working session (or takes its prompt back). In order: a dictation
  recording is dropped, the `/model` picker closes, the `/` menu closes, history browsing ends (the
  prompt shown stays in the input), the suggestion line goes (the message is sent as it is, also in
  an `auto` chat), the input method drops what it was composing; each of those Esc presses goes no
  further. Outside the message box, the transcript's selection clears and a subagent's thread goes
  back to the main one first; a panel, card, menu or picture that is open takes Esc for itself. A
  held Esc counts once: Esc presses less than a second apart with no other key between (the key's
  repeats) never interrupt, so the Esc that closed a card, a panel or a menu does not go on to stop
  the turn once the keyboard is back in the message box. To interrupt after closing something, press
  Esc again after a moment. A stop ends the session's background work too (Claude Code stops every
  background agent and shell when an app interrupts it), so while `Session::bg_tasks` lists any,
  the first Esc that would stop the turn (or take the prompt back) stops nothing: the red line under
  the input reads `esc again to stop: 2 background agents stop too` (`shell`s when all are shells,
  `task`s when mixed), and a second Esc within 4 s (at least 1 s after the first, or it counts as
  the first one held) stops. Any other key, another chat or the end of the turn takes the line
  away; after 4 s it goes by itself. With nothing in the background one Esc stops, as before.
- **Selecting text**: all of the transcript's text is selectable, like text on a web page: a drag
  selects across paragraphs, list items and rows, in reading order (pink, the colour of the
  composer's selection), a double click selects a word, a triple click the paragraph (the text
  up to a line break: a line of a code block or of a message), a click elsewhere clears. `ctrl-c` copies
  the selection (paragraphs apart by a blank line, list items and table cells one per line, code as
  it is, no markers or bullets) unless the composer has a selection of its own, which it copies
  instead; `Esc` clears it (and only then goes on to its other work: back from a subagent, interrupt).
  The pointer is an I-beam over text (a hand over a link), and a drag never takes the keyboard from
  the composer. Text is built with `transcript/select.rs`'s `Selectable` (a `StyledText` that takes
  part in gpui-base's window-level text selection, with the links of its spans: a click that did not
  drag opens one), never with a plain `div().child("text")`: only buttons and chips are plain. The
  list builds only the rows on screen and gpui-base drops a selection whose end row is gone, so a
  selection lasts while the rows of its two ends stay in view (at least in part): a drag can scroll
  the list at its edge only while the row it began in still shows, and scrolling that row away ends
  the selection. A text a row cuts short with an ellipsis cannot be selected (its open row shows it
  whole).
- **Pictures, right click**: a composer chip and a thumbnail in the transcript open a small menu at
  the pointer, drawn by `ui/ctx.rs`. A chip that is a picture offers `copy image`, `open` and
  `remove`, any other chip `open` and `remove`, a thumbnail `copy image` and `open`; the left click
  is unchanged. `copy image` puts the picture on the system clipboard through `ui/clip.rs`: gpui does
  it on macOS and Windows, `wl-copy` (Wayland) or `xclip` (X11) is run for it elsewhere. A PNG goes as
  it is and any other raster is re-encoded as a PNG with its EXIF orientation applied (the programs
  that take a pasted picture read PNG); an SVG has no `copy image`. A helper that is missing or fails
  is said under the composer's input, or in the transcript's dismissible note. `open` keeps the
  hover preview on screen until Esc or a click elsewhere. `Esc` and a click outside close the menu;
  `Esc` goes no further, so it does not interrupt a working session, and while the menu is up nothing
  behind it takes a hover or a click.
- **Right**: a 28 px hover strip with three icons, `terminal`, `files` and `subscriptions`
  (see **Subscriptions**). Hovering or clicking an icon
  opens the panel (320–480 px, resizable) with that tab (the strip between the icons opens nothing); it closes when the pointer leaves it and nothing
  is focused inside, or on `ctrl-k`. `terminal`: the session's panes as tabs, `+` opens a shell in
  the session's directory, `close` closes the pane. `files`: the session's directory as a tree;
  a click shows the file in the panel (images, PDF, text/code; a markdown file opens in the
  lightbox, rendered). Files dropped on the
  panel go up into the folder on show (on a folder's line: into it; folders are refused), as do
  copied files and a pasted picture (`paste-N.png`) on Ctrl-V; each shows at once at its sorted
  place, greyed with a spinner and `uploading 3.2 / 30 MB`, one file after the other (`2 / 5` in the
  header), `failed · retry` when refused. The `↓` on the line under the pointer, or Ctrl-C on the
  cursor's line, saves the file (a folder as `<name>.zip`) in the download folder under a free name
  (`x (2).pdf`) with `open folder`; Shift+`↓` asks where. Ctrl-C also puts the file on the
  clipboard (`wl-copy`/`xclip`, `text/uri-list`), or its path as text when neither is there.
- **Overlays**: accounts (from the menu) is a modal card over the centre, like the web app's
  accounts page (board `assets/index.html`, "Me" page): per account a row with the email, the active
  marker, the per-model line (`fable 71% · November 5 at 02:59`), 5 h and 7 d bars with the reset
  time, and **two editable caps** (5 h %, 7 d %) at which the box rotates off that account; an AWS
  line; API keys with revoke / connect GitHub / add (name + optional GitHub token); sign-out is NOT
  shown (the desktop has no cookie). Under the keys, **model providers**
  (`accounts/providers.rs`, the daemon's `/api/providers` routes in `crates/femmed/src/providers.rs`,
  asked with `Req::BoardApi`): OpenAI (ChatGPT, for Codex), Google Antigravity, OpenGateway,
  Subquadratic, DeepSeek and OpenRouter (opencode's keys) and TypeSafe, each with what it is used
  for and `signed in as <email>`, `signed in`, `key set`, or in red `not signed in` / `no key`.
  A signed-in Codex also shows its plan (`· plus plan`) and its usage windows as a Claude account's
  bars (`5h [bar] 24% · 3h 0m`, `7d ...`), from Codex's `account/rateLimits/read` (the daemon asks
  at most once a minute); no usage is shown when that read fails. `sign in` starts the tool's own
  sign-in on the box: Codex (the Codex card's own sign-in: it adds an account, or renews the one it is for; the first account becomes the box's at once, a further one does not move the box) shows `open the sign-in page` and the code to enter there (15 minutes); Antigravity (`agy login
  --no-browser`) shows the page and a box for the code Google shows after signing in. The card
  reads the list every 3 s while a sign-in waits. `add key` / `change key` opens a masked box; the
  key goes to that tool's own file (`~/.config/opengateway/key`, opencode's `auth.json`,
  `~/.config/typesafe/key`, mode 600) and is never shown again. `Esc` or the `‹` button closes it.
  - **Codex accounts** (a card under the Claude one; `accounts/codex*.rs`, the `codex` key of `GET /api/accounts` and the routes `/api/accounts/codex/…`): numbered rows, the account in use marked `active`, disabled ones dimmed, a red line for a sign-in that does not work (`sign in again`: remove it, then add it again), `5h` and `7d` bars with the reset time, the two caps (`rotate at 5h [ ]% 7d [ ]%`, 50 to 99, empty for the default), `switch` (not for the account in use or a signed-out one), `disable` / `enable`, `remove` (asks first; for the account in use it says what the box does then, and is refused while Codex runs), `+ add` (a device sign-in: the link opens, the code shows until the account is stored; `cancel`, then `close` once it has ended) and `move off an account at its caps` (the rotation switch). The OpenAI row's `manage accounts` scrolls the card here. The card re-reads the accounts every 10 s while open, so a finished sign-in shows up without a click. `FEMME_ACCOUNTS_FIXTURE` answers these routes from memory too.
- **Pull requests** (`femme ▾ ▸ Pull requests`, `desktop/src/prs.rs` + `prs/view.rs`): a card over
  the centre like accounts. Left, the box repo's open pull requests (`Req::Prs`): `#n title`, branch,
  `+adds −dels`, author; up/down move the selection. Right, the selected one: title, branch and
  author, its link (a click opens the browser), its description as Markdown (the transcript's
  `md_view`), `Watch demo` when `Pr::video` is set (`Req::PrVideo` → the lightbox: a GIF as a
  picture, anything else in the player), `Merge & deploy` and `Close PR`. Both act only on the
  second click, on a confirm row that says what happens (`Esc` cancels it). A merge notes
  `ServerInfo.deployed` first, sends `PrMerge`, then asks `ServerInfo` every 5 s for 10 min: the
  strip under the title says `#n merged · deploying… 1m 05s`, then `#n deployed <sha>`, or that the
  box still runs the old commit. Errors show in the red strip; a daemon without the requests is
  "daemon too old for pull requests". `refresh` in the title bar and every open read the list again.
  `Esc` or `‹` closes it; the deploy watch goes on while it is closed.
  **Conflicts**: a row whose `Pr::mergeable` is `Some(false)` carries a red `conflicts` pill (`None`:
  a faint `checking`; `Some(true)`: nothing). `Merge & deploy` stays the main button on it too, with
  a line under the buttons: `conflicts with main: Claude resolves them, then it merges and deploys
  by itself`. The daemon answers that `PrMerge` with `Ok` as for a clean merge, but queues it
  behind a conflict fix (`Pr::merging`); the card reads the list after every `Ok`: the pull request
  gone means merged (the deploy watch above), still there with `merging` means queued. A queued one
  shows an accent `merging…` pill, the detail says `Claude is resolving the conflicts; it merges and
  deploys by itself` and has no merge or fix button (`Watch demo`, `Close PR` and an `Open fix
  chat` stay). The card reads the list every 10 s until it leaves the list (open or closed, past the
  60-read cap), then watches its deploy; listed again without `merging`, it says the fix stopped.
  `Fix with Claude` sits beside `Merge & deploy` on a conflicting row for steering: `Req::PrFix` →
  `Resp::Session(sid)`, a real Claude chat labelled `fix #n` that merges main into the branch,
  resolves, tests and pushes; the card closes and the centre switches to that chat
  (`Net::set_current`, as a sidebar click). While `Pr::fixing` is set the row shows a `fixing…` pill
  and the detail `Open fix chat` in its place. While anything is merging, fixing or `checking`, the
  open card reads the list every 10 s, at most 60 times per opening. An older daemon that refuses a
  conflicting merge reads `#n conflicts with main — Fix with Claude` (other errors as the daemon
  says them). The footer's `Auto-fix conflicts after a merge` toggle is `Req::PrAutoFix`
  (`on: None` reads it at open, a click sends `Some(!cur)`; off by default; hidden when the daemon
  does not know it): with it on, each merge starts a fix chat for every `claude-update/*` pull
  request it leaves conflicting (uses Claude usage).
- **At start** (once connected): the newest live Claude session is shown (one that crashed, failed
  or lost its holder does not count); none → a new headless Claude session in the home directory is
  created and shown; `claude` missing on the box (the create fails) → a shell session. The user
  never sees an empty centre for longer than the connect. Later, a new Claude session that appears
  while a shell is on show (`claude` typed in it) takes the centre, once.
- Its left edge drags, to make it wider or narrower (never under 320 px, and it always leaves
  320 px of the window). The width is kept until the app closes.

Skin: keep FEMME's identity (fonts VT323 / JetBrains Mono / Schibsted Grotesk, ink borders, black
title bars, the logo) but the work surface is paper, not pink: pink is the desk margin and accents.
Tokens live in `theme.rs`, helpers in `ui.rs`: use them, never hard-code colours.

Dark mode: the `femme ▾` menu has a `Dark mode` switch between `Accounts` and `Reconnect`; it flips the
theme at once in every window and keeps the menu open. `theme.rs` holds two palettes with the same token
names (`LIGHT`, `DARK`) and a colour is read through its accessor (`theme::ink()`, `paper()`, ...) each
time it is drawn, so nothing is rebuilt on a flip: never keep one colour in state, a static or a cache
and draw with it later, derive it when you draw. What is costly to build (the code colours of
`viewer/highlight.rs`, the dot grid's tile, the terminal's skin) is kept once per palette and picked
with `theme::is_dark()` as it is drawn. Ink and paper swap (light ink on a near-black desk with a dim
pink dot grid), hover and neon stay pink, title bars stay dark with pink lettering (`bar`,
`bar_text`), and a label takes the colour that reads on its fill (`on_accent`, `on_accent_strong`,
`text_on`; `ink()` and `muted()` do not read on the pink fills in dark, and a child that sets its own
colour keeps it while its row is pressed), so a new fill is checked against both palettes: the tests
in `theme/tests.rs` hold every pair a screen relies on. The terminal grid (`Palette::femme`), the code
colours (`viewer/highlight.rs`) and the board follow the theme; the board's PNG export and a PDF page
stay light (a picture goes to Claude, a page is white paper). The choice is the word `dark` or `light`
in `$XDG_STATE_HOME/femme/theme`, else `~/.local/state/femme/theme` (beside `board.json`), read before
the first window opens (no file is light) and written on every flip.

Eye care: two opt-in switches in the `femme ▾` menu under `Dark mode`, both off until turned on
(`eyecare.rs` wires them; the choice is the words `blink` and `warmth` in `$XDG_STATE_HOME/femme/eyecare`,
beside `theme`, and a missing or broken file is "both off": a camera and a screen tint are never turned
on for the person). The aim is eyes that feel well after a day at the screen with as few interruptions
as that takes: every nudge has a study behind its numbers (in the code's notes), none has to be
answered (the two with a card have buttons, and leave by themselves when they are not pressed), and
each is held for a moment when it costs least. Each has a heart of its own colour: pink for a blink,
teal for the hourly rest, yellow for the blinking exercise (`heart::colour`).

- `Eye care` (`eyecare/blink.rs`, crate `crates/femme-blink`): while FEMME is the active window, and
  for 20 s after so an alt-tab does not flap it, ffmpeg reads the webcam (`/dev/video0`, 640x480) and a
  thread finds the eyes and follows whether they are open. A pixel eye at the right end of the top bar is
  drawn exactly while the camera is on: grey with no face in view, shut for a moment at every blink and
  for as long as the eyes are kept shut. Eyes shut for a second or more are resting, not blinking, for
  however long: no heart comes, and the time counts as away from the screen (how open these eyes read is
  learnt only while they are open, so a long rest does not come to look like open eyes).
  No frame leaves the process and none is stored; only "open" and "closed" survive a frame. With nobody
  in view for two minutes (`care::AWAY_AFTER`) the camera goes off by itself, and with it the top-bar
  eye: a camera is not left watching an empty chair. It comes back at the next sign of the person, a key
  or a move of the pointer in the window, or the window becoming active again (`EyeCare::stir`); the
  switch itself stays on. Three things come of the watching:
  - Blinks. A blink counts when it shuts the eye (half blinks and glances down do not: the tear film's
    break-up time runs from the last complete blink). 10 s without one (`femme_blink::DRY_AFTER`, the TFOS
    DEWS II cut-off for a healthy tear film) is a dry moment: the white of the top-bar eye turns pink
    and the small pink winged heart (`eyecare/heart.rs`) rises at the right of the window, off the
    text, and hovers there until the next blink pops it. It floats off instead when the dry moment
    ends with no blink seen (nobody in view, the eyes shut, the camera off), or after a minute as a
    guard. Every dry moment sends one (the owner's choice; people reading blink about 4.5 times a
    minute, so it can come a few times a minute then). It says nothing and has
    no card. Its layer covers the whole window and the heart takes no input: clicks, drags and text
    selection under it work as if it were not there.
    A camera that gives fewer than about nine frames a second (a dark room) cannot show every blink:
    the watcher then says no dry moment rather than a wrong one.
  - An hour at the screen. `femme_blink::Breaks` counts the time the eyes are on the screen; five
    minutes away from it (nobody in view, eyes shut, or the camera off) start the count again by
    themselves. After an hour with no such rest (a five-minute break in every hour is what lessened
    eyestrain in the field studies, Galinsky et al. 2000 and 2007) a teal heart comes with a card
    under it: `rest your eyes`, `An hour at the screen without a rest. Take five minutes away from
    it.`, and the buttons `not now` and `ok`. It comes at the next moment the session on show is
    working (a prompt was just sent: the cheapest moment to be interrupted), or after ten minutes at
    the latest. `ok` pops it, and it asks again 20 min after it was shown if no rest was taken;
    `not now` sends it off for an hour; unanswered it floats off after 30 s (at once when the person
    leaves) and is not shown again for 20 min.
  - Slow blinks. Three times a day, at least three hours apart and never in the first twenty minutes
    of a face in view, a yellow heart offers the `blinking exercise` on its card: `15 slow blinks to
    wet your eyes: close, squeeze, open. The camera counts them.` (the routine that came out best in
    Wolffsohn et al. 2025), with the buttons `not now` and `start`, at a calm moment as above.
    `start`, or simply a first slow blink, begins it: the card counts down as the camera sees the
    eyes shut for a second or more (`12 to go · close, squeeze, open`) and its one button is `stop`.
    At none to go it pops. `not now`, `stop`, an offer unanswered for 30 s or a begun exercise with
    no slow blink for 20 s send it off, and it asks again an hour later at the earliest (two, four,
    then eight hours when it is left undone again and again).
    The finished ones are kept, one unix time a line, in `eyecare-exercises` beside `eyecare`.
  A card (`care::Card`) sits still under the hover point and is the only part of the heart's layer
  that takes the pointer: its buttons act, a click on the card itself does nothing, and nothing else
  on screen is covered. A press is `heart::Answer`, which `eyecare/blink.rs` hands to `Care::answer`.
  What to show and when is `eyecare/care.rs`: a state machine with no clock or window of its own, told
  the watcher's events, the buttons' answers and the time, so every rule above is tested without
  waiting an hour.
  A watch that stops by itself (no camera, another app has it, no ffmpeg) puts a red dot on the menu row
  with the reason in its tooltip, and is tried again every 30 s. `FEMME_BLINK_SECONDS=6` changes the dry
  limit (for eyes that dry fast), `FEMME_BLINK_SOURCE` names another camera (`/dev/video2`) or a video
  file to watch in a loop instead (demos, tests), `FEMME_EYECARE_SPEED=120` runs the hour and every
  other wait of minutes or hours 120 times as fast (and then writes no finished exercise to disk). `cargo run --release -p femme-blink --example watch` prints what
  the watcher sees, without the app. How the eyes are read, the two bundled models and how well it does
  on labelled videos: `crates/femme-blink/models/README.md` and `crates/femme-blink/training/README.md`.
- `Screen warmth` (`eyecare/warmth.rs`, `warmth/hypr.rs`): the whole screen's colour temperature follows
  the clock through Hyprland's `hyprsunset` (`hyprctl hyprsunset temperature <K>`; the daemon is started
  when it is not running): 6500 K, no tint, from 07:00 to 19:00, a straight line down to 2700 K at 20:30,
  2700 K through the night, back up between 06:00 and 07:00. The clock is read once a minute; a jump of
  more than 150 K (switching on or off, starting in the evening) fades in 100 K steps, and a tint is sent
  again at every look, so it is back within a minute when hyprsunset restarts or one of its own profiles
  takes the screen. Switching off or quitting returns the screen to no tint (a SIGTERM, Ctrl-C or SIGHUP
  quits the app as the menu's Quit does, `lib.rs` `quit_on_signals`; only a crash or SIGKILL leaves the
  tint, until `hyprctl hyprsunset identity`), and while the switch is off the screen is never touched. The
  hours are from the research on evening light (keep it low in melanopic terms from 3 h before bed, Brown
  et al. 2022; the module's notes hold the sources and what is only a comfort choice).
  `FEMME_WARMTH_NOW=21:15` pretends it is 21:15. Without hyprsunset the row shows a red dot and
  `needs hyprsunset (Hyprland)`.

## Org chart

With an org on the daemon (`docs/org.md`: a few people the user talks with, each owning an area) the
app gets its own screens for it, in the look of a fighting game's character select. A daemon without
one answers 404 and the app is as it was. Pictures only: `FEMME_ORG_FIXTURE=<scene>` (`start`, `blind`,
`open`, `fight`, `run`, `astra`, `solo`, `limit`) puts an invented org in the app that thinks, answers and moves by itself and
sends nothing anywhere.

- **Heads** (`org/head.rs`): each seat is a pixel head kept as a text grid (`desktop/assets/org/`, its
  `README.md` has the format), painted square by square on whole device pixels. The box is lower than
  any head, so every head breaks out over its top edge. Working: the head moves between two frames.
  Waiting for the user: a yellow `!`. Asleep: greyed, with a `z`, and in full colour again under the
  cursor. A seat with no chat yet is in full colour. A look with no file is a robot in the seat's colour.
- **The archive** (`sidebar/archive.rs`, docs/org.md "The archive"): the last row under a person in the
  sidebar, `Archive` and how many chats it holds: the ones the user has not written in for three days
  and where nothing is going on. A click opens it and closes it; it is closed at first, and this
  machine remembers which are open (`~/.local/state/femme/archive-open`). Each person has their own;
  the chats of all folders share one at the end of the list, and a folder with no other chat has no
  heading. Where there is none to put away there is no such row. A chat on screen stays where it is in
  the list until it is left. The strip of dots leaves the archive out. The app starts with the list as
  it last was, until the daemon has answered: whose each chat is, and the archive, are kept in
  `~/.local/state/femme/org-list.json` (nothing anybody said is in there).
- **The select screen** (`org/view/scene.rs`, `org/scene/`): `ctrl-shift-o`, the small tree in the
  sidebar's title bar (on top of the strip when it is folded), or a click on the head in the corner.
  A pixel picture of a house (a bento house at lunch, a coffee house the rest of the day, a Christmas
  market from 20 December to 6 January; the word `scene: …` in the title bar switches): every manager at a table with their workers round it, drawn by what each
  is doing (docs/org.md, "Scenes"). The managers' names are always there, a worker's shows under the
  pointer and the cursor. A click on a manager opens them, one on a worker opens that chat. `+3` at a
  table counts the branches it has no place for (`+3 !`: one of them waits for you) and opens the list
  of all of that person's branches. The line below says whom the cursor is on, how many branches they
  have (a click opens the list too), and what each seat is doing, its effort and its model. Arrows go to
  the nearest person that way; Tab and Shift+Tab go round that person's workers and the count, where the
  arrows then go to who is beside; Enter opens; Esc closes the list, then the screen. The pointer resting
  on somebody moves the cursor there. A chat from the sidebar, a worker or a row of the list, dragged onto
  anybody at a table, is filed there.
- **The tree** (`org/view/select.rs`, `tree.rs`): the select screen where the picture has no room (its
  part of the window is under 960x660 device pixels), or when the daemon has a person or a seat the
  picture has no place for. The top person above, the managers in a row, wires between them, all as large as the window allows;
  beside the top one, whom the cursor is on and who sits there (model, effort in five pips, what they
  are doing); below, that person's branches as small boxes, newest first, which scroll. Two seats share
  a box with a `vs`. Arrows move the `1P` cursor (Down goes into the branches), Enter or a click opens,
  the pointer resting on somebody moves the cursor there, Esc goes back to the chat. A chat dragged
  from the sidebar or from the branches onto a person is filed there.
- **The switch** (`org/view/switch.rs`): above the message box of a pair, Astra | Fight | Opus with the
  leads' heads. The lit part is who gets the next message; a hint under it says so. A click moves it
  (`POST /api/org/talk`), and so do mod+1 (left lead), mod+2 (both) and mod+3 (right lead) from
  anywhere in the window; what is typed and attached stays in the message box, which has the keyboard
  again after a click. `run with X` moves it too. On one lead, the header reads SOLO and the other
  lead steps back. The messages to one lead alone are drawn in `org/view/talk.rs`, in one window with
  its answers, a `its own chat` link, and `say it again` on a failed one. A limit's reset time is
  shown on this machine's clock, with the day when it is not today (`org/reset.rs`); the agent names
  it in the box's, which is UTC.
- **The versus screen** (`org/view/versus.rs`, `round.rs`): what opens for a person with two seats. The
  leads stand left and right with their score (lines kept), the idea is in the middle, and one composer
  below speaks to both (`say it to both`; pictures, files, dictation and the draft work as in a chat).
  Each message is a round. Until both have answered their cards lie face down, then both turn over at
  once; `peek` opens them early. An answer is `Counterpoint` (or `No counterpoint: this holds.`; when
  neither has one the middle says so once) and `Pitch`. A click on a line puts it in the plan in the
  middle and a second one takes it out, as does the `×` in the plan; the text can be selected, and the
  end of a drag is not a click. What both said without seeing each other is yellow on both sides.
  `fight` shows each the other's answer and brings one reply each (`After reading the other`), which may
  well be a point given away; `run with <name>` hands the plan to whoever has more lines in it, or asks
  which of the two at a tie. From then on the plan is settled, and what the winner and the checker
  report stands under the round. Older rounds are above. Esc goes back to the select screen.
- **The head in the corner** (`org/corner.rs`): over the top left of a transcript stands whose chat it
  is: large for a manager's own chat, small with `a branch` for one filed under them. In a window with
  no room beside the text (under about 1,330 px with the sidebar open) it stands in a strip of its own
  above the transcript, so it never covers a word. A click opens the select screen.
- **The move card** (`org/offer.rs`): when the daemon finds that a message belongs to somebody else, a
  card over the composer says `This is <name>'s. Move you there?` with the reason, during the turn too.
  `Go` takes the message along and slides the view over to them, from the side they stand on; `Stay`
  keeps it here. It goes by itself when the daemon takes the offer back.
- **The sidebar** (`sidebar/org.rs`): a header per person with their head, their own chats first, then
  the branches; what nobody owns follows in its folders as before. A click on the header goes to them,
  the chevron folds. A chat dropped on a header is filed there, dropped on a folder it is nobody's. While
  the versus screen is on, that person's header is the one marked; on the select screen nothing is.

## Modules and owners

| Agent | Branch | Owns (only these files) | Public API (stubs are in place, compile-clean) |
|---|---|---|---|
| shell | `ui/shell` | `desktop/src/app.rs`, `main.rs`, `lib.rs` (mod list), deletes `panels.rs` and `bench.rs`'s transcript parts | `FemmeApp` layout, keymap, mounts every module below, focus cycle, integration owner |
| menu | `ui/menu` | `desktop/src/menu.rs` | `FemmeMenu::new(net, cx)`, emits `MenuEvent::{Accounts, CheckUpdates, Reconnect, Quit, ToggleBlink, ToggleWarmth, ToggleDictation, ToggleLocalModels}`; renders the wordmark button + dropdown (with a `Dark mode` switch that calls `theme::set_dark` itself and emits nothing, and the two eye care switches, which show what `set_eyecare` last told them, and the dictation and local models switches, which show what `set_dictation` / `set_local_models` last told them); "check for updates" compares `env!("FEMME_COMMIT")` (add `desktop/build.rs` to stamp it) with `Req::ServerInfo.deployed` and says what the timer will do |
| accounts | `ui/accounts` | `desktop/src/accounts.rs` | `AccountsOverlay::new(net, cx)`, `open/close/is_open`; data from `Req::BoardApi{GET /api/accounts, GET /api/keys}`, `Req::Caps`; actions `POST /api/accounts/switch`, `POST/DELETE /api/keys…`, `Req::SetCap` |
| sidebar | `ui/sidebar` | `desktop/src/sidebar.rs` | `Sidebar::new(net, cx)`, `set_selected(sid, cx)`, emits `OpenSession(Sid)`; lists `Net.model.sessions` that are live, newest first, status dot, title as `net::title` |
| sessions | `ui/sessions` | `desktop/src/net.rs`, `desktop/src/session.rs` | `Net::current()/set_current()`, `session::open_at_start(net, cx)`; status/attention handling; `Model` fields other agents read stay (`sessions`, `panes`, `link`, `rtt_ms`, `current`) |
| transcript | `ui/transcript` | `desktop/src/transcript/*` (rewrites `live.rs`, deletes `model.rs`, `pacer.rs`, `view.rs`, `rng.rs`; `bench.rs` loses its transcript bench) | `Transcript::new(net, cx)`, `set_session(sid, cx)`; subscribes `Scope::Session(sid)`, renders `Item` rows + `Delta`, markdown via `pulldown-cmark` (`Inline::links` keeps each link's target; `md_view` makes a text with links an `InteractiveText` whose click is `cx.open_url`), folded tool calls, question rows answer with `Req::AnswerQuestion`, user rows show attachments through `viewer::FileView` (`Req::BlobGet`) |
| composer | `ui/composer` | `desktop/src/composer.rs` | `Composer::new(net, cx)`, `set_session(sid, cx)`, `Focusable`; a multi-line input (gpui-component `input`), Enter sends, Shift-Enter newline, a bare Esc with nothing to end (see **Esc in the message box**) = `Req::Interrupt`, or `Req::TakeBack` right after sending (`composer/takeback.rs`): while a Claude session works and its newest row is still the user's message (no assistant text, tool row or turn end yet; Claude Code's own rule), the placeholder reads `esc: take the message back to edit`, and Esc stops the turn, has Claude forget the prompt (`rewind_conversation`), takes the bubble and the turn's rows out of the transcript and puts the text back into the input with its chips, caret at the end, to edit, to send again, or to change the permission mode first (a mirrored herdr pane gets Escape and its TUI's restored input cleared; its bubble leaves when the message sent in its place lands); paste image / drop file → `Req::BlobPut` → thumbnail chip (hover: `viewer::FileView` popover; ×) → `Req::Prompt{attachments, how}`; `how` follows the terminal's keys (`composer/slash.rs` `how_for`): idle session = `Queue` on either key; working session: Enter and the `send` button = `Steer` (Claude takes the message when its current tool calls finish, inside the running turn; the outbox's faded bubble stays until the CLI's `isReplay` echo lands it between the tool rows), ctrl-Enter = `InterruptThenSend` (stop the turn, send now), a `/command` line = `Queue` (held until the turn ends, as the terminal holds commands); the text typed for a session is kept in `$XDG_STATE_HOME/femme/drafts/<sid>.txt` on every edit (`composer/disk.rs`) and is back in that chat on the next run, until it is sent; above `send`, the session's context XP bar (Claude, Codex, and the ACP engines that report one) (`composer/xp.rs`, 10 px like the permission square above `+`): `Session::context` as a notched bar that fills, pink then red past 90%, its tooltip the numbers (current / window, progress, room left, level = compactions + 1); when the session says where Claude compacts by itself (`Context::compact_at`: the CLI's `autoCompactThreshold`, its `autoCompactWindow` minus a buffer, asked with the `get_context_usage` control request since 2.1.321), the bar is full there and not at the window, red past 90% of it, and the tooltip adds `compacts at`; a compaction is a level up: a neon ring pulses once around the bar. A session mirrored from a herdr pane has it too, read from its transcript on disk: what each message read, its compactions, the window from the driver's table by model (the transcript never says it), and the compaction point from the settings Claude Code reads (`CLAUDE_CODE_AUTO_COMPACT_WINDOW`, `modelSettings.<model>.autoCompactWindow`, `autoCompactWindow`); Up on the input's first row recalls the session's earlier prompts (its `UserMessage` items plus sends not echoed yet, `composer/history.rs`), Down on the last row goes forward and back to the draft, Esc or a send ends it (the `/` menu keeps Up/Down while open) A draft survives a quit: its text is in `~/.local/state/femme/drafts/<sid>.txt` and its attachments beside it in `<sid>.files/` (`composer/disk.rs`), kept in step with the chips (added, removed, sent, taken back) and attached again, as a new upload, when the session is next shown. |
| terminal | `ui/terminal` | `desktop/src/terminal/panel.rs`, `terminal/panel/tabs.rs`, `terminal/pane.rs`, `terminal/bridge.rs`, `terminal/input.rs` | `TerminalPanel::new(net, cx)`, `set_session(sid, cx)`, `pane(id)`, `main_pane(sid)` (the session's first terminal: a shell's, or an agent's TUI; the centre draws it), `main_id(sid)`, `set_centre(pane, cx)`, `shown_pane(cx)`, `watch_window(window, cx)`, `Focusable` (focusing the panel hands the keyboard to the tab on show); the panel owns every attached `TerminalPane` (first 8 terminals at once, the rest when their session is current; headless agents' pane 1 is the transcript's, never attached) and draws the right panel's terminal tab: tab per pane except the one the centre draws (a pane is drawn in one place only: `set_centre` says which, the default is the first terminal of a shell or TUI session), `+` (`PaneOpen`, or `SessionCreate` shell when there is no session), `close` (`PaneClose`; `SessionClose` for a shell session's first pane; never an agent's own pane), ctrl-tab / ctrl-shift-tab Dragging with the left button selects text (`terminal/select.rs`): the selection is kept in absolute rows, tinted over the cells, and copied to the clipboard (and the primary selection on Linux) when the button comes up; `ctrl+shift+c` copies it again, a click lets it go. A row that wraps onto the next is copied as one line, so a long URL comes out whole. |
| files | `ui/files` | `desktop/src/files.rs` | `FilesPanel::new(net, cx)`, `set_session(sid, cwd, cx)`; tree from `Req::FsList{sid, path}` (lazy per directory), click → `Req::FsRead` → `viewer::FileView` in the panel, back button, size guard (ask before > 8 MiB); upload by drop / Ctrl-V → `Req::FsWrite` in pieces of `MAX_FS_WRITE` (read off the UI thread a piece at a time, the first answer's `path` names the line), progress rows in the tree (`files/transfer.rs` `Uploads`, `tree::Kind::Transfer`); `↓` / Ctrl-C → `Req::FsRead` (a folder: `Req::FsZip`) → the XDG download folder, Ctrl-C then the clipboard as `text/uri-list`; a text file's page has `edit` (`files/edit.rs` `Editing`: gpui-component's code editor, highlighting by extension), `save` / Ctrl-S → `Req::FsWrite` with `replace` and `was` = sha256 of the bytes read, a `Conflict` shows `changed on disk · reload / overwrite`, `done` / `discard` leave it, ‹ back refuses to drop unsaved edits; `FEMME_FILES_FIXTURE=<dir>` answers all five from a local folder |
| subs | (main) | `desktop/src/subs.rs`, `subs/model.rs` | `SubsPanel::new(net, cx)`, `shown(cx)` / `hidden()` (called by `app/right.rs` as the tab comes and goes: it polls only while shown), `Focusable`; data from `Req::BoardApi{GET /api/subscriptions, POST /api/subscriptions/refresh}`; parsing and every shown string are pure in `subs/model.rs` |
| viewer | `ui/viewer` | `desktop/src/viewer.rs`, `desktop/Cargo.toml` (deps it adds) | `FileView::new(name, data, cx)`: png/jpg/gif/webp/bmp via gpui `img`, SVG, PDF pages (pure-Rust renderer, no system libs), text/code with syntect, markdown; unknown → hex/size notice |
| eyecare | (main) | `desktop/src/eyecare.rs`, `eyecare/*`, `crates/femme-blink/**` | `EyeCare::new(menu, window, cx)` (eye care, the screen warmth and the heart's layer of one window, plus the subscriptions that tie them to the menu and the window's activation), `toggle_blink(cx)`, `toggle_warmth(cx)`, `set_waiting(bool, cx)` (the session on show is working: a good moment for a nudge), `indicator(cx)` (the top bar's camera eye, `None` while the camera is off); `femme_blink::Watch::start(Options, on_event)` gives `Event::{Watching, Face, Blink, Dry, Rest, Stopped}` and turns the camera off when dropped; `femme_blink::Breaks` decides when an hour at the screen is owed a rest |
| org | (main) | `desktop/src/org.rs`, `org/*`, `app/org.rs`, `sidebar/org.rs`, `composer/say.rs` | `Org::new(net, cx)` long-polls `GET /api/org` through `Req::BoardApi` (404: `data()` is `None`) and posts the actions (`post`, `keep`, `file`, `open`; `trouble()` is why the last one failed, in words); `OrgView::new(org, net, cx)`, `select(sid, cx)`, `go_to(person, cx)`, `move_to(from, person, cx)`, `close(cx)`, emits `OrgEvent::{Show(sid), Closed, Page, Shift(side)}`; `Composer::set_say(key, fn, cx)` hands a message to that function instead of a session. What is on show is `Centre::Org`. `org/model.rs` and `view/tree.rs` are pure and hold the rules |
| usage | (main) | `desktop/src/usage.rs` | `usage::install(net, cx)` once, then `usage::used("files panel", cx)` (or `usage::switched(on, "x: on", "x: off", cx)`) wherever the person does something only this app knows of: a line in the daemon's usage log (`docs/usage.md`), sent by `Net::used` and never waited for. A new feature that sends no request of its own gets one such line; one that does (a message, a model switch) is counted by the daemon already and must not be reported again |
| theme | `ui/theme` | `desktop/src/theme.rs`, `desktop/src/ui.rs`, `desktop/assets/*` | tokens and helpers; **add or change values, never rename or remove** existing items (every other agent compiles against them); paper work surface, pink desk margin, hover/active states for buttons. The one rename, made with dark mode: a colour token is a function (`ink()`, `paper()`, ...) reading the live palette, and the old `INK`/`PAPER`/... constants are gone |
| daemon | `ui/daemon` | `crates/femmed/**`, `crates/femme-proto/**` (only to extend), `server/fable-cap.sh`, `server/systemd/femme-cswap.service` | serves the new requests below |

Not touched by anyone: `desktop/src/connect.rs`, `display.rs`, `terminal/element.rs`, `terminal/runs.rs`, `terminal/synth.rs`, `crates/femme-client`, `crates/femme-term`.

## Daemon contract (femme-proto `Req`/`Resp`, already in the enum)

| Request | Answer | Semantics (daemon agent) |
|---|---|---|
| `BoardApi{method, path, body}` | `BoardApi{status, body}` | The daemon calls the web app on the box: `http://127.0.0.1:8787` + `path` when it runs beside the board (`FEMMED=1`), its own `http_bind` when it is the board (`FEMMED=2`), or the base URL in `FEMME_BOARD_API` when that is set; with the owner bearer (`<state>/worker.token`, read on every call; a missing one is `Internal`). Only GET, POST, DELETE and a `path` under `/api/accounts`, `/api/keys`, `/api/meta`, `/api/subscriptions` (no `..`, encoded dots or slashes, spaces), else `Bad`; 10 s timeout, no redirects; body ≤ 1 MiB each way. The board's status and body come back as they are (`BoardApi{status: 404, ..}` is an answer, not an error); a board that is down, slow, or answers over 1 MiB is `Internal`. A GET only runs; a POST or DELETE runs once per op id, so a retry gets the first answer (that is how a lost reply to `POST /api/keys`, which shows the new key once, is not a 409). |
| `Show{sid, name, blob, caption}` | `Ok` | `femmed show`: the blob is saved as `<state>/uploads/<sid>/<name>` like an attachment and an `AssistantMessage` item (`{"text": "<caption>\n\nAttached: <path>"}`) is appended to the session. `Bad` for an unknown session or a blob that is gone. |
| `BlobPut{name, data}` | `BlobHash(h)` | `data` ≤ `MAX_BLOB_PUT` (64 MiB; this request may weigh that much, every other one 1 MiB) into the `blobs` table (hash = sha256); `name` is not kept. A `Prompt` whose `attachments` name blobs: each is written to `<state>/uploads/<sid>/<name>` (last path component, control characters become `_`, leading dots dropped, `-2` before the extension for a taken name; at most 16; a blob that is gone is `Bad`) and the prompt text gets a blank line and one `Attached: <absolute path>` line per file. **`BlobGet` serves an upload only until retention sweeps it**: a blob no transcript item refers to goes at the next daemon start or daily sweep. So `BlobPut` and `Prompt` close together, and a transcript row that shows an attachment reads the file at its `Attached:` path with `FsRead`. |
| `Caps` / `SetCap{account, five_hour, weekly}` | `Caps(Vec<AccountCap>)` / `Ok` | Stored in `<state>/caps.json` (`{"<number>": {"five_hour": 80, "weekly": 90}}`), written atomically. `server/fable-cap.sh` reads it: an account past *its* cap (either window) is `cswap disable`d and, if active, the box `cswap switch --strategy best`; below it again → `cswap enable`. `femme-cswap.service` keeps the global `CAP` (`.env`), which also moves the box off the active account, so a per-account cap above it cannot keep an account in use: the box runs `CAP=99`, the highest a cap can be, and picks the next account by soonest 7-day reset (`--strategy consume-first`). A cap is 50 to 99 (else `Bad`) and `account` is cswap's number, from 1; both `None` clears. The scheduler's pause at `CAP` stays global (`/usage` carries no account). |
| `ServerInfo` | `ServerInfo{version, deployed}` | `env!("CARGO_PKG_VERSION")` and `<state>/deployed` trimmed. |
| `Background{sid, tool_use_id}` | `Ok` | Headless: the driver's `background_tasks` control request for the call (`None`: every foreground task); a TUI or herdr pane gets `Ctrl+B`. `Busy` when nothing runs in the foreground. |
| `TaskStop{sid, task_id}` / `TaskOutput{sid, task_id}` | `Ok` / `TaskOutput{output, truncated}` | A headless Claude session's background task (one of `Session::bg_tasks`): the driver's `stop_task` and `get_task_output` control requests. `TaskOutput` waits up to 5 s for Claude's answer (`Busy` after), is `NotFound` when Claude has no such shell or Monitor, and is not remembered per op id (it is polled). `Bad` for any other kind of session. |
| `McpStatus{sid}` / `McpReconnect{sid, server}` / `McpSignIn{sid, server}` / `McpRestart{sid}` | `Mcp{servers}` / `Mcp{servers}` / `McpSignIn{url, command}` / `Ok` | A headless Claude session's MCP servers. `McpStatus` is the driver's `mcp_status` control request (name, status and `wanted`: the chat tried to use it while it needed sign-in; a server's `config` never leaves the daemon). `McpReconnect` sends `mcp_reconnect` first and answers with the list after it; both wait up to 30 s (`Busy` after). `McpSignIn` runs `claude mcp login "<server>" --no-browser` (no shell, the chat's `PATH` and environment, killed after 30 s) and answers with the first `https://claude.ai/` link it prints; for a server that is not a `claude.ai ` connector it answers with the command to run. `McpRestart` closes an idle chat's stdin so it starts again on the same conversation (`Busy` while it works). None is remembered per op id. `Bad` for any other kind of session. |
| `FsList{sid, path}` / `FsRead{sid, path}` | `FsEntries` / `FsData` | Implement: `path` relative to the session's `cwd` (absolute allowed under `$HOME`), no `..` escapes, no symlink out of home, hidden files listed, directories sorted dirs-first. `FsRead` is capped just under a frame, 16 MiB − 4 KiB (else `Bad`): a reply has to fit one 16 MiB frame. The session's own `<state>/uploads/<sid>/` is readable too, wherever the state folder is. |
| `FsWrite{sid, path, offset, total, data, replace, was}` | `FsWritten{path, written, done}` | Saves a file in pieces of at most `MAX_FS_WRITE` (4 MiB; this request may weigh that much); `offset + data.len() ≤ total`, else `Bad`; an empty file is one empty piece with `total` 0. `path` follows `FsRead`'s rules, checked on the folder the file goes in, which must exist (nothing is made: `Bad`); a path ending in `/` or `.` is `Bad`. **Every piece sends the same `path`.** Without `replace` the file is the first of `name`, `name (2)`, `name (3)`, ... (before the last dot: `a (2).txt`, `a.tar (2).gz`) that is not there yet, and a file already there is never touched; the answer's `path` is the request's with that name, so the first answer tells the client the name it got. With `replace` it is `name` (a symlink to a file in scope is followed; a folder is `Bad`), and `was` (sha256 of the file as read) is checked on the first piece and again just before the last renames over it: a different or missing file is `Conflict` "changed on disk". Bytes go to `<file>.part` beside it: `offset` 0 starts it afresh; a later piece must find it exactly `offset` long, else `Conflict` "piece out of order" (pieces go one after another; a daemon restart mid-transfer means starting again). The piece that reaches `total` puts the file in place, `done: true`: over the old file with `replace` (its mode kept), else by a hard link that never overwrites (`Conflict` if the name was taken meanwhile). A new file is `0o600`, like uploads. Each piece runs once per op id. |
| `FsZip{sid, path}` | `FsData` | The folder `path` names (`FsRead`'s rules; `.` is the session's `cwd`) as a deflated zip, entries named relative to it, folders included. Plain files and folders only: symlinks (never followed), pipes, sockets and devices are left out, as are folders named `.git`, `target` or `node_modules` at any depth, names that are not UTF-8, and what cannot be read. Built in memory and stopped as soon as the archive passes `FsRead`'s cap: `Bad` "over 16 MiB zipped". Not a folder: `Bad`. |

Usage JSON: `GET /api/accounts` → `{"cswap": <cswap list --json>, "aws": {...}}`; each account has
`number`, `email`, `active`, `usage` (5 h / 7 d windows with `utilization` and `resets_at`, per-model
entries such as Fable), `usageFetchedAt`. See `crates/femmed/src/compat/accounts.rs` and the board's
renderer in `assets/index.html` (search `accts`). Keys: `GET /api/keys` → the list the board shows.

## Motion

One curve for everything that appears or goes: 180 ms ease-out (`cubic-bezier(.32,.72,0,1)`),
a fade with a short move, through `desktop/src/motion.rs` (`appear` for presence, `slide` for a
length) over gpui-base's `Presence`/`transition`. The rules, from the Apple HIG and T3 Code / Zed /
VS Code (`docs/smooth.md` has the sources):

- A panel slides in 16 px from its edge; a menu drops 4 px; a card rises 6 px with its scrim; the
  sidebar column slides over 160 ms. Each leaves the way it came, drawn until it is gone, and can be
  reversed mid-way. Nothing is longer than 200 ms and nothing bounces.
- The org's screens are the exception, because the movement is the news there: the two cards of a round
  turn over in 420 ms, the view slides to another person in 320 ms, `ROUND 2` and `FIGHT!` stand for
  1.1 s over the page (they take no input), and the heads change frame every 420 ms (every second beside
  a transcript, and only while somebody works or waits). The select screen's picture is still but for one
  person and one of the surroundings at a time (docs/org.md, "Scenes"). Low power and
  "reduce motion" stop all of it, and so does a picture opened over the window (the lightbox).
- Motion runs at the display's own rate: never cap a transition's frame rate, and let it dirty only
  what it moves (the panels are `.cached` leaves). A leaving element keeps no hover handler.
- Hover, selection, tab switches and typing are instant. Motion never blocks input.
- Streamed text appends; nothing is animated, re-laid out or scrolled by hand per token. The list
  follows the tail; any upward scroll by the user releases it; the "↓" pill shows 150 ms later and
  goes at once when they are back at the end. New rows of the current turn fade in once, whole.
- The working line is the 1 Hz star, nothing faster or brighter; it sits centred under the last row,
  not pinned to the bottom edge.
- Under the OS's "reduce motion", every one of these is an instant change (`Presence` sees
  `cx.reduce_motion()`).

## Working rules

- Your worktree is `~/Documents/Web_Apps/femme-ui-<agent>` on branch `ui/<agent>`, from the
  skeleton commit. Edit only your files (table above). Need something from another module? Code
  against its stub API; if the API must change, say so in your final report, do not edit it.
- Build with the shared target dir so nothing compiles twice:
  `cd <worktree>/desktop && CARGO_TARGET_DIR=$HOME/Documents/Web_Apps/femme/desktop/target nice -n 15 cargo check -j 1`
  (femmed/proto: `cd <worktree> && CARGO_TARGET_DIR=$HOME/Documents/Web_Apps/femme/target nice -n 10 cargo test -p femmed -j 2`).
  Cargo serialises builds across agents with a lock: "Blocking waiting for file lock" is normal, wait.
  `export PATH=$HOME/.cargo/bin:$PATH` in every background shell.
- Clippy `-D warnings` and `cargo fmt` clean before every commit. `#![warn(missing_docs)]` is on:
  document your pub items and drop the stub's `#![allow(missing_docs)]`.
- Commit each unit as it goes green (one module, one test file, one Cargo change), ≤ 1 000 lines
  per commit, message says what and why, trailer `Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`.
  Never push. Never `git add -A`.
- Headful checks on this VPS: Xvfb + lavapipe, your own display and ports (table below):
  `Xvfb :<D> -screen 0 1400x900x24 +extension GLX +render &` then
  `DISPLAY=:<D> VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json <target>/debug/femme-desktop --size 1400x900 …`.
  Screenshot: `xwd -root -display :<D> -silent | convert xwd:- png:shot.png`. Input: XTEST via
  `python3 <scratch>/wire/xt.py :<D> click X Y | type TEXT | key NAME` (the scratch path is in your brief).
- A scratch daemon for live data: build `femmed` + `femme-holder` once (`cargo build -p femmed -p femme-holder`
  in the root workspace), then
  `FEMME_STATE=<dir>/state XDG_RUNTIME_DIR=<dir>/run HTTP_BIND=127.0.0.1:<H> QUIC_PORT=<Q> FEMME_HOLDER_DIRECT=1 FEMME_HOLDER_BIN=<target>/debug/femme-holder HOME=$HOME femmed serve`,
  enrol a scratch identity (`femme-desktop --show-spki --identity <dir>/dev` → `FEMME_STATE=… femmed enroll --name x --spki …`)
  and run the desktop with `--daemon 127.0.0.1:<Q> --fingerprint … --identity <dir>/dev`.
  Agents in tests are **fakes only**: put a `claude` symlink to `crates/femme-agents/fixtures/claude/fake-claude.py`
  first on `PATH` for the scratch daemon. Never run the real `claude`, `codex` or `pi`.
- Displays and ports: shell :110 11787/11788 · menu :111 11887/11888 · accounts :112 11987/11988 ·
  sidebar :113 12087/12088 · sessions :114 12187/12188 · transcript :115 12287/12288 ·
  composer :116 12387/12388 · terminal :117 12487/12488 · files :118 12587/12588 ·
  viewer :119 12687/12688 · theme :120 12787/12788 · daemon 12887/12888.
- The live box (`femmed.service`, `~/femme`, ports 7788/8787/8788) is not a test bed: never touch it.
- Report at the end: what landed (commits), what you could not do, API changes you need from
  others, and the screenshot paths that prove it.

## Integration (orchestrator)

Branches merge into `main` in this order: daemon, theme, viewer, sessions, terminal, sidebar, menu,
accounts, files, composer, transcript, shell. Disjoint files, so conflicts are limited to `Cargo.toml`
/ `Cargo.lock` (viewer, transcript) and `lib.rs` (shell). Then one headful run against a scratch
daemon with the fake claude, then the box.
