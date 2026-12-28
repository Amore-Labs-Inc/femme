#!/usr/bin/env bash
# bootstrap.sh runs this between the build and the restart: when the user has written to a chat in
# the last ten minutes and it has not said a word yet, the restart waits for its first words,
# FEMME_LOOK_SECS (120) at most. A chat that works on in silence for longer holds up no deploy. The chat itself lives through a restart either way; only the app connects again.
# Whatever goes wrong here (no database, another shape, no python3, a look that hangs) means: restart.
limit=${FEMME_LOOK_SECS:-120}
db=${FEMME_STATE:-$HOME/.local/state/femme}/femme.db
# Prints how many working chats have a message of the user's that nothing was said to yet. Another
# chat's message, FEMME's own notes, a command and the task a spawned chat was given are not the user's.
waiting() {
  timeout -k 1 5 python3 -I - "$db" 2>/dev/null <<'P'
import sqlite3, sys, time, urllib.parse
d = sqlite3.connect("file:" + urllib.parse.quote(sys.argv[1]) + "?mode=ro", uri=True, timeout=2)
print(d.execute("""
  SELECT count(*) FROM sessions s WHERE s.closed IS NULL AND s.status = 'working' AND
    (SELECT max(u.seq) FROM items u WHERE u.session_id = s.id AND u.kind = 'user_message'
       AND u.status = 'completed' AND u.parent IS NULL AND u.ts > ?
       AND ltrim(u.preview) NOT LIKE '[from FEMME chat%' AND ltrim(u.preview) NOT LIKE '(FEMME%'
       AND ltrim(u.preview) NOT LIKE '<task-notification%' AND ltrim(u.preview) NOT LIKE '/%'
       AND trim(u.preview) <> 'Continue from where you left off.'
       AND (s.parent IS NULL OR u.seq > (SELECT min(f.seq) FROM items f
             WHERE f.session_id = s.id AND f.kind = 'user_message')))
    > coalesce((SELECT max(a.seq) FROM items a WHERE a.session_id = s.id
       AND a.kind = 'assistant_message' AND a.parent IS NULL), 0)""", ((time.time() - 600) * 1000,)).fetchone()[0])
P
}
SECONDS=0
while [ "$SECONDS" -lt "$limit" ]; do
  n=$(waiting) || break
  case $n in 0 | '' | *[!0-9]*) break ;; esac
  sleep 1
done
[ "$SECONDS" -lt 2 ] || echo "the restart waited $SECONDS s for a chat's first words"
exit 0
