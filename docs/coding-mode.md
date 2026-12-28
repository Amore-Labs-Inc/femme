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

`root` is a repository's top folder as `repos` gave it. It must lie under home, be the top of a git
work tree, and be one a chat of FEMME works in or worked in: around its folder, or named by its
newest calls. Any other is 403. `path` is relative to it: no `..`, nothing in `.git`, no symlink that leaves the
repository, and nothing in a repository inside this one. A revision is 4 to 40 hex digits, or one of the words below; nothing else reaches git.
Git runs with `--no-optional-locks`, `--literal-pathspecs`, without external diff, textconv,
fsmonitor or a prompt, and is stopped after 10 s.

| call | answer |
| --- | --- |
| `GET /api/code/repos?sid=<chat>` | `{"repos": [Repo]}`, the best first |
| `GET /api/code/changes?root=&range=` | `Changes` |
| `GET /api/code/file?root=&path=&from=&to=[&old=]` | `{"old": Side or null, "new": Side or null}` |
| `GET /api/code/log?root=[&path=][&limit=]` | `{"commits": [Commit]}`, newest first (50; 200 at most) |
| `GET /api/code/watch?root=[&path=][&stamp=]` | `{"stamp": "…", "changed": bool}` |
| `GET /api/code/find?sid=&text=` | `{"kind": "file", "root", "path", "line": n or null}` or `{"kind": "commit", "root", "hash"}` |
| `POST /api/code/restore` | body `{"root", "path", "text", "expect"}`; `{"was": "<blob>" or null}` |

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
  `code/secret.rs`; `.env.example` is shown), and a file on the disk that git is told to ignore. `from` and `to` are a revision, `work` (the file on the disk) or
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
- `restore` puts `text` in the place of the file, only when the file on the disk still has the
  SHA-256 `expect` (hex; `"none"` when there must be no file), else 409. What was there is kept as a
  git blob (`git cat-file -p <was>`), so nothing is lost; no commit refers to it, so `git gc` may drop
  it after two weeks (git's default). The file keeps its mode. A symlink is refused. Nothing calls this
  but the user's confirmed "restore this version". It writes that one file and nothing else of the
  repository: no reset, checkout, stash or branch. While any chat is in the middle of a turn in that
  repository it is refused (409, with the chat's name), and so is a secret or ignored file.

## Beside the chat

The `±` button of the right strip, or `ctrl-shift-g`, opens the code of the chat on show in the
centre's right part (`desktop/src/app/code_dock.rs`), where a picture stands too; again, `close` or
Esc closes it. Every chat keeps its own panel while the app runs: its file, its place, and comments
that are not sent yet. A picture opened over it steps in front and gives the place back.

- **Coding mode** folds the sidebar, gives the code 60 % of the centre, sets the changed files in a
  column and shows the two versions side by side. Pressed again, or when the code leaves the screen,
  the sidebar is as it was before. Both widths can be dragged. In a window too narrow for the code
  beside the chat it opens in coding mode, or says that there is no room.
- **From a message**: a commit's hash or a file's name in code (`` `1bbd415` ``, `` `src/a.rs:12` ``) and
  a `file://` link open it there, at the line. Only the look of the word is judged as it is drawn;
  the daemon finds it, in the chat's repositories or its workers', or the panel says that there is
  none.
- **What it shows**: `uncommitted`, `last commit`, `vs main` (all of the branch, with what is not
  committed) or a clicked commit; as `diff` or whole `file`; `unified` or `split`. A chat with nothing
  uncommitted opens on its last commit. `N repos` lists the others: for a manager, those its workers
  are in, with branch and chat. Long lines wrap. `j` and `k` go through the changed files.
- **An edit lands**: the file changes on the screen by itself. The lines on screen stay where they are,
  the new ones light up once and keep a mark, and `updated · +2 −0` jumps to them. Edits within 15 s
  count as one. While a commit is on show the button says `changed since` instead. With reduced motion
  or low power the mark is there at once.
- **Comments**: a click on a line, a drag or a shift-click over several, opens a box under them. A
  comment follows its lines when the file changes. `put in the message` writes all of them into the
  chat's message box, with file, lines and a quote each; nothing is sent until you send it.
- **Versions**: `‹ now ›` (or `[` and `]`) steps through the file before each edit the open panel saw
  (40 a file, 24 MB in all, gone when the app closes) and its commits, each against the file now.
  `restore this version` asks first and puts that one file back. What was there becomes a version, so
  the restore can be undone the same way.

Off the screen the panel asks nothing. On it, one `watch` waits at the daemon, for the repository on
show and its file. After it closes, that last call ends within 10 s.

A chat with no repository, or a box whose FEMME has no `/api/code`, offers `the chat's latest edits`:
the card with the last five changes the agent said it made (`app/diffs.rs`).
