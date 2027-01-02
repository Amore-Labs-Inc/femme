# FEMME mobile — design

A phone app for the FEMME you already run: the agents live on your box, the phone is the place
you glance, answer and nudge from. Not a terminal in a pocket. Not the desktop shrunk. One job:
**nothing an agent needs from you waits longer than the time it takes to pull your phone out.**

Companion file: [`PROTOCOL.md`](PROTOCOL.md) (what the app speaks to `femmed`, and the four
things `femmed` still lacked for it).

## Why a phone app at all

The web board already works on a phone, and ntfy already pushes. What they can't do:

| today | the gap |
|---|---|
| ntfy says "landing-copy is waiting" | you open the board, find the session, read the question, scroll to the composer. Four steps; the agent sat idle for all of them |
| the board shows a live xterm screen | a 80×24 screen on a 390 px wide phone is unreadable; the transcript is what you need, and only the desktop has one |
| the board's composer sends a message | it can't answer a Claude *question* (a tool call with options), approve a permission, or steer mid-turn |
| magic-link sign-in, 7-day cookie | you re-sign-in on the phone weekly; a native app pairs once |

So the app is built around **attention**, the one thing FEMME already models (`Session::attention`:
`None | Blocked | Done`): a session that is *blocked* on you is the top of every screen, and
answering it is one tap away from the notification.

## Principles

1. **Blocked first.** Anything waiting for you is pinned above everything else, everywhere.
   The badge on the app icon is the count of blocked sessions, nothing else.
2. **Answer, don't type.** Most phone interactions are a yes/no, an option, a short nudge, a photo.
   Questions render as tappable options; permissions as allow/deny; the composer is the last resort.
3. **The transcript, not the screen.** Same items the desktop shows (`UserMessage`, assistant
   markdown, folded tools, questions, peer cards, `Attached:` pictures), laid out for a thumb.
   A terminal exists, one tap away, read-mostly.
4. **Everything you send is saved first.** The outbox the desktop has (pending → read; "not received"
   with a resend) is the same on the phone, where links drop all the time.
5. **Same daemon, same protocol.** The app is one more `femme-client`. No new server, no new auth
   system: a paired device key, as the desktop has. `femmed` gains four small things (push
   registration, an attention digest, pairing, a WebSocket carrier) and nothing else.

## People and moments

- **The owner, 09:40, walking.** Phone buzzes: *landing-page-copy · needs you*. Lock-screen
  notification shows the question and its first two options. Long-press → taps "yes, fold it".
  Done, phone back in pocket. The app was never opened.
- **At lunch.** Opens the app: Home is empty, so nothing waits. Opens the menu: two chats have a
  dot (finished), one is working. Taps a finished one, skims the last assistant message, answers
  it; or holds it in the menu and taps OK.
- **In a meeting.** A session is blocked on a permission ("Bash: `git push`"). The app shows the
  command in a card with *allow once · allow always · deny*. Taps allow.
- **On the sofa.** Starts a new chat on a project folder: "page 2 hero section, same style as
  page 1", attaches a photo of a sketch. Watches the first tool calls fold by, puts the phone down.
- **Something broke.** The *Box* screen: disk 71%, femmed up 4 h, deployed `df40bc9`, Claude
  2.1.319; the account rotation (cswap) at 62% of the 5-hour window. Nothing to do; closes it.

## Information architecture

Four places in a quiet row of icons at the bottom (each with a spoken name; the chosen one on a
soft grey pill), and one menu that slides in from the left on Home.

```
┌──────────────────────────────────┐
│  Home     Chats      Box      Me │   ← bottom row, 4 icons
└──────────────────────────────────┘
```

