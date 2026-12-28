# Notes

The user's own notes, kept per chat and the same on the desktop and the phone. They are plain
Markdown, stored by the daemon in `femme.db`.

## Whose note is it

A note belongs to one scope.

| scope | whose | which chats show it |
|---|---|---|
| `org:<person>` | a manager, as a whole | every seat of that manager: both co-leads of a pair, and whatever model or chat sits there later |
| `chat:<sid>` | every other chat | that chat, and a chat that resumed its conversation |

A chat that is filed under a manager (`person_of` in `crates/femmed/src/org/`: its own filing, else its
parent's) shows its own notes and, apart from them, its manager's. It is never the other way round:
a manager's chat does not list its workers' notes. All Notes lists everything.

Closing or deleting a chat leaves its notes where they are: All Notes still finds them.

## What an agent sees

Nothing, unless the user speaks of their notes.

- FEMME never puts a note, a title or the fact that there is one into a prompt, a system prompt, a
  notebook or a message.
- `femmed notes` reads and never writes. It answers inside a FEMME chat only, with that chat's notes
  and its manager's. It takes no other chat's id. Which chat it runs in it asks the process it was started
  by; where that cannot be told (a chat that is not Claude's) it goes by `FEMME_SID`, so an agent that sets
  that to another chat's id gets that chat's notes. One that files its chat under another manager gets
  that manager's.
- No instructions an agent gets speak of notes. An agent that is asked about them finds the command in
  `femmed --help`, which says to run it only when the user refers to their notes.
- A note's text is in no log, no push notification and not in the `ops` table.

```
femmed notes                    this chat's notes, and its manager's
femmed notes read <id>          one note (the start of its id, or its title)
femmed notes search <words>     those with all the words
```

`femmed org call` takes the org's paths only, so it is no way around this.

**This is not a lock.** Agents run under the user's own Linux account, with a shell. One that set out to could
read `femme.db`, or ask the daemon as an app does; nothing in the operating system stops it. What FEMME
does is never show a note to an agent by itself. Do not keep a password in a note: `femmed keys` is
for those.

## The text

`body` is Markdown and the whole note. The first line with something in it is the title: the apps draw it
bold, and it carries no `#`.

| in the text | drawn as |
|---|---|
| `# `, `## `, `### ` | headings |
| `- [ ] milk`, `- [x] milk` | a round tick, open or done; a tap changes the one character |
| `- ` or `* ` | a bullet |
| `1. ` | a number |
| two spaces before any list line | one step in |
| `**bold**`, `*italic*`, `` `code` `` | bold, italic, code |
| `[words](https://…)`, `https://…` | a link |

Anything else is shown as it is written. An app keeps what it does not know: it changes the lines
the user changes and no others.

## API

Paths under `/api/notes` of `Req::BoardApi` (`crates/femmed/src/notes/`). A daemon from before notes
refuses them all (`path must be under ...`), and the app keeps the text. Bodies and answers are JSON. A
failure is `{"error": "<words>"}` with its status.

### Shapes

A **head**, as lists carry it:

```json
{"id": "01KD…", "scope": "chat:01KC…", "title": "Launch", "snippet": "ask Dora about the price",
 "done": 2, "total": 5, "rev": 90412, "created": 1798456000000, "updated": 1798457000000}
```

`done` of `total` ticks (`total` 0: no checklist). `snippet` is the first line after the title without
its marks; in a search, the line that matched. Times are Unix ms.

A **note** is a head with `"body"` and `"deleted"` (null, or when).

**scopes** names each scope a list speaks of, by its key:

```json
{"chat:01KC…": {"kind": "chat", "title": "Fix the login", "sid": "01KC…", "open": true},
 "org:femme": {"kind": "manager", "title": "FEMME", "person": "femme", "open": true}}
```

### Calls

| call | answer |
|---|---|
| `GET /api/notes?chat=<sid>` | `{"v":1, "rev", "scope", "notes":[head], "manager": {"scope", "notes":[head]} or null, "scopes"}` |
| `GET /api/notes?scope=<scope>` | the same for a scope by its key (a manager's page, with no one chat on show) |
| `GET /api/notes?all=1` | `{"v":1, "rev", "notes":[head], "scopes"}`: every note |
| `GET /api/notes?deleted=1` | the same for those deleted in the last 30 days, the last one first, each head with `deleted`; without those that say nothing |
| `GET /api/notes/<id>` | `{"note"}`, a deleted one too |
| `GET /api/notes/changes?since=<rev>` | `{"rev", "notes":[note], "more"}`: every note changed after `rev`, deleted ones too, oldest change first; `more`: ask again from this `rev` |
| `POST /api/notes` | makes one: `{"id"?, "chat" or "scope", "body", "deleted"?}` → `{"note"}`; with `"deleted": true` one that is deleted already |
| `PATCH /api/notes/<id>` | `{"body", "base_rev", "base"?}` → `{"note", "merged"}` |
| `DELETE /api/notes/<id>?base_rev=<rev>` | `{"note"}`, with `deleted` set |
| `POST /api/notes/<id>/restore` | `{"note"}`, back where it was |

A list asks for one of `chat`, `scope`, `all` and `deleted`. An unknown chat, manager or note is a 404, a call
that makes no sense a 400. A chat's list names its own scope in `scope` (`org:<person>` for a
manager's seat), whatever scope the older notes of a resumed conversation have.

Lists are newest change first. `q=<words>` (percent-encoded) on any of the lists keeps the
notes with all the words, in any case, and with or without the Turkish dots and accents
(`degisiklik` finds `Değişiklik`).

A note's text is at most 256 KiB (413). Merging two long ones may go over that; nothing is cut. Its lines
end in `\n`: the daemon makes that of `\r\n` and `\r`, in `body` and in `base`.

### Staying the same everywhere

`rev` grows with every change of any note and is a whole number a double holds. Each note carries the
`rev` of its own last change.

`since=<rev>&wait=<seconds>` on any list, and on `changes`, holds the answer until the newest `rev` is not
`since` any more, at most 25 s. So an app that shows notes asks, draws, and asks again with the
`rev` it was given. An app that keeps a copy (the phone, for offline) follows `changes`, starting at
`since=0`.

### Saving, and two devices at once

The app chooses a new note's `id` (a ULID; 8 to 64 letters, digits and `-`). Making one that is there
already answers 200 with the note as it stands and changes nothing, also when the text sent is
another one (the app sees that and saves with `PATCH`) and when the note is deleted (`deleted` says
so). So a retry is safe.

A save says what it was typed over: `base_rev`, the note's `rev` then, and `base`, its text then.

1. Nobody else changed it since (`base_rev` is the note's `rev`): the text is stored.
2. Somebody did, and `base` is there: the daemon merges both by lines and answers with the result and
   `"merged": true` (whenever the note's text is not the one that was sent). Where both changed the
   same lines, both versions stay, the other one's and then this one's, with what both wrote there
   once. Only when one version is the other with one stretch put in does the longer one stand alone:
   that is somebody typing on after a save whose answer was lost. No line that was typed is dropped.
3. Somebody did and there is no `base`: 409 with `{"error", "note"}`, the note as it is now. Nothing is
   stored.

The app then shows the note it was given. If the user typed on in the meantime, it keeps `base` and
`base_rev` of the save before and makes the text it sent the new `base`.

After a save with no answer, the app reads the note first (`GET /api/notes/<id>`). If its text is one
the app had sent, that text and its `rev` are the new `base` and `base_rev`; else it saves again with
the ones it has.

A save of the text that is there already changes nothing and grows no `rev`.

A save to a deleted note with something new in it brings it back: somebody was still writing in it. A delete with an old `base_rev`
is a 409 with the note, which stays: it says something the user has not seen. Without `base_rev` it
is deleted as it is. Deleting one that is deleted answers with it.

An app does not save an emptied note over its words. While it is open it waits; when it is left (or the app
ends) the app saves the words it had and then deletes the note, with the `rev` of that
save as `base_rev`, so that it can be brought back with them, and stays if another device wrote in it. The
words it had are the longest of what stood here since the last save, what is on its way, and `base`: with
Backspace held down the last text is one letter. A pause while it is cleared bit by bit saves what is left
by then, and that is all it had. A new note the box never had goes without a trace when it never had more
than two letters, the marks of a list aside.

A text that was typed over whole (all of it selected, then a letter, or a paste; or the note emptied first,
in whatever way, and written anew) is not lost either. When something else stands in place of the whole
text, and no more than half of its lines are in the note again when that is left or the app ends (one alone
may be the title both have), the app makes a new note with the text it had, in the same place and with
`"deleted": true`: it stands under the deleted ones at once and in no other list, on no device. At most one
for each time a note is open, none for a text of at most two letters, and none when the note itself goes
with that text. Nor is there one for a new note the box never had when it was emptied with a single line of
at most 40 letters (spaces too) in it: a few words tried and erased. For a longer line, or more of them,
there is. A daemon that does not know `deleted` here answers with a usual note: then the app deletes
it, and keeps at that until it is.

**A deleted note is not erased.** Deleting only marks it: its text stays in `femme.db` on the box, and
`restore` brings it back. The 30 days of "recently deleted" are how long it is listed, not how long it is
kept: after them its text is still there, and nothing removes it, retention neither. Only a note the box
never had goes for good when it is deleted.

No call under `/api/notes` is remembered by its op id: each is safe to send again.

### The table

`notes` (`crates/femme-store/src/notes.rs`): `id`, `scope`, `title`, `body`, `rev`, `created`,
`updated`, `deleted`. `rev` comes from the store's one counter, so `WHERE rev > ?` is every change.
It is made when the daemon starts and finds none, without a new schema version: a daemon from before notes
opens the same file, and leaves the table as it is.

## On the desktop

See "Notes" in `docs/desktop-ui.md`.
