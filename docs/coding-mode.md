# Coding mode

Code beside the chat: the changes of a git repository on the box, as diffs or whole files, with
comments that go to the chat, versions to step back to, and the file on show following the agent's
edits. It stands where a docked picture does (`desktop/src/app/code_dock.rs`, `desktop/src/code/`);
the daemon's half is `crates/femmed/src/code/`.

What it shows is read from git and the disk, never from what an agent said it changed.

## The daemon's API

All of it through `Req::BoardApi`, under `/api/code`. Additive: an older app never asks, and an
older daemon answers 404, which the app words as "the box's FEMME is too old for this". Every answer
is JSON; a refusal is `{"error": "<words for the user>"}` with 400 (a bad question), 404 (not there),
403 (no chat works in that repository) or 409 (it changed meanwhile); 500 with the same body is git itself failing, or taking over 10 s. Query
values are percent-encoded (a `+` is a `+`).

`root` is a repository's top folder as `repos` gave it. It must lie under home and be the top of a git
work tree (else 400, or 404 when it is gone), and be one a chat of FEMME works in or worked in: around
its folder, or named by its newest calls (else 403). `path` is relative to it (else 400): no `..`, nothing in `.git`, no symlink that leaves the
repository, and nothing in a repository inside this one. A revision is 4 to 40 hex digits, or one of the words below; nothing else reaches git.
Git runs with `--no-optional-locks`, `--literal-pathspecs`, without external diff, textconv,
fsmonitor or a prompt, and is stopped after 10 s with everything it started. A filter that the
repository's own configuration sets (`filter.<name>.clean` in its `.git/config`) is not run, as looking
at a repository must not run its commands; the user's own ones are. With git-lfs set up only in the
repository (`git lfs install --local`) its files therefore look changed here.

| call | answer |
| --- | --- |
| `GET /api/code/repos?sid=<chat>` | `{"repos": [Repo]}`, the best first |
| `GET /api/code/changes?root=&range=` | `Changes` |
| `GET /api/code/file?root=&path=&from=&to=[&old=]` | `{"old": Side or null, "new": Side or null}` |
| `GET /api/code/log?root=[&path=][&limit=]` | `{"commits": [Commit]}`, newest first (50; 200 at most) |
| `GET /api/code/watch?root=[&path=][&stamp=]` | `{"stamp": "…", "changed": bool}` |
| `GET /api/code/stamp?sid=&path=` | `{"stamp": text}`: another one once the file was written again. Any file `FsRead` reads, in a repository or not; 404 when it is not there |
| `GET /api/code/find?sid=&text=` | `{"kind": "file", "root", "path", "line": n or null}` or `{"kind": "commit", "root", "hash"}` |
| `POST /api/code/names` | body `{"sid", "names": [text]}`; `{"there": [text]}` |
| `POST /api/code/restore` | body `{"root", "path", "text", "expect"[, "rev", "name"]}`; `{"was": "<blob>" or null}` |

- `Repo`: `{"root", "name", "branch" (null when detached), "head" (null before the first commit), "base" (what "branch vs main"
  compares with, such as `origin/main`; null when there is none but the branch itself), "dirty" (changed files), "sid",
  "chat" (the chat's name), "own" (it is the asked chat's), "at" (when that chat was last at work,
  Unix ms)}`. One entry per repository. A repository is the asked chat's when it is around the
  chat's folder, or around files named in the chat's newest tool calls (agents often work in a
  worktree elsewhere). For a manager's chat, and for any chat that started others, the repositories
  of those chats follow, the last at work first. The seats' own folders (`~/org/…`) are left out.
