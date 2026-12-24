# Devlog

What changed in FEMME, version by version, newest first. It is put together from the commit
history (1,300 commits from 19 October to 17 December 2026), bundled by what was being built
rather than by day.

The box serves this file as a page at `/devlog`, with no sign-in.

**How versions are numbered.** FEMME is `0.x`: it ships from `main` many times a day and the
wire between the apps and the daemon still grows, so nothing here promises a stable interface
(that would be `1.0`). The middle number goes up when a bundle of work like the ones below is
done. The apps and the daemon show it (`femmed -V`, the desktop's menu, the phone's Me tab)
next to the commit they were built from, and the commit is still what tells two builds apart.
Whether two builds can talk is decided by the protocol version, not by this number.

Under each version, **Major** is what changed how FEMME is used, and **Minor** is the rest:
smaller features, polish and fixes worth knowing about.

---

## Next · The org chart

**Major**

- **A few managers instead of forty chats.** Each manager owns an area, keeps a notebook of what
  you want there, and hands the work to other chats, which are filed under it. Nothing is merged
  or closed by this. A select screen shows everyone as a pixel head; the head of the one you talk
  with sits in the top left corner (`docs/org.md`).
- **Co-leads answer blind.** An area can have two leads on different models. Both get your message,
  neither sees the other's answer, and the two show at the same moment. You click the lines you
  like into one plan; what both said without seeing each other lights up. They can have one round
  at each other's answers, and the lead you kept more from runs it while the other checks the
  result. Nobody has to disagree: with no real counterpoint the answer is that the idea holds.
- **It offers to move you.** When a message belongs to another manager, a card asks. Go takes the
  message along and stops the manager you left; Stay is remembered.

**Minor**

- New chats are filed under a manager by a small model, once each.
- `femmed org` shows the chart to any agent; `femmed org say` talks to a manager.
- `femmed show` and the other commands that ask which chat they run in find the open chat, not a
  closed one that shares its conversation.

## 0.7 · Keys, mail, and moving a chat between engines

16–17 December 2026

**Major**

- **A chat moves to another engine with its history.** `/model codex` (or `antigravity`,
  `subq`, `pi`, `inkling`, `opus high`, ...) in a chat that has run turns moves that same chat
  to the other engine: one row, one transcript, a `Moved to codex` line. Claude Code, pi and
  Codex get the history as a conversation file in their own format; Antigravity and opencode
  get it in front of the next message. A long history comes along as a summary of its older
  part. Moving back goes on with the engine's own conversation. Works on the desktop and the
  phone, and on chats made before the feature. All 20 engine pairs were run.
- **Key vault.** API keys live in the daemon, and agents use one by name with `femmed keys run
  NAME -- <command>` without ever seeing its value. A wizard on the laptop finds keys in
  `.env` files and shell profiles and moves the approved ones in.
- **Mail and calendar.** Gmail and Google Calendar panels on the desktop's right rail, for
  several Google accounts, with the Google app set up from the panel itself.
- **Guests.** A teammate gets their own chats on the box through `femmed mcp --guest`, plus a
  gateway chat that `femmed ask` can question from the box's shell.
- **Any model from `/model` and the + menu.** The + menu is now "new chat" and "previous
  chat"; `/model` lists every engine, and Codex chats can be started from the desktop.
- **Local models.** A switch loads Inkling 2 Mini on the laptop (Strata's install, or
  llama.cpp), and `/model inkling` opens its chat there.
- **The phone catches up.** Antigravity and opencode chats, previous conversations, the new +
  menu, `/model` for every engine, and the model providers' sign-ins on the Box tab.

**Minor**

- The accounts card has a model providers section with sign-ins and keys.
- The femme MCP server installs in Claude Code and the Claude desktop app with one line.
- A typed `/compact` in a pi chat is pi's own compact command.
- Chats on the phone are ordered working first, then by the latest worked on.
- A chat is idle again after a typed `/compact` (it showed "working" for good).
- A terminal chat or a shell says why `/model` cannot move it, instead of typing the command
  into the terminal.

## 0.6 · Many models, the router, eye care

11–14 December 2026

**Major**

- **opencode and SubQ.** A sixth engine, on a driver shared with Antigravity. The + menu
  lists every model OpenGateway serves, and each sidebar row shows its model as a tile in its
  maker's colours.
- **Chats start and talk to other chats.** `femmed spawn` starts a chat per named model on one
  task and `femmed wait` collects the answers; `femmed chats`, `read`, `send`, `stop` and
  `close` let any chat reach any other. A spawned chat is listed under the chat that started
  it.
