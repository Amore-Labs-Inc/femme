#!/bin/sh
# Tests server/before-restart.sh on a made-up database: whom the restart waits for, and that nothing
# makes it wait for longer than its limit.
#   sh server/test/before-restart.sh
set -u
src=$(cd "$(dirname "$0")/.." && pwd)/before-restart.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/before-restart-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/state" "$T/bin"
export HOME="$T" FEMME_STATE="$T/state" FEMME_LOOK_SECS=6
failed=0
check() { if [ "$2" = "$3" ]; then echo "ok - $1"; else echo "not ok - $1: '$2', not '$3'"; failed=1; fi; }
sql() { python3 -I -c 'import sqlite3, sys; d = sqlite3.connect(sys.argv[1]); d.executescript(sys.argv[2])' "$T/state/femme.db" "$1"; }
# one chat with these items: `kind:preview`, in their order
chat() {  # status parent item...
  rm -f "$T/state/femme.db"
  sql "CREATE TABLE sessions(id, status, closed, parent);
       CREATE TABLE items(session_id, seq INTEGER PRIMARY KEY, kind, status, preview, ts, parent);
       INSERT INTO sessions VALUES(1, '$1', NULL, $2);"
  shift 2
  for i in "$@"; do say "${i%%:*}" "${i#*:}"; done
}
say() { sql "INSERT INTO items(session_id, kind, status, preview, ts) VALUES(1, '$1', 'completed', '$2', $(date +%s)000);"; }
# `at once`, `the whole limit` or `in between`
took() {
  a=$(date +%s%N); "$src" > "$T/out" 2>&1; r=$?; ms=$((($(date +%s%N) - a) / 1000000))
  [ "$r" = 0 ] || { echo "exit $r"; return; }
  if [ "$ms" -lt 2000 ]; then echo at once; elif [ "$ms" -ge 4500 ]; then echo the whole limit; else echo in between; fi
}
u=user_message a=assistant_message
check "no database" "$(took)" "at once"
echo nonsense > "$T/state/femme.db"
check "a file that is no database" "$(took)" "at once"
chat idle NULL $u:hello
check "a chat that is not working" "$(took)" "at once"
chat working NULL $u:hello "$a:I look."
check "a chat that has said something" "$(took)" "at once"
chat working NULL $u:one $a:done turn_end: "$u:[from FEMME chat ab12cd] go on"
check "a chat at another chat's message" "$(took)" "at once"
chat working 7 "$u:the task it was given"
check "a spawned chat at its task" "$(took)" "at once"
chat working NULL $u:one $a:done turn_end: $u:two
check "a chat that owes the user a word: the limit" "$(took)" "the whole limit"
sql "UPDATE items SET ts = ts - 660000;"
check "a word owed for eleven minutes" "$(took)" "at once"
chat working NULL $u:one $a:done turn_end: $u:two
(sleep 2; say $a "I look.") &
check "its first words end the wait" "$(took)" "in between"
wait
chat working NULL $u:hello
printf '#!/bin/sh\necho many\n' > "$T/bin/python3"; chmod +x "$T/bin/python3"
check "an answer that is no number" "$(PATH="$T/bin:$PATH" took)" "at once"
printf '#!/bin/sh\nexec sleep 60\n' > "$T/bin/python3"
s=$(date +%s); PATH="$T/bin:$PATH" "$src" > /dev/null; r=$?
check "a look that hangs is ended, and the restart comes" "$r $([ $(($(date +%s) - s)) -le 11 ] && echo soon)" "0 soon"
exit $failed