| place | what | why it earns a place |
|---|---|---|
| **Home** | almost empty: one figure, one line, a message box for the manager he talks to; one card above the box only while something waits; a button for the menu (managers, `Notes`, then the newest chats) and one for a new chat | the whole reason the app exists; opens here every time |
| **Chats** | every live session (as the desktop's left sidebar), grouped by folder, then the archive, search; a session opens to its transcript | finding one when it isn't in the menu |
| **Box** | the machine: disk, memory, load, femmed/deploy state, Claude version, accounts & caps, PRs waiting (merge/fix with Claude), issues queue | the stuff `box-health` and the PRs page cover on the desktop; on the phone it's the "is everything fine" screen |
| **Me** | pairing (QR from the desktop's accounts page), notification rules (what pushes: blocked always; done optional; per-session mute), appearance, sign out | settings, once |

Deep: Chat screen (transcript + composer + chips) → Terminal (full-screen, landscape) → Files
(the session's folder, tap to view; share-sheet into the chat) → Session info (model, effort,
context bar, permission mode, cwd, agent sid, close/end).

## Screens

### 1. Home
The page is like an assistant app's start: white (dark when the phone is), one thing to do.
- **Top**: two round buttons, the menu at the left and a new chat at the right. Nothing else. The
  connection is named (one line under the figure) only while it is not fine.
- **Middle**: the small figure of the manager the box says first, and one line in the phone's own
  font. No list. Both keep 24 pt of air over and under them; where a high card or the keyboard
  leaves less, both go (the line that names a broken connection stays).
- **The box**: `Ask <manager>` with `+`. One tap gives the keyboard; with the focus the box grows
  and a chip says who gets the words (for two leads which one: `FEMME · Opus`) with model and
  effort (each whole, never cut with dots: where both do not fit the model alone, where that
  does not fit either only the name; an effort that is already the end of the model's name,
  `gemini-4-neon-xhigh`, is said once, `gemini-4-neon · xhigh`); a tap on the chip picks another manager, in a small menu that keeps to its room. Sending
  goes to that manager's chat as an ordinary message (the box is asked to open the chat first
  when there is none) and opens it. On a pair set to both, the first lead alone gets it and no
  round is started. Only the words that were sent leave the box. While the box has not said who
  the managers are, nothing is sent; a box that has none starts a new chat. `+` is Camera, Photos,
  Files, Paste, as a small floating menu; a picked file shows over the words at once.
- **What waits**: only while something waits, ONE card above the box: `Desk asks`, the question
  whole (only where the card offers no answer, a command too long or a plan, is it cut to three
  lines), its answers as round buttons, `n more` for the rest. Answers that come with
  what they mean (`Label — description`) are rows as wide as the card instead: the label, and
  under it the description, small, grey and never cut; one that only repeats its label is left
  out. The card takes half the page at most and scrolls in itself past that; its lower edge then
  fades into the page while there is more below; each request starts at its own top, never
  where the one before was scrolled to. It is the request that
  has waited longest, and it keeps its place until it is gone, whatever arrives meanwhile; its
  answers take no tap for the first 700 ms. One tap answers at once, with no hold and no undo;
  the card then says `sending…`, `sent`, or `not sent` with `Try again`, and with no connection
  nothing is kept for later. An answer that left the phone and got no reply says
  `no reply yet, it may have arrived` instead, since a box that was only slow reads it when
  it wakes. When the link went with it there is no `Try again` until the link is back and the
  chat's rows were read on it (or nothing came for 5 s: then nothing had changed); with the
  question still there the card then says `it did not arrive` and offers the try. So nobody
  picks another answer on top of one that went through. Only the answers the agent sends are offered; those not drawn are
  behind `Something else…`. A permission is answered on the card only for a command the card shows
  whole: the call's input is read from the call (not from its one-line preview) and may hold the
  command, the words the agent says it is for and a time limit, nothing else, in at most three
  lines. Those words are a quiet line over the command, whole; when the box's question already
  holds them (`Allow <description>?`) and fits the top line's two lines, they are said there
  only. No input, an empty one, any other key, or a longer command: the
  card offers `Open request` and no answer. A plan, and any question with an answer that begins
  with `Approve`, is only opened; so is leave asked in a shape the card has no rule for: a
  question that is not Claude's own permission and that begins with `Allow ` or has an answer
  that begins with `Allow` or `Accept` (Codex's `Accept`, another agent's `Allow <title>?`
  with `Yes` and `No`): nothing of what it would allow
  is on the card. An `Always allow` that says what it covers says it on the card, as a row.
  A question with several answers to
  tick keeps its ticks to itself.
- **The menu** (slides in from the left; a swipe to the left closes it), from the top: search;
  `Managers`, in the order the box has them, each with its figure and a word for its state (a dot
  when finished and not looked at; where the name and a quiet word such as `working` do not both
  fit, as with large text, the word stands under the name, which keeps the line); `Chats`, every other live chat (a manager's own chat is its
  line above), the one that changed last first, with the same word or dot. What is typed in the
  search narrows both by name. A long press on a chat gives its actions, `OK` first when it finished; holding a manager
  whose chat finished offers `OK` too. It looks again at the moment of the press (still
  finished, not asking) and says `ok` once, also when the connection is away.
- **The archive.** Chats the owner has not written in for a while, and in which nothing waits or
  runs, are not among the others: the box names them (`archive` in `/api/org/small`; the phone works
  out nothing, and a box too old to name them has none; only a chat whose own row already says it works or asks,
  or that has a message on its way, does not wait for the box to take it out). They are one quiet row, `Archive` and how
  many, the very last of the menu and of the Chats page. Shut until it is opened; in it each manager
  who has chats there is a fold of their own, in the managers' order, then `Other`; what was open
  is remembered on the phone, for both places. Nothing archived: no row. A search finds archived
  chats too, and shows them under the same words without opening anything for good. They open,
  answer and close as any chat; one that is written to comes back by itself. The share sheet leaves
  them out of its list and finds them by its search.
- **Watches.** What a chat keeps an eye on shows over its message box: the word "watching" once,
  then a small chip each, "Astra · working". One row that scrolls sideways, nothing and no room
  taken when there is none (or the box is too old to say). The state is a word (working, idle, asks,
  stopped, out of tokens). The last three are trouble, and bold. The order is the
  box's, the same as on the desktop: trouble first, in each half as they were set, so no chip moves
  when its chat only starts or ends a turn. A name
  is cut at 24 letters. The pill is 32 pt high, what can be tapped 44. A tap opens the watched
  chat (or says that it runs on the laptop, when the phone does not have it), holding says why it is watched, the x ends it. A `femmed wait` that runs has no x: it ends
  by itself. The row gives way to the list of commands.
- **What the user did not write.** A message FEMME wrote itself (it begins "(FEMME:": a watch, a
  timer) is no bubble but one quiet row, like "conversation compacted · summary": the box's short
  words and when it happened ("Print shop ended its turn, 1:08 PM"), from an older box "FEMME · " and
  the first words. A tap shows all of it. FEMME's note under a message is the same row, and the
  message above it stays as it is. None of it is offered among the user's earlier prompts. Holding
  a row copies the whole text; one the agent did not get keeps "didn't get this · resend". A text the
  user pasted that only begins so stays their bubble (the box marks it "pasted"). A message
  from another chat is the same row with the sender's name in front, bold and in the colour of other
  text ("Print shop: 400 posters on thick paper cost 180…"); opened, it says who and when, and shows
  all of it with its files.
- **Links to files.** A link to a file on the box (`file://`, `/…`, `~/…`, or relative to the chat's
  folder; in a document, to the document's) opens in the app, over the chat and closed as a picture is:
  by the x, or pulled down at its start. Markdown stands rendered, a picture or a film in the
  lightbox, everything else in the viewer of its kind. `#heading` and `:12` lead to the place. A
  document's links open on top of it with a way back, its pictures are drawn in the text and enlarge
  on a tap, web links go to the browser. A relative link in a chat that leads nowhere is looked for
  from the top of the chat's repositories. What cannot be shown says why in one sentence. It is read
  anew each time it is opened. The desktop reads links by the same rules (`lib/state/file_link.dart`).
- **Pictures on the web are never fetched by the app.** A text an agent only read can make it write
  one with something private in the address, and drawing it would send that away. Wherever Markdown
  is drawn such a picture is a link, its words and the host it lies on ("chart · example.org"); a
  tap opens the browser, holding it shows the whole address. A picture inside a link shows the
  link's host, where a tap goes. Pictures on the box and ones written into the text are drawn. The
  line to the box follows no redirect either. A film or a sound reaches the player only when it
  begins like one (`lib/ui/media/player.dart`): a playlist named .mp4 would send it to the web, and
  the chat opens a film by itself for its first picture. `test/no_foreign_hosts_test.dart` fails as soon as
  anything drawn asks a host (`lib/ui/chat/web_picture.dart`, `lib/net/dialer.dart`).
- A tap on the empty part, or a drag, puts the keyboard away. Pull to refresh.

### 2. Chat (a session)
- Header: back, the name (a tap on it = session info), `…`. State, model and effort head the `…`
  menu, and `Permissions: <mode>` there moves to the next mode; a line under the header shows
  only while the chat loads or the connection is down. The context bar (the desktop's XP bar)
  sits over the message box; red past 90 %; a compaction pulses it once. Full is where Claude compacts by
  itself (`Context.compact_at`, its `autoCompactWindow` minus a buffer) when the session says it,
  else the window; the tap note and session info add `compacts at`.
- Transcript: the desktop's `Item` rows re-laid for 360 px:
  - user messages right-aligned in a soft pink bubble, attachments as 96 px thumbnails (tap = viewer);
  - assistant markdown full-width, code blocks horizontally scrollable with a copy button, never
    wider than the screen;
  - tool calls folded to one line (`▸ Bash · cargo test · 2.1 s`), tap to expand, long output capped
    at 40 rows with "open in terminal";
  - questions as option buttons inline (answered ones show the pick, greyed); the first answer
    is painted as the one to take, except where an answer begins with `Approve` (a plan): there
    all look alike, since the first one also switches every later permission question off;
    the question's sheet goes only when the box says the question is over (answered, withdrawn),
    not while the chat is being read again after a break in the link; an answer is sent now or
    not at all, and one that did not get through says `not sent` and can be tapped again;
    one that left the phone and got no reply says `no reply yet, it may have arrived`, and
    when the link went with it the answers stay off until the chat was read anew, as on the
    home card; the button beside them answers too and says what it does (`Decline` for a
    plan or an approval, `Dismiss (deny)` for a permission, `Skip question` otherwise), while
    a tap beside the sheet or a pull down on its handle only closes it, with no answer;
    what is ticked and typed for an answer is kept by request, not by the row that draws it, so
    it is there again when the question is back after a break, and the row in the chat and the
    sheet show the same; it goes when the question is over;
  - peer messages as the `✉ from @name` card;
  - a table's columns are as wide as their words need, no word is broken in the middle (a long
    address or a piece of code may be), and the words stand at the top of their cells. One that is
    wider than the phone scrolls sideways by itself: its edge fades, cuts into the next column, and
    a line under it says how many columns there are. Of a long one the chat shows 30 rows and says
    how many there are. While it is being written it only grows, a whole row at a time;
  - a tap on a table opens it full screen, upright or sideways: the first row stays at the top, the
    first column at the left where it is narrow enough, one finger moves it, two make it larger or
    smaller, holding a word selects, "Copy" takes the whole table. X or a pull down closes it;
  - `Attached:` pictures 100 % wide, tap = lightbox; videos with ▶;
  - compaction fold row.
- **When an answer was finished** stands once under its end, small and grey on the answer's side: the time
  alone today, then `yesterday 18:53`, `29 Dec 18:53`, with the year when it is another one; 12 or 24
  hours as the phone is set (so also `read 18:53`). Nothing while it is written; then it takes the
  working line's place. Stopped and failed turns have it too. It is the box's stamp of the turn's
  end; a turn the box read from the agent's own file later has none, its stamps being the
  reading's (`endedThen` in `ui/chat/turns.dart`). No part of the message: a copy has the words alone.
- A `↓ new` pill when new items land while scrolled up. Never auto-scrolls while your finger is on it.
- **What is being read stays where it is.** Scrolled up (more than 40 pt from the foot), an answer
  that grows or a message that comes in below moves nothing in view; at the foot the newest words
  stay in view. A message of one's own brings the end back into view, as on the desktop
  (`ui/chat/hold.dart`).
- The `…` menu's `Fork` makes a copy of the chat on its own engine, in its folder, and opens it at
  once (the original untouched; the copy keeps its model). It is listed for any headless chat that
  has its conversation (Claude, Codex, pi, Antigravity, opencode), and absent on a shell or a
  terminal chat, as on the desktop's row menu.
- Composer: the same round box as on Home, saying `Ask <manager>` (`Message` in a chat that is
  nobody's); with the focus it grows and a chip names model and effort (a tap opens the model
  picker and leaves a draft as it is); `+` is a small floating menu (Camera, Photos, Files, Paste,
  and Earlier prompts when the chat has some); `/` opens the command sheet (`/model`, `/effort`, `/goal`, `/compact`, `/clear`, …
  from `AgentEvent::Commands`); send. While the agent works, send = **steer** (as the desktop's
  Enter); a red Stop button beside send = Esc/interrupt (or take the prompt back while nothing of
  the reply has shown); long-press send = *interrupt and send*. Both ask first, with a Cupertino
  action sheet "Stop this turn?" (Stop / Cancel; a tap outside is Cancel) whose message counts
  what stops with it from the session's `bg_tasks` ("2 background agents stop too.", `shells` when
  all are shells, `tasks` when mixed; "Background agents stop too." when there are none), because Claude Code stops the session's background agents with the turn and a second
  tap meant for send must not land on Stop. Plain send and steer never ask. (No swipe gesture
  interrupts.) With no connection Stop asks nothing and says `not stopped: not connected` at
  once: a Stop, a take-back, a resend or `⇣ background` is sent now or not at all, never kept
  for when the link is back (it would hit whatever runs by then). The outbox state shows under your bubble: `queued · read · not received ↻`.
- When the chat's manager says a message belongs to another manager, a card over the box asks
  `This is <manager>'s. Move you there?` with `Stay` and `Go` (the words can be typed too): Go
  moves the message and opens that manager's chat, Stay has this chat answer it. On a box too old
  to say so there is no card.
- Chips above the composer when relevant: subagents (`‹ main` + one chip each), the background
  tasks, the permission mode (tap cycles).
- Swipe from the right edge: Files. Swipe from the left edge: back to the list. Rotate: Terminal.

An answer shows as it is written. What came while the phone was away is not sent again: the text goes
on after a `…` in its place, and the finished answer then stands there whole.

**Photos** (`+`, here and on the home): the newest photos and videos come up from below in the place
of the keyboard, three across, with the chat and the message box still in view over them. A tap puts
one into the message and numbers it, a second tap takes it out. It goes up about a second after the
tap, like any other file; one that is not picked never leaves the phone. Taken out later than that,
it may be on the box already, in no message, until the box clears what nothing uses. Send waits for a
photo that still comes from iCloud: it turns, a second tap takes the message back, and it goes into
its own chat also when he has left that meanwhile. When it cannot go (a file failed, the chat was
closed) a dialog says so: the message stands in its chat's box, or its words can be copied. A drag up makes the tray taller (Done brings the message back), a drag
down, the X, the keyboard or Send put it away. The keyboard stays up under the `+` menu, so the
message box does not move while the tray takes its place. The camera is at its left, the system's own picker,
which can search, at its right. iOS asks once, at the first tap on Photos; where the answer is "some"
the tray shows those and offers more, where it is "no" the system's picker opens instead, which
needs no leave. An edited photo goes as it was edited.

### 2b. Notes
The user's own notes (`docs/notes.md`), the same as on the desktop. No agent sees them.
- **The way in** is one small icon in a chat's header, left of the `…`. It is there only on a box that
  knows notes; an older one shows nothing and no error.
  `Notes` in Home's menu opens all of them, of every chat: when the app starts without a connection it lists
  no chat, and that is the way to read them.
- **The page** has a switch, `This chat` and `All notes`. A chat's own notes come first and, under a
  head of their own (`Manager notes · <name>`, with its own `+`), its manager's. All notes has the search
  (in any case, with or without Turkish dots) and at its foot `Recently deleted`, those of the last 30
  days. A row says the title, when it changed (or `not sent yet`), whose it is in All notes, the next
  line, and `2/4` for its ticks.
- **A note** is one text field that holds the note's Markdown. The marks of a list, a heading and the
  title are never shown; those around bold, italic, code and links only while the cursor is among them.
  Ticks, dots and numbers stand in a column left of the words, no wider than a tick needs; it is there
  without a list too, so that nothing jumps with the first tick. A new note says in the bar which chat it
  is of, until there is a word in it. A tick takes a tap with the keyboard up or
  not; a link opens while the note is only read. Over the keyboard: checklist, bullets, heading, bold,
  undo, keyboard away. Enter goes on with a list and ends it on an empty line; Backspace at the start of
  a line takes its mark, or one step in, away.
- **No word goes without a word.** Each letter is in a file on the phone (one per note, app support
  folder) before anything else happens with it. It is sent 0.4 s after the last one, when the app leaves
  the screen, and when the link is back; a failed send is tried again after 4 s, then ever later up to a
  minute. After an answer that was lost the phone looks at what the box has first. What is not at the
  box says so in the note and in the list, and so does a phone that has no room.
- **Two devices**: the box merges, and the result comes into the open note with the cursor among the same
  words. While he types, and for a second after, and while the keyboard is composing a word, nothing is
  changed under it. A letter the keyboard sent before it heard of the change is put into the new text,
  however late it comes. A dialog of iOS (a shake asks whether to undo) takes the keyboard from the note: it
  gets it back when the keyboard comes up again (`KeepsKeyboard`). Undo does not go back over other words;
  the phone's own undo (a shake, three fingers) is the same one, and there is no redo. Dashes and quotes
  stay as they are typed.
- **Deleting** asks nothing and offers `Bring back`. A note with words the box does not have yet goes once
  it has them; one that says something new from another device stays, and the phone says so. An emptied
  note is not saved over its words: once it is left it goes with the longest it said since the last save,
  or with what the box has if that is more. A new one that never had more than
  two letters, and that the box never had, goes without a trace.
- **Typed over whole** (all of it selected and a letter or a paste put in its place, or emptied and written
  anew): the old text is not lost. When the note is left, or the app ends, and no more than half of its
  lines stand there again, it becomes a note of its own that is deleted already: under `Recently deleted`
  and in no other list. The foot says so, with `Bring back`. Once for each time a note is open; not for two
  letters, nor for one line of at most 40 letters tried in a new note and erased. An older server makes a
  usual note of it: the phone shows it in no list and deletes it, until it is deleted.
- **Offline**: the phone keeps a copy of all notes (`changes?since=`), so they open and are searched
  without a connection. It lies in the app's caches: in no backup, and iOS may clear it, for the box has it
  all. `Forget this box` and a pairing with another box take it away; what was never sent stays, for its
  own box only, and says so.

### 3. Terminal
- Full-screen, landscape by default, the holder's screen (`Open{Mode::Pty}` rows), 16 px mono,
  pinch to zoom. A key bar: `Esc Tab ↑ ↓ ← → ^C ⏎`, and a text field that sends on return. Read-mostly:
  it is for *looking* at Claude's own dialogs (a plan, a `/login`, an install prompt) and the rare
  key. The chat is the normal way.

### 4. Box
- Health tiles: disk (used/total, the box-health warning when it has one), memory + swap, load,
  uptime. Deploy: `deployed df40bc9 · 11 min ago`, or `deploying…`/failed with the log tail.
  Claude: version, the nightly upgrade's last result, panes on an older binary (the nightly
  restart's report).
- Accounts: the active Claude account, its 5-hour and weekly bars, the cap; *switch* goes through
  the same `POST /api/accounts/switch` the desktop uses.
- Apps (`docs/apps.md`; all of it over `Req::BoardApi`, paths under `/api/apps`): one row,
  `Apps  31 · 1▲`: the apps in use and how many of them are down, failing or out of reach.
  - The list: inset sections by organisation, then by where the rest runs (`host · Dokploy`,
    `host · services`, `AWS machines`); each row an 8 pt dot (a ring when stopped or unknown) and
    the status in words; an *In use / All* switch (`?all=1`); pull down to make the box look again
    now (`?fresh=1`); what could not be reached as red lines under the list.
  - One app: status and host, `deployed 1 d ago`, a button per action the box names for it
    (Deploy, Redeploy and Stop ask first, with a haptic; Restart and Start run at once), the admin
    command or `No admin CLI`, then rows: Environment (Dokploy apps only), Domains, Notes (Edit
    opens a sheet with Cancel and Done, saved with `PATCH`), Events (the last 30), Logs (the last
    200 lines, selectable monospaced text). At the bottom, when the box says the app can be
    deleted, *Delete…*: a sheet that lists what goes, a switch *Also delete its data* when it has
    any, and a field where the box's sentence has to be typed. Nothing is filled in, the field
    offers no paste, the sentence cannot be selected, and Delete stays off until it matches.
  - Environment: every name, plain values in full, secrets as `•••••••• · secret, 96 chars`, a
    word next to a variable that is not in step (`to push`, `conflict`). The eye on a secret asks
    the phone to check it is you (Face ID, Touch ID, fingerprint or the passcode; `local_auth`),
    then the box for the value (`POST …/reveal`), which shows for 30 seconds with Copy and Hide.
    It is kept in memory only, and dropped at 30 seconds, when the page closes and when the app
    leaves the foreground. A phone with no passcode shows nothing. `+` and a row's `…` open the
    sheet for a new value (a secret's old value is never filled in; *Apply now* off writes it and
    leaves the app running); Remove asks first; a conflict is settled by taking Dokploy's values
    or writing the vault's.
- Subscriptions (one row, `Subscriptions ›`, which reads nothing until opened; the page reads
  `GET /api/subscriptions` over `Req::BoardApi`, again each minute while shown, and pull down
  sends `POST /api/subscriptions/refresh`, which reads every source now):
  - At the top, the monthly total per currency (`40 USD · 18.85 EUR`, a yearly one counted as a
    twelfth) and `a month · updated 5 min ago`.
  - One row per subscription in the box's order (next renewal first): the name, `20 USD / month ·
    renews Dec 9` (`ends Dec 19` in amber when it is being cancelled), the card descriptor or
    account email in grey, and who pays as a small grey tag (`Mercury`, `<name>'s card`). A
    renewal today or in the next 3 days tints the row pink and sets its date in bold pink. A row
    with a page to manage it has a chevron and opens that page in the browser.
  - Under them, an AWS section when the box could read it: `AWS this month: $6,473 (forecast
    $8,491) · paid $0, credits $6,473`, this month's top services with their amounts, then a bar
    per past month (gross spend, scaled to the biggest month) with `$4,934 · paid $34`.
  - At the bottom, the sources that failed as one grey line (`Couldn't read mercury: HTTP 401`);
    an empty list says `No current subscriptions found.`; a box without the route (404) shows the
    quiet grey line `Update FEMME on the box to see subscriptions.` and no pull to refresh.
- Throughput (one row, `Throughput ›`; the page reads `GET /api/throughput/<days>` over
  `Req::BoardApi`): every model ranked by median output tok/s, a period switch, a tap opens a row's
  time and tokens, Exposure Inference's own servers below; counted as in `docs/router.md`.
- Key vault (`docs/keys.md`): the keys of `femmed keys` by name with what each is for, and the
  same eye, check and 30 seconds for a value (`POST /api/apps/vault/<NAME>/reveal`). The list is
  `Req::Keys`, sent only after the box answered an apps route (a box that old would drop the
  connection on it); on such a box the section is hidden. Adding and removing stay on the desktop
  and in `femmed keys`.
- Codex accounts (own card under the Claude one, same look; hidden when the box has no `codex`
  key): numbered rows with the email, `in use` / `disabled` / `limited` chips, the 5 h and 7 d bars
  from the `usage.windows`, a red line for `signed_in: false` (its problem text, `sign in again`),
  per-account caps (50–99 %, empty = default, `rotate at 5h % 7d %`), *Switch*, *Disable/Enable*,
  *Remove* (asks first; not for the active one), a rotation switch, and `+ Add Codex account`: the
  device sign-in shows the link (open, copy), the one-time code (copy) and a cancel, and the card
  reads `GET /api/accounts` every 2 s while the sign-in waits (10 s otherwise). Every action answers
  with the accounts body, which replaces the card. The code and tokens are never logged or toasted.
- PRs: the open ones (`Req::Prs`): title, branch, checks; `merge & deploy`, `fix with Claude`;
  the demo video plays in the lightbox.
- Issues: the queue; `+` adds one (repo chip, title line, details, photos) — the board's flow.

### 5. Me
- Pairing: scan the QR the desktop's accounts page shows (a one-time code carrying the host, the
  cert fingerprint and a pairing token); the app generates its device key and registers it. Multiple
  boxes allowed; a switcher at the top of Now when there is more than one.
