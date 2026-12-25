#!/bin/sh
# Runs `cswap auto` for femme-cswap.service, by whether the user holds an account. femmed writes
# $STATE/claude-hold.json ({"account":1,"since":...,"until":...}, unix seconds) when the user
# switches by hand. While it is valid cswap runs with `best`, which stays on the active account until
# a window is at 99%; otherwise with `consume-first` at $CAP, which moves to the account whose week
# resets soonest. A hold that starts or ends restarts cswap within a second or two (it ends its loop
# cleanly on SIGTERM). fable-cap.sh ends a hold early. 99, not 100: the box then moves before a turn
# is refused.
set -u
state=${FEMME_STATE:-$HOME/.local/state/femme}
hold=$state/claude-hold.json
held() {
  [ -s "$hold" ] || return 1
  until=$(jq -r '.until | numbers | floor' "$hold" 2>/dev/null)
  [ -n "$until" ] && [ "$until" -gt "$(date +%s)" ]
}
pid=''
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null; wait; exit 0' TERM INT
while :; do
  if held; then
    mode=held
    cswap auto --threshold 99 --strategy best &
  else
    mode=free
    cswap auto --threshold "${CAP:-60}" --strategy consume-first &
  fi
  pid=$!
  while kill -0 "$pid" 2>/dev/null; do
    if held; then now=held; else now=free; fi
    [ "$now" = "$mode" ] || break
    sleep 1
  done
  if kill "$pid" 2>/dev/null; then
    wait "$pid"
    echo "cswap-auto: $mode -> $now"
  else
    wait "$pid"
    exit $?  # cswap ended by itself: systemd starts this again
  fi
done
