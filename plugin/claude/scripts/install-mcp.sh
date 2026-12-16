#!/bin/sh
# The femme MCP server (`femmed mcp` on the box, over ssh) in Claude Code and in the Claude
# desktop app, in one line:
#
#   curl -fsSL https://raw.githubusercontent.com/Amore-Labs-Inc/femme/main/plugin/claude/scripts/install-mcp.sh | sh -s -- <box ssh host>
#
# macOS and Linux. Run it again to change the host; `--remove` takes it out of both.
set -eu

host="${1:-agentbox}"
name=femme

case "$(uname -s)" in
  Darwin) desktop="$HOME/Library/Application Support/Claude/claude_desktop_config.json" ;;
  *) desktop="${XDG_CONFIG_HOME:-$HOME/.config}/Claude/claude_desktop_config.json" ;;
esac

# Sets (or, with an empty host, removes) mcpServers.femme in the desktop app's config, keeping
# everything else in it. A file that is not JSON is left as it is and the script stops.
desktop_set() {
  h="$1"
  [ -n "$h" ] || [ -f "$desktop" ] || return 0
  mkdir -p "$(dirname "$desktop")"
  [ -f "$desktop" ] && cp "$desktop" "$desktop.bak"
  if [ "$(uname -s)" = Darwin ]; then
    # JavaScript for Automation ships with every Mac; python3 may not.
    osascript -l JavaScript - "$desktop" "$h" <<'JXA'
ObjC.import('Foundation');
function run(argv) {
  const path = argv[0], host = argv[1];
  const fm = $.NSFileManager.defaultManager;
  let cfg = {};
  if (fm.fileExistsAtPath(path)) {
    const s = $.NSString.stringWithContentsOfFileEncodingError(path, $.NSUTF8StringEncoding, null).js;
    if (s && s.trim()) cfg = JSON.parse(s);
  }
  cfg.mcpServers = cfg.mcpServers || {};
  if (host) {
    cfg.mcpServers.femme = {command: '/usr/bin/ssh', args: ['-T', '-o', 'BatchMode=yes', host, '.local/bin/femmed', 'mcp']};
  } else {
    delete cfg.mcpServers.femme;
  }
  $(JSON.stringify(cfg, null, 2) + '\n').writeToFileAtomicallyEncodingError(path, true, $.NSUTF8StringEncoding, null);
}
JXA
  else
    python3 -I - "$desktop" "$h" <<'PY'
import json, os, shutil, sys
path, host = sys.argv[1], sys.argv[2]
cfg = {}
if os.path.exists(path):
    text = open(path).read()
    if text.strip():
        cfg = json.loads(text)
servers = cfg.setdefault("mcpServers", {})
if host:
    ssh = shutil.which("ssh") or "/usr/bin/ssh"
    servers["femme"] = {"command": ssh, "args": ["-T", "-o", "BatchMode=yes", host, ".local/bin/femmed", "mcp"]}
else:
    servers.pop("femme", None)
tmp = path + ".tmp"
with open(tmp, "w") as f:
    json.dump(cfg, f, indent=2)
    f.write("\n")
os.replace(tmp, path)
PY
  fi
}

code_set() {
  command -v claude >/dev/null 2>&1 || { echo "Claude Code: not installed here, skipped"; return 0; }
  claude mcp remove --scope user "$name" >/dev/null 2>&1 || true
  [ -n "$1" ] || { echo "Claude Code: removed"; return 0; }
  claude mcp add --scope user "$name" -- ssh -T -o BatchMode=yes "$1" .local/bin/femmed mcp >/dev/null
  echo "Claude Code: added (every project)"
}

if [ "$host" = "--remove" ]; then
  code_set ""
  desktop_set ""
  echo "Claude desktop app: removed (quit it with Cmd+Q and open it again)"
  exit 0
fi

# The app starts ssh without a terminal: a key that needs a prompt would fail there silently.
if ! ssh -o BatchMode=yes -o ConnectTimeout=10 "$host" true </dev/null; then
  echo "cannot ssh to '$host' without a prompt: set up key login first (ssh $host true must just work)" >&2
  exit 1
fi
if ! ssh -o BatchMode=yes "$host" test -x .local/bin/femmed </dev/null; then
  echo "'$host' has no FEMME (~/.local/bin/femmed): install FEMME there first" >&2
  exit 1
fi

code_set "$host"
desktop_set "$host"
echo "Claude desktop app: added to $desktop (quit the app with Cmd+Q and open it again)"
