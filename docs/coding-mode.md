# Coding mode

Code beside the chat: the changes of a git repository on the box, as diffs or whole files, with
comments that go to the chat, versions to step back to, and the file on show following the agent's
edits. It is one more content of the docked tile (`desktop/src/app/dock.rs`, `desktop/src/code/`);
the daemon's half is `crates/femmed/src/code/`.

What it shows is read from git and the disk, never from what an agent said it changed.

## The daemon's API

All of it through `Req::BoardApi`, under `/api/code`. Additive: an older app never asks, and an
older daemon answers 404, which the app words as "the box's FEMME is too old for this". Every answer
is JSON; a refusal is `{"error": "<words for the user>"}` with 400 (a bad question), 404 (not there)
or 409 (it changed meanwhile). Query values are percent-encoded.

`root` is a repository's top folder as `repos` gave it. It must lie under home and be the top of a
git work tree. `path` is relative to it: no `..`, nothing in `.git`, and no symlink that leaves the
repository. A revision is 4 to 40 hex digits, or one of the words below; nothing else reaches git.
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

- `Repo`: `{"root", "name", "branch" (null when detached), "head", "base" (what "branch vs main"
  compares with, such as `origin/main`; null when there is none), "dirty" (changed files), "sid",
  "chat" (the chat's name), "own" (it is the asked chat's), "at" (when that chat was last at work,
  Unix ms)}`. One entry per repository. A repository is the asked chat's when it is around the
  chat's folder, or around files named in the chat's newest tool calls (agents often work in a
  worktree elsewhere). For a manager's chat, and for any chat that started others, the repositories
  of those chats follow, the last at work first. The seats' own folders (`~/org/…`) are left out.
- `Changes`: `{"range", "from": rev or null, "to": rev or "work", "files": [{"path", "old" (its name
  before a rename, else null), "status": "M" "A" "D" "R" or "?" (not tracked), "add", "del", "bin"}],
  "commit": Commit or null, "more": n}` with at most 2,000 files, `more` counting the rest.
  `range` is `uncommitted` (HEAD against the work tree, untracked files too), `last` (HEAD's own
  commit), `branch` (from where HEAD left `base` to HEAD) or a revision (that commit's own change).
  `from` null: there is nothing before it (the first commit).
- `Side`: `{"text": "…" or null, "len": bytes, "why": null, "binary" or "big"}`; a side over 2 MB or
  not text comes without its text. `from` and `to` are a revision, `work` (the file on the disk) or
  `none`. A side that has no such file is null. `old` is the path on the `from` side.
- `Commit`: `{"hash", "subject", "author", "at" (Unix ms), "path" (the file's name then, when a path
  was asked for)}`.
- `watch` answers at once without a `stamp`, else when the repository's state is no longer the one
  `stamp` names (HEAD, the index, a changed file's size or time, or the file `path`), and after 20 s
  with `changed: false`. The daemon looks only while somebody waits here.
- `find` takes what the user clicked in a message: `file:///…`, an absolute path, a path relative to
  one of the chat's repositories (or the end of exactly one tracked file's path, `config.go`), each
  with an optional `:line` or `:from-to`; or a commit's hash. The chat's repositories are tried in
  the order of `repos`. 404 when nothing is there.
- `restore` puts `text` in the place of the file, only when the file on the disk still has the
  SHA-256 `expect` (hex; `"none"` when there must be no file), else 409. What was there is kept as a
  git blob (`git cat-file -p <was>`), so nothing is lost. The file keeps its mode. Nothing calls this
  but the user's confirmed "restore this version".
