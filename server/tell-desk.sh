#!/usr/bin/env bash
# Tells the owner of a fault once, through whoever sits on the org's seat 'desk'.
#   tell-desk.sh <kind> fault "<text>"   the first time only; silent while the fault lasts
#   tell-desk.sh <kind> ok "<text>"      once after a told fault, else silent
# What was told is a file per kind in the state folder, written only after the message went out, so a
# message that cannot be sent is tried again at the next call. The chat is looked up each time: the
# seat changes chats.
set -eu
kind=$1 now=$2 text=$3
told=${FEMME_STATE:-$HOME/.local/state/femme}/told
if [ "$now" = fault ]; then [ ! -e "$told/$kind" ] || exit 0; else [ -e "$told/$kind" ] || exit 0; fi
# The first chat under the line "desk (...": `  <model>: <id> "<label>", <status>`.
desk=$(timeout 30 femmed org | awk '/^[^ ]/ { on = /^desk \(/ } on && /^  [^ ][^:]*: [a-z0-9]+ "/ && !id { sub(/^[^:]*: /, ""); id = $1 } END { print id }') || desk=''
[ -n "$desk" ] || { echo "nobody sits on the seat desk: $kind not told"; exit 1; }
timeout 60 femmed send "$desk" "$text" >/dev/null || { echo "message to desk failed: $kind not told"; exit 1; }
mkdir -p "$told"
if [ "$now" = fault ]; then date -Is >"$told/$kind"; else rm "$told/$kind"; fi
echo "desk told: $kind $now"
