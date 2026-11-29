# Topic index: bundle past chats into manual headers

Bundles past Claude Code chats into a set of **manual topic headers** using a small local
embedding model (`sentence-transformers/all-MiniLM-L6-v2` via `fastembed`). Fully offline after the
one-time model download; no chat text leaves the box.

## What is private (never in this repo)

The chats, the generated mapping, your header edits and overrides live in the state dir
(`$FEMME_STATE`, else `~/.local/state/femme`), and are gitignored:

| Path | What |
|------|------|
| `<state>/topic-headers.json` | the editable headers (`label`, `desc`, `words`, `id`) |
| `<state>/topic-overrides.json` | `{uuid: header-id}` pins that win over the model |
| `<state>/reports/chats-by-topic.json` | `uuid -> header + score` mapping (for the `+` menu) |
| `<state>/reports/chats-by-topic.md` | the human-readable bundle |
| `<state>/.venv/` | the Python 3.12 venv with `fastembed` |

Only this code and `headers.example.json` (a starter template) are committed.

## Setup (once)

`onnxruntime` has no Python 3.15 wheel, so use 3.12:

```bash
uv venv --python 3.12 ~/.local/state/femme/.venv
uv pip install --python ~/.local/state/femme/.venv/bin/python fastembed
# first run downloads the model (~90 MB) once
```

If `<state>/topic-headers.json` does not exist yet, seed it from the template:

```bash
cp tools/topic-index/headers.example.json ~/.local/state/femme/topic-headers.json
```

## Run

```bash
PY=~/.local/state/femme/.venv/bin/python
$PY -I tools/topic-index/topic-index-dense.py
```

It prints the per-header counts, a few examples per header, and the **weak matches**
(score < 0.25) with their uuid, current guess and title.

- Chats under `/tmp` are forced into `scratch` (test/probe/agent scratchpads), so they never
  pollute a project header.
- Each chat is embedded from up to 12 user + 6 assistant messages (6000 chars) plus its title
  and the last two path segments.

## Pin a chat (manual override)

```bash
$PY -I tools/topic-index/topic-index-dense.py --pin <uuid> <header-id>   # force it
$PY -I tools/topic-index/topic-index-dense.py --pin <uuid> -             # undo
$PY -I tools/topic-index/topic-index-dense.py                            # rerun to apply
```

Header ids are the `id` fields in `topic-headers.json` (e.g. `femme`, `claude`, `experimental`,
`tinkertech`, `personal`, `scratch`).

## Edit the headers

Change `topic-headers.json` (add/rename/merge headers, tweak `desc`/`words`), rerun. The `desc`
sentence drives the embedding, so make it a plain description of what belongs there.
