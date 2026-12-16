# FEMME for Claude Code

This plugin connects Claude Code on your laptop to your FEMME box, the server where FEMME
runs your Claude Code, Codex and Pi agents. Claude can then see and drive the chats on the
box, and you can hand the chat you are in over to the box.

## Install

In Claude Code:

    /plugin marketplace add Amore-Labs-Inc/femme
    /plugin install femme@femme

When it asks for **Box SSH host**, give the host you `ssh` to (default `agentbox`). Change it
later with `/plugin` or `claude plugin configure femme`.

### Only the MCP server, in one line

For Claude Code and the Claude desktop app at once (macOS or Linux), with your box's SSH host in
place of `agentbox`:

    curl -fsSL https://raw.githubusercontent.com/Amore-Labs-Inc/femme/main/plugin/claude/scripts/install-mcp.sh | sh -s -- agentbox

It checks that `ssh agentbox true` works with no prompt (the desktop app starts ssh without a
terminal), adds `femme` to Claude Code for every project, and adds it to the desktop app's
`claude_desktop_config.json`, keeping what else is there (the old file stays as `.bak`). Quit the
desktop app with Cmd+Q and open it again. `… | sh -s -- --remove` takes it out of both. Without
the plugin there is no `send-to-box` skill.

By hand, Claude Code only:

    claude mcp add --scope user femme -- ssh -T -o BatchMode=yes agentbox .local/bin/femmed mcp

By hand in the desktop app (`~/Library/Application Support/Claude/claude_desktop_config.json` on
macOS, `%APPDATA%\Claude\claude_desktop_config.json` on Windows, where the command is
`C:\\Windows\\System32\\OpenSSH\\ssh.exe`):

    {
      "mcpServers": {
        "femme": {
          "command": "/usr/bin/ssh",
          "args": ["-T", "-o", "BatchMode=yes", "agentbox", ".local/bin/femmed", "mcp"]
        }
      }
    }

claude.ai in a browser and the phone app cannot use it: they only take MCP servers reachable
over HTTPS.

## What Claude can do then

- List the chats on the box, read one, start a new one in a folder, or send a message to one
  (the `femme` MCP server, which is `femmed mcp` run on the box over ssh).
- Send this chat to the box and keep going there: ask "send this chat to my box"
  (the `send-to-box` skill). Your project folder goes to the same path on the box, kept in
  two-way sync when `mutagen` is installed (copied once otherwise), and the conversation
  opens as a FEMME chat you can follow in the desktop or phone app.

## Requirements

- FEMME installed on the box (`~/.local/bin/femmed` there).
- SSH key login to the box with no password prompt: `ssh <host> true` must just work.
- `rsync` on the laptop; `mutagen` for live folder sync (optional).
- Same home path on both machines for sending chats (folders and the session file go to the
  same absolute path on the box).