- **The router.** A Claude chat's subagents get their model and effort picked from what their
  brief asks for. Your own drafts get a suggestion line (Tab takes it, or let it apply by
  itself), finished turns can be rated good, fine or bad, and `femmed learn` moves a kind of
  task's effort when enough ratings say so. `femmed speed` reports what it did.
- **Eye care.** A small eye network (trained for this) watches the webcam for blinks: a heart
  appears at every dry moment, with an hourly rest and a blinking exercise. Screen warmth
  follows a schedule. The camera lets go when nobody is in view.
- **Dictation.** A local speech model behind a switch: hold Ctrl+Alt in the message box and
  speak.
- **Compaction on Haiku.** A Claude chat's compaction, automatic or typed, runs on Haiku at
  xhigh and then returns to the chat's own model; a strip shows it filling.
- **Usage log.** `femmed usage` shows which features get used and from which device.
- **Team board.** The Exposure team's tasks as a panel on the right rail and as `femmed team`.

**Minor**

- Drag a chat onto the centre to open it beside the one shown.
- A diffs button lists the session's last file changes.
- Drag to select text in the terminal; release copies it.
- A draft keeps its attachments across a quit, like its text.
- A PDF or other file shown in the transcript opens on a click.
- A turn that ends by asking you is pushed as "asks you", not "finished".
- Chats resumed under another Claude account keep going.
- A switch to skip Fable-spent accounts while a Fable chat runs.
- Fork asks where the copy goes: the box or this laptop.
- The app quits cleanly on SIGTERM, Ctrl-C and SIGHUP.

## 0.5 · The laptop as a second box, and no more herdr

13 November – 10 December 2026

**Major**

- **Local sessions.** `femmed local` runs a daemon on the laptop for its own chats; the
  desktop starts it and shows both machines in one list.
- **herdr is gone from the picture.** The mirror of herdr panes was removed: every agent now
  runs under the daemon, and `FEMMED=2` retires the old board and its worker.
- **Previous chats.** A conversation started outside FEMME, or a closed chat, can be opened
  again: Claude Code conversations first, then pi sessions, grouped by project and filtered
  by typing. Also `femmed open --resume`.
- **Fork a chat.** From the row menu, `/fork`, or `femmed open --fork`.
- **Antigravity.** A fifth engine, over `agy acp`.
- **pi chats.** DeepSeek through OpenGateway and Inkling run as headless pi chats.
- **FEMME for other Claudes.** `femmed mcp` serves the daemon's chats as an MCP server, and
  FEMME ships as a Claude Code plugin with its own marketplace.
- **`/model` switches at once** on a running chat, with the exact model id, and says no with
  the reason.
- **MCP connectors.** Sign in to a connector from a chat, and a `/mcp` panel.

**Minor**

- Chats are titled after their first turn; a resumed one keeps Claude Code's title, model and
  effort.
- Desktop notifications when a chat finishes or needs you.
- Low power mode: fewer and cheaper frames on a weak GPU.
- `/clear` empties the chat and the context bar.
- Background shells and Monitors show as chips; turns Claude starts itself get a working
  line and a row.
- Idle chats restart on a newly installed Claude Code.
- `/btw` questions live on their own thread, with a card on the right strip.
- Attachments up to 64 MiB (was 8).
- QUIC key exchange and Caddy's TLS are hybrid post-quantum.
- A markdown file opens as a rendered document.
- Compaction is visible while it runs; the goal strip opens a scrolling card.
- Mute the phone's pushes for one chat; a switch for Claude's own notifications.
- The lightbox saves a picture or video to Downloads.
- The box moves to the Claude account whose week resets soonest.
- Tried and removed: an "open in terminal / back to chat" button.

## 0.4 · The phone app

10–12 November 2026

**Major**

- **A phone app, from the ground up** (Flutter, iOS and Android). Pair by scanning a QR code
  from `femmed pair`. Tabs for Now, Chats, Box and Me; a chat screen with the transcript,
  composer, slash commands, attachments, questions and permission prompts; a terminal with a
  keys row and scrollback; a files browser with a viewer per kind.
- **A WebSocket carrier** for phones beside QUIC and SSH, with the protocol as JSON.
- **Push.** Notifications through ntfy, registered with the box; tapping one opens the chat.
  Claude's own PushNotification reaches the phone too.
- **Files panel does real work.** Upload by drop or paste, download, zip a folder, and edit a
  text file in place.
- **Claude's `/goal`** as a strip above the composer, with verdict rows.

**Minor**

