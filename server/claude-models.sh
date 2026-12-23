#!/usr/bin/env bash
# Finds the newest model of each Claude family and writes <state>/claude-models.json
# ({"opus":"claude-opus-5-6",...}); the daemon starts chats on what it names (models.rs
# `claude_latest`). Claude Code's own aliases lag a release, so each family's next ids are tried
# (x.y+1, then x+1.0) with a one-word prompt: an id the CLI does not know costs nothing.
# ~/.claude/settings.json's "model", when it is an older id of a family, moves up too.
# Run nightly by claude-update.sh, before its "no pending update" exit.
#   DRY=1 claude-models.sh   probe and print, write nothing
set -uo pipefail
export PATH="$HOME/.local/share/mise/shims:$HOME/.local/bin:$PATH"
state=${FEMME_STATE:-$HOME/.local/state/femme}
out=$state/claude-models.json
settings=$HOME/.claude/settings.json
cd "$HOME" || exit 1

# ponytail: the built-in table; keep in step with models.rs `BUILT_IN`
cur=$(cat "$out" 2>/dev/null || echo '{}')
cur=$(jq -c '{opus:"claude-opus-5-6",sonnet:"claude-sonnet-5-6",haiku:"claude-haiku-5-5",fable:"claude-fable-5-2"} + .' <<<"$cur" 2>/dev/null) \
  || cur='{"opus":"claude-opus-5-6","sonnet":"claude-sonnet-5-6","haiku":"claude-haiku-5-5","fable":"claude-fable-5-2"}'

works() {
  timeout 120 claude -p --model "$1" --max-turns 1 --output-format json "Reply with: ok" 2>/dev/null \
    | jq -e --arg m "$1" '.is_error != true and (.modelUsage // {} | has($m))' >/dev/null 2>&1
}

new=$cur
for fam in opus sonnet haiku fable; do
  id=$(jq -r --arg f "$fam" '.[$f]' <<<"$cur")
  while :; do
    IFS=- read -r _ _ major minor <<<"$id"
    next=''
    for c in "claude-$fam-$major-$((minor + 1))" "claude-$fam-$((major + 1))-0"; do
      if works "$c"; then next=$c; break; fi
    done
    [ -n "$next" ] || break
    echo "claude-models: $fam $id -> $next"
    id=$next
  done
  new=$(jq -c --arg f "$fam" --arg id "$id" '.[$f] = $id' <<<"$new")
done
echo "claude-models: $new"
[ "${DRY:-0}" = 1 ] && exit 0
mkdir -p "$state"
printf '%s\n' "$new" >"$out.tmp" && mv "$out.tmp" "$out"

# The user's default model: an older id of a family becomes that family's newest.
if [ -f "$settings" ]; then
  have=$(jq -r '.model // empty' "$settings")
  fam=$(sed -nE 's/^claude-([a-z]+)-[0-9]+-[0-9]+(\[.*\])?$/\1/p' <<<"$have")
  want=$(jq -r --arg f "$fam" '.[$f] // empty' <<<"$new")
  if [ -n "$want" ] && [ "${have%%\[*}" != "$want" ]; then
    suffix=${have#"${have%%\[*}"}  # keeps a context suffix like [1m]
    jq --arg m "$want$suffix" '.model = $m' "$settings" >"$settings.tmp" && mv "$settings.tmp" "$settings"
    echo "claude-models: settings.json model $have -> $want$suffix"
  fi
fi
