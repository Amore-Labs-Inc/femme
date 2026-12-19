#!/bin/sh
# Tests server/claude-settings.jq, the filter server/bootstrap.sh (box) and laptop/sync.sh (laptop)
# keep ~/.claude/settings.json with. No real home is touched.
#   sh server/test/claude-settings.sh
set -u
jqf=$(cd "$(dirname "$0")/.." && pwd)/claude-settings.jq
box() { printf '%s' "$1" | jq -cS --argjson box true -f "$jqf"; }
laptop() { printf '%s' "$1" | jq -cS --argjson box false -f "$jqf"; }

fails=0
check() { # name, want, got
  if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: want [$2] got [$3]"; fails=$((fails + 1)); fi
}
boxkeys='"env":{"CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS":"60000","DEBUG_SDK":"1"},"permissions":{"defaultMode":"bypassPermissions"},"skipDangerousModePermissionPrompt":true'

check "an empty file gets ten years and the box's keys" "{\"cleanupPeriodDays\":3650,$boxkeys}" "$(box '{}')"
got=$(box '{"cleanupPeriodDays":9000,"model":"x","env":{"A":"1"}}')
check "a larger value is kept, with the keys already there" \
  '{"cleanupPeriodDays":9000,"env":{"A":"1","CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS":"60000","DEBUG_SDK":"1"},"model":"x","permissions":{"defaultMode":"bypassPermissions"},"skipDangerousModePermissionPrompt":true}' "$got"
check "a second run changes nothing" "$got" "$(box "$got")"
check "a smaller value is raised" 3650 "$(box '{"cleanupPeriodDays":7}' | jq .cleanupPeriodDays)"
check "the laptop gets the retention and nothing else" '{"cleanupPeriodDays":3650,"model":"x"}' "$(laptop '{"model":"x"}')"
check "bootstrap.sh applies this file as the box" 1 \
  "$(grep -c -- '--argjson box true -f server/claude-settings.jq' "$(dirname "$jqf")/bootstrap.sh")"
check "sync.sh applies this file as the laptop" 1 \
  "$(grep -c -- '--argjson box false -f server/claude-settings.jq' "$(dirname "$jqf")/../laptop/sync.sh")"

echo "$fails failed"
[ "$fails" -eq 0 ]