- The phone follows Apple's layout rules with FEMME's colours: sheets, capsule chips, 44 pt
  targets, VoiceOver labels.
- `femme://` links open a chat or pair a box.
- The phone app runs in CI on an Android emulator, an iPhone simulator and real devices in
  AWS Device Farm.
- Permission prompts and MCP questions of every shape are asked in the chat.
- Accounts show when each claude.ai sign-in ends and let you sign in again.
- Model fallbacks show as a warning row.
- Esc right after sending takes the prompt back.
- The context bar fills to where Claude compacts.

## 0.3 · Chats grow up

6–9 November 2026

**Major**

- **A `/` menu** in the composer from the agent's own commands, and `/btw` answered from a
  fork of the chat.
- **Subagents.** Their items nest under the call that started them: a strip lists the turn's
  subagents, and each opens as its own thread. Running tasks can be moved to the background.
- **`/model`** moves a chat between Claude's models and DeepSeek, with a model list and an
  effort step; a permission mode switch in the composer.
- **Dark mode**, selectable text with copy, and links that open.
- **`femmed show`.** An agent puts a picture or a video in the transcript; a lightbox and a
  video player show them.
- **Context bar.** How full the chat's context is, levelling up on compaction.
- **Pull requests card.** List, merge and deploy, "Fix with Claude" for one that conflicts,
  and an auto-fix setting.
- **Nightly Claude Code updates.** Each night the box upgrades Claude Code, a scout reads what
  is new, and one pull request per feature arrives with a recorded demo.
- **Messages are saved first.** A sent prompt is stored before it is delivered, shows whether
  the agent read it, and can be sent again if it was missed.

**Minor**

- Enter steers a working Claude mid-turn; Up and Down recall earlier prompts.
- A chat's unsent text is kept between runs.
- Rename and close from a row's right-click menu; copy and open on pictures.
- A message from another chat is drawn as a card from that chat.
- The Artifact tool works in FEMME chats.
- Nightly disk snapshots of the box, and an hourly health sweep.
- Chats in herdr panes showed up as sessions, synced both ways (removed again in 0.5).

## 0.2 · The daemon and the desktop app

2–5 November 2026

**Major**

- **`femmed`, an all-Rust daemon,** replaces the scripts around herdr: a protocol crate, QUIC
  and SSH transports with pinned identities, a holder process per session that survives
  daemon restarts, a SQLite store with rev-based sync, and drivers for Claude Code, Codex and
  pi built from recorded sessions.
- **A desktop app** (gpui): a sidebar of sessions grouped by project, a transcript with
  markdown, a composer with attachments, a terminal panel, a files panel with a viewer for
  pictures, PDFs and code, and an accounts card.
- **A drawing board** in the app: shapes, text, undo, and the picture goes to the composer or
  the clipboard.
- **The old board's API keeps working** through a compatibility layer, so `FEMMED=1` runs the
  daemon beside the board and `FEMMED=2` replaces it.
- **The app updates itself** to the commit the box deployed.

**Minor**

- `+ claude`, `+ shell` and `+ deepseek` (Claude Code on DeepSeek through OpenGateway).
- An add-project palette, and a typed `claude` in a FEMME shell becomes a session.
- Motion throughout (panels slide, rows fade in), measured at 165 Hz on the laptop.
- A style sheet of every token and control in every state.

## 0.1 · FEMME on herdr

19–30 October 2026

**Major**

- **Always-on agents on your own server.** herdr on AWS with provisioning, systemd units, and
  a fork-to-VPS plugin; folders sync two-way with the laptop.
- **The board.** A web page with an issues list whose worker runs each issue as an agent
  within a usage budget, a Terminals tab to open and chat with any terminal on the box, and a
  phone-first page.
- **Auto-deploy.** `main` deploys itself to the box, and the board shows the result.
- **Accounts.** Usage per Claude account, add and switch, and automatic rotation at a cap.
- **An API for other agents.** Keys made on the board, one standing Claude per key, a report
  of each task, and changes that wait for the owner's yes before they are pushed. Instinct on
  WhatsApp is the worked example.
- **The laptop link.** The laptop's terminals on the board, `pc <command>` to build on the
  laptop from the box, and a drop box for dragging files to an agent.
- **Open source.** One-command install, checks and uninstall, guides under `docs/`, arm64
  servers.

**Minor**

- Player bug-report intake on the board.
- The box's AWS access through an instance role, and a script to move it to another region.
- Phone notifications through ntfy; mosh as an option.
- Subagents on the box run on Opus or Sonnet.
- The FEMME logo and the board's look.