- Notifications: *needs you* (always on), *done* (on/off), *working > 30 min with no output*
  (on/off), per-session mute (also from the chat header), quiet hours.
- Appearance: system / light / dark; text size follows the OS.
- Diagnostics: link, round-trip, last error, "send logs".
- **Shared to FEMME**, only while there is something: what was sent from another app's share menu
  and how it is doing (`sending 40 %`, `sent`, `not sent: ` and why). One that failed can be tried
  again, a sent one opens its chat, the x takes one off the list (one that did not arrive asks
  first). Sent ones go after 7 days. The sheet itself offers the managers, then the 12 chats worked
  on last; it and the sending are native and work with FEMME closed
  (`app/ios/ShareExtension/FORMATS.md`). While one did not arrive the home says so in one quiet
  line (`1 shared item was not sent`); a tap opens the list.

## What the neighbours do (and what FEMME takes from them)

Looked at on 2026-11-10: the herdr app (herdr.dev/app, plus the third-party herdrup / Herdr
Mobile / Sherpr / Heeler clients), T3 Code's phone client, and the Claude app's Code tab
(Remote Control) with the companions around it (Happy Coder, Omnara, VibeTunnel).

| | herdr app | T3 Code | Claude Code (Code tab) | Happy Coder |
|---|---|---|---|---|
| home | inbox: needs you → done → working → idle | unified inbox across environments | sessions list | sessions list |
| pairing | SSH / Tailscale profiles, no account | `npx t3 pair` → one-time token + QR; or a managed relay | `claude remote-control` prints a QR | QR → shared secret, E2E relay |
| answering | in the real terminal (type, paste a screenshot, speak) | chat + diff review (Approve / Request changes) | permission prompt in the chat; Bypass never offered | Allow / Deny with details, "remember for this session" |
| push | needs input, stopped, finished | lock-screen summary of what needs attention | done or needs a decision; two toggles | status, done, permission, question; deep links |
| terminal | the agent's own, with a keys row | Esc + Ctrl keys | — | — |
| complaints | — | — | prompts not rendering on iOS, no pushes, no Approve/Deny on the push itself | — |

