# Usage: which features get used

The daemon writes down each use of a feature, so you can see what you really use and from where.

On the server:

```
femmed usage            # the last 30 days
femmed usage --days 7
```

```
uses in the last 30 days (recording for 12 days)
feature          7 d     30 d  last        by
message          212      380  today       laptop 301, phone 60, box 19
/model             9       14  today       laptop 14
terminal           3        6  2 d ago     laptop 6
pr: merge          1        4  5 d ago     phone 3, laptop 1
```

- **A use** is something somebody did on purpose: a message sent, a `/` command (counted under
  its word), a model switched, a terminal opened, a pull request merged, an issue made, a chat
  started, stopped, renamed or taken over, and so on. The list is `features` in
  `crates/femmed/src/usage.rs`; a new request has to be added there before the daemon compiles.
- **Not a use**: what an app asks by itself (the transcript, thumbnails, lists it reads again
  while a panel is open). A table full of polling would say nothing about you.
- **By** is the device as `femmed devices` names it. `box` is a call made on the server itself:
  an agent's `femmed show` or `femmed spawn`, so your own uses and the agents' are told apart.
- **What only an app knows** (a switch in its menu, a panel opened) the app reports itself, one
  line of code where the person does it (`desktop/src/usage.rs`, `used("files panel", cx)`; on
  the phone `markUsed(context, 'files screen')`). The desktop reports: the menu's switches with the state they
  were put in (`eye care: on`, `screen warmth: off`, `dictation: on`, `local models: on`, `dark mode: on`), the pull
  requests and accounts cards, `reconnect`, `check for updates`, the terminal, files and
  subscriptions panels,
  the drawing board, the split view, the project picker, folding the sidebar, the lightbox
  (`lightbox: picture`, `video`, `document`, `file`), each `dictation` spoken, and what becomes
  of eye care's two cards (`eye care: rest offered`, `rest, ok`, `rest, not now`, `exercise
  offered`, `exercise, start`, `exercise, not now or stop`, `exercise done`), so offers and
  answers can be compared. The blink heart is not written: it can come several times a minute.
  The org chart writes `org: say`, `fight`, `run`, `offer` (Go or Stay), `file` and `switch` (`org: switch`, the talk to one co-lead), and `branch list` (a person's list opened over the picture), from the
  daemon's side; a line kept in a plan is not written, it is part of a round.
  The phone reports (`mobile/app/lib/state/usage.dart`): the tab switched to (`tab: chats`), the
  appearance chosen, the notification switches and quiet hours, a chat muted, pairing again or
  forgetting the box, the files screen and what is done there (`files: view file`, `share`,
  `copy path`), the terminal screen with its extra keys and copy, the media viewer with share,
  save and copy, where an attachment came from (`attach from: camera`), a message or code block
  copied, the subagent view, earlier prompts, the chats search, session info and the link status.
- **How an app reports**: `Req::BoardApi`, POST `/api/usage`, the feature's name as the body (a
  few plain words, 60 characters at most). The daemon answers it itself and the board never
  hears of it. It is a request every daemon already knows, so an app newer than its daemon is
  refused the path and nothing more; the app does not wait for the answer.

The log is `usage.tsv` in the state folder (`~/.local/state/femme`), one line a use:
`<unix seconds> <tab> <device> <tab> <feature>`. No part of a message is written but the word of
a `/` command. It stays on the server and is never trimmed (about 40 bytes a use).
