#!/bin/sh
# Tests server/cswap-auto.sh against a fake cswap that only notes how it was called and sleeps.
#   sh server/test/cswap-auto.sh
set -u
src=$(cd "$(dirname "$0")/.." && pwd)/cswap-auto.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/cswap-auto-test.XXXXXX") || exit 1
pid=''
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null; rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/state"
printf '#!/bin/sh\necho "$*" >> "%s/calls"\necho $$ >> "%s/pids"\nexec sleep 60\n' "$T" "$T" > "$T/bin/cswap"
chmod +x "$T/bin/cswap"
PATH=$T/bin:$PATH FEMME_STATE=$T/state CAP=80
export PATH FEMME_STATE CAP
failed=0
last_is() {  # what the last call becomes within 5 s
  i=0
  while [ "$i" -lt 25 ] && [ "$(tail -n 1 "$T/calls" 2>/dev/null)" != "$2" ]; do sleep 0.2; i=$((i + 1)); done
  if [ "$(tail -n 1 "$T/calls")" = "$2" ]; then echo "ok - $1"; else echo "not ok - $1"; failed=1; fi
}
free='auto --threshold 80 --strategy consume-first' held='auto --threshold 99 --strategy best'
sh "$src" > "$T/out" 2>&1 & pid=$!
last_is "no hold: consume-first at CAP" "$free"
printf '{"account":1,"since":0,"until":%s}' "$(($(date +%s) + 4))" > "$T/state/claude-hold.json"
last_is "a hold: best at 99" "$held"
last_is "its time is over: consume-first again" "$free"
printf '{"account":1,"since":0,"until":%s}' "$(($(date +%s) + 600))" > "$T/state/claude-hold.json"
last_is "a new hold" "$held"
rm "$T/state/claude-hold.json"
last_is "released: consume-first again" "$free"
[ "$(wc -l < "$T/calls")" -eq 5 ] && echo "ok - restarted only on a change" || { echo "not ok - extra restarts"; failed=1; }
kill "$pid"; wait "$pid"; pid=''
sleep 0.3
left=0
while read -r p; do ! kill -0 "$p" 2>/dev/null || left=1; done < "$T/pids"
if [ "$left" = 1 ]; then echo "not ok - a child is left"; failed=1; else echo "ok - stops with its child"; fi
exit $failed
