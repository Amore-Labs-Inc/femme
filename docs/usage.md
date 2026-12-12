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
- **Not recorded yet**: what only an app knows and never tells the daemon, such as a switch in
  the desktop's menu (dark mode, eye care, screen warmth, dictation) or a panel you opened.

The log is `usage.tsv` in the state folder (`~/.local/state/femme`), one line a use:
`<unix seconds> <tab> <device> <tab> <feature>`. No part of a message is written but the word of
a `/` command. It stays on the server and is never trimmed (about 40 bytes a use).