- `Changes`: `{"range", "from": rev or null, "to": rev or "work", "files": [{"path", "old" (its name
  before a rename, else null), "status": "M" "A" "D" "R" or "?" (not tracked), "add", "del", "bin"}],
  "commit": Commit or null, "more": n}` with at most 2,000 files, `more` counting the rest.
  `range` is `uncommitted` (HEAD against the work tree, untracked files too), `last` (HEAD's own
  commit), `branch` (from where HEAD left `base` to the work tree, untracked files too; 400 without a
  `base`) or a revision (that commit's own change; a merge is what it brought to its first parent).
  `from` null: there is nothing before it (the first commit). A submodule is one entry, a repository
  that only lies inside this one is none.
- `Side`: `{"text": "…" or null, "len": bytes, "why": null, "binary", "big",
  "secret" or "ignored"}`; a side over 2 MB or not text comes without its text. So does a file that
  holds secrets, in a commit too (`.env`, private keys, `credentials`, `.netrc` and their like, by name:
  `code/secret.rs`; `.env.example` is shown), on both sides when either has such a name, and a file on the disk that git is told to ignore. `from` and `to` are a revision, `work` (the file on the disk) or
  `none`. A side that has no such file is null. `old` is the path on the `from` side. A symlink is the
  name it points to, as git keeps it; it is never followed.
- `Commit`: `{"hash", "subject", "author", "at" (Unix ms), "path" (the file's name then, when a path
  was asked for)}`.
- `watch` answers at once without a `stamp`, else when the repository's state is no longer the one
  `stamp` names (HEAD, the index, a changed file's size or time, or the file `path`), and after 10 s
  with `changed: false`. The daemon looks only while somebody waits here. Without a `stamp` it says
  `changed: false`: ask it before `changes`, so that nothing between the two is missed. A `stamp` made
  with another `path` counts as changed.
- `find` takes what the user clicked in a message: `file:///…`, an absolute path, a path relative to
  one of the chat's repositories (or the end of exactly one tracked file's path, `config.go`), each
  with an optional `:line` or `:from-to`; or a commit's hash. A file git does not track yet is found by
  the end of its path when no tracked one is. The chat's repositories are tried in
  the order of `repos`. 404 when nothing is there.
- `names` says which of up to 300 words `find` would find, each repository read once for all of them and
  its list of files kept for 30 s. A click asks `find`, which reads anew.
- `restore` puts `text` in the place of the file, only when the file on the disk still has the
  SHA-256 `expect` (hex; `"none"` when there must be no file), else 409. What was there is kept as a
  git blob (`git cat-file -p <was>`), so nothing is lost; no commit refers to it, so `git gc` may drop
  it after two weeks (git's default). The file keeps its mode. A symlink is refused. Nothing calls this
  but the user's confirmed "restore this version". It writes that one file and nothing else of the
  repository: no reset, checkout, stash or branch. A secret or ignored file is refused, and so is a file
  in a repository inside this one.
  - *The last moment.* The new text is written in git's own folder (mode 0600, no commit takes it if a
    crash leaves it there) and the two files are swapped in one step. What comes out is looked at: when it
    is not `expect`, an agent wrote just then, and the two are swapped back (409). When the file was
    written once more in that moment too, the newest stays, and the message names the file the one before
    it is kept as. A process that has the old file open and writes on after the swap writes to a file that
    is gone; what it wrote until then is in the blob.
  - *From a commit*, `rev` and `name` (the file's path there) say which one. It is written as git checks it
    out, with the line ends and the encoding it has on the disk; 409 when `text` is not that version. A
    file git keeps through a filter (LFS) is refused: the commit only has a pointer to it.
  - *A chat at work.* While any chat that works in the repository is in the middle of a turn, or has an
    agent or a shell going in the background, it is refused (409, with the chat's name and what is
    running: a dev server left on holds it back until it is ended). Which repository
    a chat works in is seen by its folder and by the whole paths in its newest 150 items. So a chat is
    **not** seen that only uses relative paths after a `cd`, that named the repository longer ago than
    that, or whose folder is elsewhere while it names none; nor is an editor or a shell outside FEMME.
    The swap above still never loses what they wrote.

## Beside the chat

The `±` button of the right strip, or `ctrl-shift-g`, opens the code of the chat on show in the
centre's right part (`desktop/src/app/code_dock.rs`), where a picture stands too; again, `close` or
Esc closes it. Every chat keeps its own panel while the app runs: its file and its place. Comments that
are not sent yet are kept longer (below). A picture opened over it steps in front and gives the place back.

- **Coding mode** folds the sidebar, gives the code 60 % of the centre, sets the changed files in a
  column and shows the two versions side by side. Pressed again, or when the code leaves the screen,
  the sidebar is as it was before. Both widths can be dragged. In a window too narrow for the code
  beside the chat it opens in coding mode, or says that there is no room.
- **From a message**: a commit's hash or a file's name in code (`` `1bbd415` ``, `` `src/a.rs:12` ``) and
  a link to a source file open it there, at the line. A markdown file, a picture, a PDF or a plain text opens as
  a page instead (docs/desktop-ui.md, "A file beside the chat"), whose `code` button leads here. Such a word is underlined, and a link, only when the box
  finds it in the chat's repositories or its workers' (`names`, once for the words of a screenful; one
  that was not there is asked again when it is drawn after 90 s, then later each time, up to 15 min). A click opens it after 0.4 s, when no
  second one came: a double click selects the word. `ctrl` and a click opens it at once.
- **What it shows**: `uncommitted`, `last commit`, `vs main` (all of the branch, with what is not
  committed) or a clicked commit; as `diff` or whole `file`; `unified` or `split`. A chat with nothing
  uncommitted opens on its last commit. `N repos` lists the others: for a manager, those its workers
  are in, with branch and chat. Long lines wrap. `j` and `k` go through the changed files.
- **An edit lands**: the file changes on the screen by itself. The lines on screen stay where they are,
  the new ones light up once and keep a mark, and `updated · +2 −0` jumps to them. Edits within 15 s
  count as one. While a commit is on show the button says `changed since` instead. With reduced motion
  or low power the mark is there at once.
- **Text** is selected with the mouse and copied with `ctrl-c`, as in the transcript: a drag, a double
  click for the word, three for the line, shift to go on. The copy is what is in the file, without line
  numbers and signs, with tabs, blank lines and the lines a fold hides. Side by side, a selection stays
  in the column it began in. It holds while the list scrolls and while an edit changes other lines. A
  click on text does nothing else.
- **Comments** begin at the line numbers: a click there (a `+` shows on the line under the pointer), a
  drag or a shift-click over several, opens a box under them. A comment follows its lines when the file
  changes. When they are gone, it keeps the lines as they were, stands where they stood and says `these
  lines are gone since`, in the message too; when they come back, so does it. `put in the message`
  writes all of them into the chat's message box, with file, lines and a quote each; nothing is sent
  until you send it. What is half written when you go to another file, version, range or repository
  stays with its file: the box opens again there, and until then the bar below names it (`add as it is`
  makes it a comment).
- **Comments that are not sent stay**, the half-written ones too, when the chat or the app is closed or
  the app falls over: every letter is on this computer's disk, as with a message's draft, and beside it
  (`$XDG_STATE_HOME/femme/drafts/<sid>.code/`, else `~/.local/state/femme/...`; `code/saved.rs`). They are
  there when the chat's code is opened again, and nothing announces them; a box opens again when its file
  is on show, without taking the keyboard. They still find their lines when the file changed meanwhile. No
  copy of a commented file is kept for that, as it may hold secrets or be found to later. Kept are the lines
  you commented on, as they are, and 32 bits of a hash for each line of the file: they do not say what a line
  is, but somebody who can read your files could try guesses at a short one. `put in the message`, `remove` and
  `cancel` take them off the disk, and the last one takes the folder. A list that does not read is put aside
  (`<sid>.code-bad-<time>.json`), never written over; while it cannot be, nothing new is saved.
- **Versions**: `‹ now ›` (or `[` and `]`) steps through the file before each edit the open panel saw
  (40 a file, 24 MB in all, gone when the app closes) and its commits, each against the file now.
  `restore this version` asks first and puts that one file back. What was there becomes a version, so
  the restore can be undone the same way. When the box does not answer the panel does not say that it
  was not put back: it says that this is not known, and reads the file again.
- **The box does not answer**: what is on show stays, with your comments and the open box. A line above it
  says what is wrong, and the panel asks again by itself, after 5 s and then ever later, up to a minute.
- **A repository a link opened** stays when you come back to the chat, also when it is none of the chat's
  own; the list of repositories leads back to those.

Off the screen the panel asks nothing. On it, one `watch` waits at the daemon, for the repository on
show and its file. After it closes, that last call ends within 10 s.

A chat with no repository, or a box whose FEMME has no `/api/code`, offers `the chat's latest edits`:
the card with the last five changes the agent said it made (`app/diffs.rs`).

## Not done yet

- A comment on a file that is not on show follows its lines only when the file is shown again. One on the
  old side is not drawn once HEAD moved on, but still goes with the message.
- Comments are kept on the computer they were written on: another one does not show them.
- A call may wait for one of the four places git has before its 10 s begin.
- Two texts are compared on the window's thread when an edit lands; for two large files that have nothing
  in common that can take over a second.
