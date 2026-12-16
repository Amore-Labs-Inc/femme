# Guests: teammates with their own chats on your box

A guest talks to agents on your box from their own Claude (Claude Code or the Claude desktop
app), through the femme MCP server, in chats of their own. They do not see, message or close
yours.

## Their gateway chat

A guest's main tool is `ask`: it puts a question or a task to their own gateway chat on the box
(the chat in their folder labelled with their name, started on first use) and returns its answer,
waiting up to 4 minutes; past that it says to read the chat later. The gateway is a Claude agent
on the box with what every agent there has: the team board (`femmed team`), the other chats
(`femmed chats`, `femmed send`), the code. Each message reaches it signed
`[onur, a teammate, through the femme MCP]`, so it knows who is asking.

From the box, `femmed ask --guest onur [--via "on WhatsApp"] [--wait 240] "<text>"` puts a
message to the same chat and prints its answer: Exposure Instinct hands a teammate's WhatsApp
messages on this way, so their WhatsApp and their Claude talk to one conversation.

## What a guest can and cannot do

- Their MCP tools (`list_chats`, `read_chat`, `start_chat`, `send_message`, `stop_chat`,
  `close_chat`) see only chats in their folder on the box, `~/guests/<name>`. A new chat starts
  there (or in a folder inside it); a guest cannot resume one of your conversations.
- Their SSH key runs nothing but that MCP server: no shell, no port forwarding.
- **The agent in a guest's chat runs as your user.** It can read your files and keys if asked
  to. A guest is someone you trust with that; for a hard wall, give them their own Linux user and
  their own FEMME.
- You see their chats in your FEMME apps like any other, under `~/guests/<name>`.

## Quiet chats compact themselves

When a guest's chat has done new work and then been quiet for 15 minutes, the daemon sends it
`/compact`, so the next message starts from a short conversation. Chats under 20k tokens are left
alone, and a chat compacts once per quiet spell.

## Adding a guest

1. They send you their SSH public key (`~/.ssh/id_ed25519.pub`).
2. On the box, add one line to `~/.ssh/authorized_keys` (their name: lowercase letters, digits,
   `-`):

   ```
   command="/home/<you>/.local/bin/femmed mcp --guest onur",restrict ssh-ed25519 AAAA… onur
   ```

3. They run the one-line install on their laptop with your box's address (it checks the key
   works, then adds `femme` to Claude Code and the Claude desktop app):

   ```
   curl -fsSL https://raw.githubusercontent.com/Amore-Labs-Inc/femme/main/plugin/claude/scripts/install-mcp.sh | sh -s -- <you>@<box address>
   ```

Taking a guest away: delete their line from `authorized_keys`. Their chats stay until you close
them.