Taken into FEMME mobile:

- **Home shows what waits, one at a time**, the oldest first (the menu does not sort by state: managers
  in the box's order, then the other chats, newest first). A question's options sit on the card; one
  tap answers (nobody else does this on the home screen).
- **Push only for what changes what you do next** (needs input, stopped, finished), Time Sensitive,
  deep-linked, with **Allow / Deny as notification actions**, the thing Claude users ask for and
  nobody ships (M2, `PushRegister` in PROTOCOL.md).
- **Permission prompt as a sheet**: the command in monospace, the cwd, the agent's real options.
- **One-time QR pairing from a CLI command** (`femmed pair`), an environment screen with the box's
  state, a revoke on the box (T3, Claude, Happy).
- **Permission mode in the chat header**, switchable per chat; `bypassPermissions` is shown but
  never *offered* from the phone (Claude).
- **Terminal with a keys row** (Esc, Tab, Ctrl, arrows) above the keyboard (herdr, T3).
- **New chat = three fields** first (folder, agent, task), the rest folded (herdrup).
- **Diff review** stays out of v1: FEMME's unit of review is the PR card with Merge & deploy,
  not per-file approval (T3's model is for a different workflow).

## Visual language

Apple's structure and components, FEMME's colours and type on top (an independent HIG review on
2026-11-11 found the first draft, which copied the desktop's hard style into the chat, "reads as
two different apps"; the desktop's 0-radius, hard-shadow rule is the desktop's, not the phone's):

- **The Pink Panther palette** (the owner's pick, 2026-12-28: "full pink panther looks fun"; the
  colours of the desktop's `theme.rs`, all in `ui/theme.dart`). The **desk** is pink (`#F386A1`;
  a clear plum `#3B1A34` when the phone is dark; the Appearance setting stays) and is every
  page's ground, its header and the row of places at the foot, so no place looks like another
  app. What is read lies on **paper** on it (`#FEFEFE`; plum `#4A2640` in dark, one step lighter
  than the desk): on Home the card and the message box; in a chat one round sheet that holds the
  talk and the lines that belong to it (state, goal, context bar); in Chats, Box and Me one
  round sheet that scrolls with the page under the large title; on a pushed page and in a sheet
  the whole body (`ui/desk.dart`: `PaperPanel`, `DeskBody`, `SliverPaper`). The rows of a list
  section, code and cards in the talk are blocks of a **wash** set into the paper (`#FAEEF4`;
  the desk's plum in dark); footers are footnote (13 pt, quiet). Only what fills the screen by
  nature keeps a ground of its own: a picture, a film, the camera, the terminal. Sheets are real
  sheets (`showCupertinoSheet`: grabber, swipe-down, card stack) with Cancel / Done.
- **No stock greys**: the system's rows, menus from the foot, dialogs and long-press menus carry
  fixed greys that no theme reaches, near black on a dark phone. `ui/desk.dart` has the same
  parts on paper (`ListRow`, `MenuSheet`, `AskDialog`, `HoldAction`); switches, segments, the
  hint in a field, marked text and the cursor take the palette. `test/theme_test.dart` fails
  when a screen takes a stock one. The small bar over marked text (Copy, Paste) and the
  spinners stay the system's.
- **Words and what they stand on**: ink `#1E1E1E` / `#ECECEC`; quiet words `#625A60` /
  `#CDBDC8`; quiet words and marks on the desk itself `#4A0E33` / `#D8C3D0` (the ordinary quiet
  colour is too faint on pink); links, the cursor and what runs `#B53094` / `#FF8FCF`; what
  failed `#B81D2C` / `#FF9A9D`, a red of its own and no pink; what is fine `#0A7D45` /
  `#5FDCA0`. The theme lists each of these with every ground it may be drawn on
  (`FemmeColors.words`); each pair has 4.5 to 1 or more in both modes. `test/theme_test.dart`
  reads that list and measures it, fails when a colour of the theme is in no pair, and fails
  when a screen writes a colour of its own or takes one of the system's opaque greys. `accent` `#D45BB6`, `neon` `#FF4FB4`
  and the mark red `#E5484D` are for marks (a dot, a bar, a border), never for words. The blue
  is gone.
- **Soft round shapes**: the message box, the card and the round buttons are paper with one hair
  line and hardly a shadow (`ui/home/shapes.dart`). The one thing to do is the deep pink: the
  send button, the first answer of a question and the count on Home are `#B53094` with white
  (white on the lighter pinks cannot be read), and on a dark phone the neon `#FF4FB4` with
  near black. The place one is at is a lit shape in the row at the foot. Your own messages sit
  in a soft pink bubble (`#F6CDE6`; `#5C3351` in dark); assistant text sits unbubbled on the
  paper. A table has thin lines between rows only.
- **Figures**: each manager's lead has a small pixel head (`assets/figures`, drawn on whole device
  pixels); an unknown one gets a plain head in the seat's colour.
- **Status is a dot and a word**: a filled 8 pt circle in the lane colour, working `#03AA5C`,
  blocked `#F2B33D`, idle `#DEDEDE`, failed `#E5484D`, closed `#858585`, PR teal `#09AEA1`,
  with a VoiceOver label and the status word in the row's subtitle, so colour is never the only
  signal. The transcript's working line spins `· ✢ ✳ ✶ ✻ ✽`.
- **Chips and fields**: soft pink capsule chips (who gets the words, model and effort); code
  blocks and cards in the talk are rounded on the wash; a field that stands by itself is paper
  with a hair line, and has the ground of a block while it is off; a filled button that is off is
  the chip's pink with quiet words, so it can still be read; no 1.2 px ink borders, no offset
  shadows.
- **Type**: the system font at the HIG scale (large title, headline, body 17, footnote 13,
  caption 12), following the OS text size; JetBrains Mono 13 for code and tool lines only (words
  about a message, `read 09:13`, are the small system type).
- **Motion**: one curve (quick at the start, a long ease out), nothing bounces. Most things take
  180 ms: the box growing, a new row fading in, a picture opening, a list going back to its top.
  The small floating menus fade in in 140 ms. The menu slides in in 220 ms and out in 180 ms. In
  a chat the jump to the newest message takes 200 ms and the jump to a message that was looked
  for 300 ms. The context bar's ring on a compaction plays once, 700 ms. With Reduce Motion on,
  the box, the floating menus, the menu and new rows do not move at all.
- **Touch**: 44 pt targets everywhere (a compact glyph may sit in a larger hit area); haptics on
  send, answer, interrupt and destructive confirms; every icon-only button has a VoiceOver
  label; re-tapping the active tab pops to its root, then scrolls to the top.
- Red only for *not received*, what failed, past-90 % context, and destructive actions.

## Architecture

```
phone app ──QUIC (same femme-proto as the desktop)──► femmed on the box
   │                                                      │
   └──APNs / FCM (via ntfy for the self-hosted path)◄─────┘  push: blocked / done
```

- **Stack: Flutter** (one codebase, iOS + Android, Rust FFI for the protocol). `femme-client`
  (Rust) compiles to a static lib with `flutter_rust_bridge`; the Dart side holds the UI only. The
  Rust core is the *same crate the desktop uses* (framing, reconnection, outbox, the item fold), so
  a protocol change lands in one place. Rejected: React Native (JS bridge for a binary QUIC stream
  is pain), native ×2 (two UIs to keep in step with a moving protocol), a PWA (no push on iOS
  worth the name, no QUIC, no background).
- **Transport**: `femme-client` over QUIC (quinn, ALPN `femme/1`, UDP 7788), mutual TLS: the
  phone's own cert is enrolled on the box, the box's fingerprint pinned on the phone, exactly as a
  desktop device. The desktop's second path, an SSH mux, has no place on a phone; when QUIC is
  blocked (hotel wifi) the app needs a WebSocket carrier of the same frames behind Caddy's HTTPS,
  which `femmed` does not have yet (it is the 4th addition below, and the plan already names it).
- **State**: the app holds the session list and one open session's items in memory, persisted to
  SQLite so it opens instantly and offline shows the last state. Items come as `Scope::Session`
  deltas from the daemon's rev; reconnection resends from the last rev (the protocol already does
  this for the desktop).
- **Outbox**: `Req::Prompt` saved locally *and* in the daemon's `Pending` row before delivery (the
  save-first path `femmed` got in Nov 2026); the bubble shows the daemon's status, and the app
  retries on reconnect until the daemon acknowledges the row.
- **Push**: `femmed` gains `Req::PushRegister{token, platform}` and sends, through ntfy (self-hosted
  path, works today) or a tiny relay for APNs/FCM, one notification per attention change to
  `Blocked`/`Done`, carrying the session id and the question + up to 3 options as notification
  actions. Tapping an action sends `Req::AnswerQuestion` from the notification extension without
  opening the app.
- **Uploads**: files up to 64 MiB go as one `BlobPut`; `femmed` gains a chunked variant for videos.
- **Security**: a device cert per phone, enrolled through the pairing QR (today enrolment is
  `femmed enroll --name <dev> --spki <sha256>` over SSH, which a phone can't do), listed and
  revocable with `femmed devices` and on the desktop's accounts page; biometric lock optional
  (Me); nothing cached in plaintext beyond the SQLite file in the app sandbox.

## What `femmed` needs (all small; see PROTOCOL.md)

1. `Req::PushRegister` / `PushUnregister` and a notifier backend that posts to the registered
   tokens (ntfy topic per device for the self-hosted path).
2. A `Scope::Attention` subscription: only the sessions whose attention changed, with the pending
   question (`Item::Question`) inlined, so Now needs one stream and no per-session subscriptions.
3. ~~A pairing QR via `PairStart/PairFinish`~~ **Shipped simpler** (PR #50): `femmed pair --name phone`
   on the box prints a `femme://pair?host=…&tls=1&name=…&token=…` QR; the token's SHA-256 is the
   device row's key, so `femmed devices` lists and revokes the phone like any device.
4. ~~A WebSocket carrier~~ **Shipped** (PRs #50, #51): `wss://<box>/femme/ws`, JSON frames
   multiplexing the same Ctrl / Events / Term streams (`PROTOCOL.md` §Carrier).

## Out of scope (v1)

- Editing files, a code viewer with syntax highlighting (the viewer shows text; no editing).
- Forking local agents to the box (there is no local agent on a phone).
- The full terminal as a working surface (it is read-mostly).
- Multi-user: one owner, many devices.

## Milestones

| | ships | proof |
|---|---|---|
| M0 | this design + a tap-through prototype (since retired); the four `femmed` additions as PRs | tap-through on a phone; `PairStart/Finish` round trip; a push lands on a test device |
| M1 | Now + Chat (read + send + answer questions), pairing, push | answer a real question from the lock screen in < 5 s |
| M2 | Files, Terminal, Box, Me | PR merge from the phone; a photo of a sketch becomes a prompt |
| M3 | offline-first polish, voice notes, quiet hours, multi-box | 24 h on a phone with flaky signal: no lost message |

### Status (2026-11-10)

M1 and M2 are built in `mobile/app` (Flutter, pure Cupertino; `PARITY.md` is the checklist):
Now (needs-you cards with single and multi-select answers), Chats, Chat (markdown, tools,
questions, permission prompts, attachments with video posters, slash commands, history), Terminal
(read, keys, mouse reporting), Files (folder pages with iOS swipe-back, viewer, hex, media), Box
(link round-trip, PRs with merge and auto-fix, accounts with add-account and the scheduler line,
API keys with the GitHub device flow, model providers (sign-ins and keys; Codex's plan and its 5 h / 7 d windows drawn with the same
usage bars as a Claude account, nothing when signed out or unread), issues, a red dot on the tab when a sign-in ends soon), Me
(pairing, appearance). The outbox survives app restarts.

Verified natively: the Linux desktop build against the live box; CI installs the release APK on
an Android emulator and a simulator build on an iPhone, launches both unpaired and screenshots
the start screen (`.github/workflows/mobile.yml`, artifacts `femme-android-screens`,
`femme-ios-screens`); the repo is public, so CI never pairs with a real box and holds no token;
the device ipa is built unsigned on the same macOS runner (Xcode 26).

Physical device (2026-11-11): the release APK ran on a Google Pixel 8 (Android 14) in AWS
Device Farm, paired itself with the live box through its `femme://pair` link, walked the tabs
and opened a chat with no crash in logcat; the box's device list shows the Pixel. A later run
opened `femme://session/<sid>` (the click link a "needs you" push carries) three ways on the
same Pixel: app in the foreground, from the background, and from a cold start after a kill; all
three landed in that chat.

**Icon and launch screen** (PR #69): the app shipped Flutter's default "F" icon and a blank white
launch window until now. The icon is FEMME's mark (`assets/logo.svg`: ink tile, sunset disc, four
slats) rendered by `mobile/ci/brand.py` into `mobile/app/assets/brand`: iOS light plus the iOS 18
dark and tinted variants, an Android adaptive icon (ink background, inset foreground, monochrome
layer for themed icons) and legacy mipmaps. The launch screen shows the mark on the desk's pink
(light) or plum (dark) on iOS, Android and the Android 12 splash API, so the app opens without a
flash of white before the pink. Both are generated from `pubspec.yaml`
by `flutter_launcher_icons` and `flutter_native_splash`. The recipe is
`mobile/ci/devicefarm.sh <apk> '<pair link>'`. The unsigned ipa ran the same day on a physical
Apple iPhone 16 (iOS 18) there too: Device Farm re-signs it with its own profile, the Appium test
typed the host and token into the pairing screen, tapped Connect, and walked the tabs paired
with the live box (`mobile/ci/devicefarm-ios.sh <ipa> '<pair link>'`). A signed build for your
own iPhone, and push straight into the app, still need the Apple developer account.

Push: the box posts to a per-phone ntfy topic (`Req::PushRegister{platform: Ntfy}`, Me tab),
and the ntfy app shows it on the lock screen; push straight into this app (APNs/FCM) needs an
Apple developer account and a Firebase project, so it waits for the owner's say-so.

Parity round 3 (2026-11-11, PR #59) closed the audit's 40 partial and missing rows: the
re-audit of `PARITY.md` stands at 126 done, 1 partial (a closed chat does not move on to the
newest live session by itself; optional on a phone), 0 missing, 14 n/a. Among them: code blocks
with language labels (syntax colours in the Files viewer), the context bar with its five notches and the level-up ring, new transcript
rows fading in, thumbnail long-press menu (Open, Share, Save to Photos, Copy image), clipboard
paste into a chat, the token in the secure store, the commit sha in About, and the camera, photo
library and microphone usage strings iOS needs before it lets the app ask.

Polish round (2026-11-11, after an independent HIG review that found the chat's desktop-style
hard look, a background seam, missing VoiceOver labels and sub-44 pt targets): system grouped
backgrounds on every tab, round status dots with a spoken status and the status word in Chats
rows, footnote footers, a full-width appearance picker, iOS bubbles and capsule chips in the
chat, a rounded composer, rounded code blocks, the session sheet as a real sheet, labels on every
icon-only button, 44 pt targets with hold-to-repeat cap steppers, pressed Now rows, cards that
fade and sections that slide on a move, re-tap of the active tab to pop and scroll, and the
closed-session follow-on. A second pass on the reviewer's re-check: terminal overlays, keys and
buttons, the file viewer, Files separators and refresh, Box status chips and footers, the spoken
status from the real status word, and the session sheet's grabber (Flutter 3.47's
`showCupertinoSheet` drops `showDragHandle`; the route is pushed by hand). Light and dark smoke
runs of the Linux build: zero exceptions.

`Scope::Attention` is not built on purpose: Now subscribes only to the blocked sessions (a
handful at a time), which is one small stream per open question; a merged scope would save
nothing a phone can feel. Build it when a box has hundreds of blocked sessions at once.
**Chats, new chat and /model** (2026-12-17, as on the desktop): the Chats tab lists working chats
first, then the latest worked on (the session row's `rev`, one counter over the box), then the
newest. The `+` asks `New chat` (a Claude chat at once, in the box's home or the folder's), `New
chat in a folder…` (the folder sheet) or `Previous chat…` (the box's Claude Code conversations and
pi sessions no chat holds, newest first, searchable; a tap goes on with it in its folder, a copy
while a terminal has it open). `/model` (sent alone, or picked from the `/` list) opens an action
sheet grouped by engine, the chat's own model ticked: Claude (opus, sonnet, haiku, fable), Codex
(codex, gpt astra, terra, sol, luna), Gemini (gemini neon, carbon, hydrogen, orchestrator (neon),
orchestrator (carbon): Antigravity's, as `agy models` lists them), others (deepseek, subq savant,
inkling, qwen4 35b (exposure): Qwen Code on Exposure Inference); Claude's and Codex's models and Gemini's tiers then ask their effort in a second sheet.
Claude's and Codex's levels carry their maker's own description (Claude Code's `/effort` wording,
`codex debug models`); Gemini's are names only (agy describes none): low to xhigh on neon and
hydrogen, low to high on carbon, none on the orchestrators, the chat's own level (from agy's model
id, `gemini-4-neon-high`) ticked. Codex's levels are per model:
`ultra` (above `max`, runs subagents on its own) on astra, terra, sol and codex, not luna, and
`persistent` (keeps working until the task is done, up to 24 h) on astra. A Codex model in a
Codex chat switches in place with one prompt, `/model astra high` (the daemon picks the newest
version Codex lists), and a new Codex chat that replaces one that never ran is sent it first. A
Gemini model in an Antigravity chat switches in place the same way (`/model neon high`); a new
Antigravity chat starts on the Gemini model picked.
Another engine, a Codex model outside a Codex chat, a Gemini model outside an Antigravity chat, or
any model in another non-Claude chat, swaps a chat
that has not run a turn for a new one on it in the same folder, and moves one that has: the app
sends the prompt `/model codex` (`/model opus high`) and the daemon carries the chat over with its
history, as the same chat, under a line `Moved to codex` (`docs/desktop-ui.md`, "Moving a chat to
another engine"). While a turn runs the daemon refuses and the toast says to wait or interrupt;
a chat shown as a terminal and a shell are refused too, with the daemon's reason in the toast.
Antigravity and opencode chats are known to the app (they read as shells before).
