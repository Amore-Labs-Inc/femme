# The key vault

API keys live in FEMME instead of in `.env` files, chat messages and memory notes. You add
a key in the desktop app's apps card, `keys` tab (the `▦` button in the right strip), with a
name and a line on what it is for, or with `femmed keys add`. Agents see the name and that
line. They never see the value.

## Where they are

On the daemon's machine (the box), in the state folder:

- `keys.json`: each key's name, description, when it was added, and its value sealed with
  ChaCha20-Poly1305. The name is the associated data, so a value moved under another name
  does not open.
- `keys.key`: the random 32-byte master key, made when the first key is added.

Both files are `0600`. `Req::Keys` answers with names and descriptions, and the request's
debug print leaves the value out. One request returns a value, to you only:
`POST /api/apps/vault/<NAME>/reveal` answers an enrolled desktop or phone and nothing else
(not the `femmed` CLI, not the MCP, not the local socket), and each use is written in the apps'
events as `secret_revealed`. The desktop's `keys` tab and the phone's Box tab show a value that
way for 30 seconds, the phone after Face ID or the passcode. `GET /api/apps/vault` lists the
names.

## How agents use them

- `femmed keys` lists the keys: name, then what each one is for. A Claude chat gets this list
  at start (a `SessionStart` hook in `~/.claude/settings.json`), so it knows which keys exist.
- `femmed keys run GROQ_KEY -- curl -H "Authorization: Bearer $GROQ_KEY" ...` runs the command
  with the key in its environment under its own name. Several keys: `femmed keys run A,B -- ...`.
  The command's output and errors stream back as they come, with every secret FEMME knows
  replaced by its label: every key in the vault (`[GROQ_KEY]`), not only the ones asked for, and
  every secret variable of the apps (`[shop/DATABASE_URL]`, its previous value too). Each value of
  6 bytes or more is matched as it is, in base64 (both alphabets, all three alignments), in hex
  (both cases), percent-encoded and JSON-escaped. Its exit code is passed on. Write `$GROQ_KEY` inside single quotes or after `sh -c` so that the command
  expands it, not the agent's own shell.
- `femmed keys add NAME --about "..."` (value on stdin) and `femmed keys rm NAME` do from a
  terminal what the panel does.

## What it does not stop

The vault keeps values out of transcripts, logs, grep hits and commits, which is where they
leaked before. An agent runs as the same user as the daemon and could read `keys.key` or
print a value in a form the scrub does not know: reversed, one character per line, split by
other bytes, compressed, ROT13. The vault guards against accidents, not against an agent that
sets out to get a key. To catch a value split across two reads, the scrub holds back the last
bytes of the output (as many as the longest form of any secret, less one) until more comes or
the command ends, so a prompt without a newline can show late.
