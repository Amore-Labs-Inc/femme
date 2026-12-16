# The key vault

API keys live in FEMME instead of in `.env` files, chat messages and memory notes. You add
a key in the desktop app's Keys panel, with a name and a line on what it is for. Agents see
the name and that line. They never see the value.

## Where they are

On the daemon's machine (the box), in the state folder:

- `keys.json`: each key's name, description, when it was added, and its value sealed with
  ChaCha20-Poly1305. The name is the associated data, so a value moved under another name
  does not open.
- `keys.key`: the random 32-byte master key, made when the first key is added.

Both files are `0600`. No request returns a value (`Req::Keys` answers with names and
descriptions), and the request's debug print leaves the value out.

## How agents use them

- `femmed keys` lists the keys: name, then what each one is for. A Claude chat gets this list
  at start (a `SessionStart` hook in `~/.claude/settings.json`), so it knows which keys exist.
- `femmed keys run GROQ_KEY -- curl -H "Authorization: Bearer $GROQ_KEY" ...` runs the command
  with the key in its environment under its own name. Several keys: `femmed keys run A,B -- ...`.
  The command's output and errors come back with the value replaced by `[GROQ_KEY]`, and its exit
  code is passed on. Write `$GROQ_KEY` inside single quotes or after `sh -c` so that the command
  expands it, not the agent's own shell.
- `femmed keys add NAME --about "..."` (value on stdin) and `femmed keys rm NAME` do from a
  terminal what the panel does.

## What it does not stop

The vault keeps values out of transcripts, logs, grep hits and commits, which is where they
leaked before. An agent runs as the same user as the daemon and could read `keys.key` or
print a value in a disguised form (reversed, base64). The vault guards against accidents,
not against an agent that sets out to get a key. The output is also collected whole and
printed when the command ends, so a command that streams for a long time shows nothing
until it finishes.
