#!/bin/sh
# Holds Claude accounts out of cswap's rotation (femme-fable-cap.service). Each pass (every
# FABLE_CAP_INTERVAL seconds, default 60) holds an account, with `cswap disable` and a line in
# $STATE/fable-held, when one of its rules trips:
#   - every account, while any Fable chat runs: its Fable weekly is at FABLE_CAP% (default 96) or
#     more. "A Fable chat runs": a FEMME chat whose model is Fable (`femmed chats`), or a `claude`
#     process started with a Fable model. FABLE_RUNNING=1 or 0 overrides that check. The accounts
#     panel's "hold Fable-spent accounts" switch turns the rule off ($STATE/fable-hold-off);
#   - an account with an entry in $STATE/caps.json, which femmed writes for the desktop app and this
#     loop re-reads every pass ({"<number>": {"five_hour": 80, "weekly": 90}}, either key optional):
#     its 5-hour or its 7-day window is at that cap or more. A cap is a whole number from 50 to 99;
#     any other value, or a caps.json that is not one JSON object, is ignored with a log line;
#   - every account: its claude.ai sign-in has ended (`loginExpiresAt` in `cswap list --json` is in
#     the past), so every run on it would fail at sign-in. No date, or one that is not ISO 8601 UTC:
#     no sign-in rule for that account. A new sign-in that moves the date ahead clears it.
# The Fable rule is off while no Fable chat runs: an account whose Fable is spent then keeps serving
# Opus instead of sitting out of rotation (it was always on until 2026-11-27, and parked accounts
# with Opus left). When the last Fable chat ends, accounts held only for Fable come back.
# If the active account trips, the box moves: `cswap switch --strategy best`, plus `--model Fable`
# when its Fable rule tripped (cswap only moves to an account with more headroom; the next pass
# retries). A held account comes back (`cswap enable`) once none of its rules trips; only accounts
# held here are re-enabled. Unknown usage (cswap has no recent measurement, or a capped window has
# no pct) neither holds nor releases; a Fable window cswap does not list counts as 0%.
# femme-cswap.service (`cswap auto --threshold $CAP --strategy consume-first`) also moves the box off
# the active account at the global CAP, so a per-account cap above CAP cannot keep the box on that
# account: set CAP=99 (the highest a cap can be) and only the per-account caps move it.
# An account the user switched to by hand is held for them ($STATE/claude-hold.json, written by
# femmed; see cswap-auto.sh): none of the rules above touches it. This loop ends that hold early, with
# the reason in $STATE/claude-hold-ended.json, when the account has run out (a window at 99%), its
# sign-in ended, it was disabled or removed, or the box is on another account.
# $STATE is $FEMME_STATE, else ~/.local/state/femme. FABLE_CAP_ONCE=1 runs one pass and exits.
set -u
cd "$(dirname "$0")/.." || exit 1  # the checkout root: .env and every path below are relative to it
# shellcheck source=/dev/null
[ -f ./.env ] && . ./.env
FABLE_CAP=${FABLE_CAP:-96}
interval=${FABLE_CAP_INTERVAL:-60}
state=${FEMME_STATE:-$HOME/.local/state/femme}
held=$state/fable-held      # account numbers this loop disabled, one per line
caps_file=$state/caps.json  # per-account caps, written by femmed
hold_file=$state/claude-hold.json  # the account the user switched to by hand, written by femmed
log() { printf '%s %s\n' "$(date -u +%FT%TZ)" "$*"; }
case $FABLE_CAP in ''|*[!0-9]*) log "FABLE_CAP is not a whole percent: $FABLE_CAP"; exit 1 ;; esac
case $interval in ''|*[!0-9]*) log "FABLE_CAP_INTERVAL is not a whole number of seconds: $interval"; exit 1 ;; esac
mkdir -p "$state"; touch "$held"

# jq: whether a caps.json value is a usable cap. (The $ names in the jq programs are jq's: SC2016.)
is_cap='def is_cap: type == "number" and . == floor and . >= 50 and . <= 99;'

# jq over the caps object: one line for each entry or cap it ignores (null means unset: no line).
# shellcheck disable=SC2016
caps_problems=$is_cap'
  to_entries[] | .key as $k | .value | select(. != null)
  | if type != "object" then "caps.json: account \($k) ignored: not an object"
    else to_entries[]
      | select((.key == "five_hour" or .key == "weekly") and .value != null and (.value | is_cap | not))
      | "caps.json: account \($k) \(.key) cap ignored: \(.value | tojson) is not a whole number from 50 to 99"
    end'

# jq over `cswap list --json`: one line per account, "number active disabled fable_tripped tripped
# known what", where what names the tripped rules (else all of them) with their pct and cap, or the
# sign-in date. $fable is "1" while a Fable chat runs: only then is there a Fable rule. A usage rule whose
# pct is unknown (null) neither trips nor counts as known; an account without a usable loginExpiresAt
# has no sign-in rule at all. $now is ISO 8601 UTC with whole seconds, so it compares with the date
# (fraction cut) as a string.
# shellcheck disable=SC2016
rows_jq=$is_cap'
  def pct: if type == "object" and (.pct | type) == "number" then .pct | floor else null end;
  def usage_rule: . + {trip: (if .pct == null then null else .pct >= .cap end),
                       what: "\(.name) at \(.pct)% (cap \(.cap)%)"};
  ($fable_cap | tonumber) as $fcap
  | .accounts[] | select((.number | type) == "number")
  | (.number | tostring) as $n
  | (.usage | if type == "object" then . else null end) as $u
  | ($caps[$n] | if type == "object" then . else {} end) as $c
  | [ ($fable | select(. == "1") | {name: "Fable weekly", fable: true, cap: $fcap,
        pct: (if $u == null then null
              else first($u.scoped[]? | select(.name? == "Fable")) // {pct: 0} | pct end)} | usage_rule),
      ($c.five_hour | select(is_cap) | {name: "5-hour", cap: ., pct: ($u.fiveHour | pct)} | usage_rule),
      ($c.weekly | select(is_cap) | {name: "7-day", cap: ., pct: ($u.sevenDay | pct)} | usage_rule),
      (.loginExpiresAt
       | select(type == "string" and test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]+)?Z$"))
       | (sub("\\.[0-9]+Z$"; "Z") <= $now) as $ended
       | {trip: $ended, what: (if $ended then "sign-in ended \(.)" else "sign-in ends \(.)" end)})
    ] as $rules
  | [$rules[] | select(.trip == true)] as $trips
  | [$n, .active == true, .disabled == true, any($trips[]; .fable == true), $trips != [],
     all($rules[]; .trip != null),
     (if $trips == [] then $rules else $trips end | map(.what) | join(", "))]
  | map(tostring) | join(" ")'

# Sets caps to caps.json for this pass: {} when the file is missing or empty, and also {} (with a
# log line) when it cannot be read or is not one JSON object.
load_caps() {
  caps='{}'
  [ -s "$caps_file" ] || return 0
  if ! caps=$(jq -c -s 'if length == 0 then {}
      elif length == 1 and (.[0] | type) == "object" then .[0] else error("not one object") end' \
      "$caps_file" 2>/dev/null); then
    caps='{}'
    log "caps.json ignored this pass: unreadable or not a JSON object"
    return 0
  fi
  printf '%s\n' "$caps" | jq -r "$caps_problems" | while IFS= read -r line; do log "$line"; done
}

# Whether a Fable chat runs: FABLE_RUNNING when set, else a FEMME chat on Fable or a claude process
# started on it.
fable_running() {
  # switched off in the app's accounts panel (femmed writes the file)
  [ -e "$state/fable-hold-off" ] && return 1
  case ${FABLE_RUNNING:-} in
    1) return 0 ;;
    0) return 1 ;;
  esac
  femmed chats </dev/null 2>/dev/null | grep -q '\[claude-fable' && return 0
  pgrep -f -- '--model[= ](claude-)?fable' >/dev/null 2>&1
}

is_held() { grep -qFx -- "$1" "$held" 2>/dev/null; }
unhold() { grep -vFx -- "$1" "$held" > "$held.new" 2>/dev/null; mv -f "$held.new" "$held"; }

hold() {  # account, what tripped
  if cswap disable "$1" </dev/null >/dev/null; then
    is_held "$1" || echo "$1" >> "$held"
    log "account $1 held: $2"
  else
    log "account $1: cswap disable failed ($2)"
  fi
}

release() {  # account, its rules now
  if cswap enable "$1" </dev/null >/dev/null; then
    unhold "$1"
    log "account $1 back: $2"
  else
    log "account $1: cswap enable failed"
  fi
}

# jq over `cswap list --json`: why the hold on account $n is over, or nothing while it stands. $ours is
# "1" when this loop disabled the account. For its first minute a hold may be ahead of the switch.
# shellcheck disable=SC2016
hold_over_jq='
  def full: type == "object" and (.pct | type) == "number" and .pct >= 99;
  (.accounts | map(select(.number == $n)) | first) as $a
  | if $a == null then "the account was removed"
    elif ($a.loginExpiresAt | type) == "string"
      and ($a.loginExpiresAt | sub("\\.[0-9]+Z$"; "Z")) <= $now then "its sign-in ended"
    elif ($a.usage.fiveHour? | full) then "its 5-hour limit is reached"
    elif ($a.usage.sevenDay? | full) then "its weekly limit is reached"
    elif $a.disabled == true and $ours != "1" then "the account was disabled"
    elif $a.active != true and $age >= 60 then "the box is on another account"
    else empty end'

# Sets pick to the account the user holds, or to nothing; ends the hold when it is over, and then
# sets ended to its account.
load_hold() {
  pick='' ended=''
  [ -s "$hold_file" ] || return 0
  hold_was=$(cat "$hold_file")
  at=$(date +%s)
  # shellcheck disable=SC2016
  if ! read -r n since until <<HOLD
$(printf '%s' "$hold_was" | jq -r '[.account, .since, .until] | select(all(type == "number")) | map(floor | tostring) | join(" ")' 2>/dev/null)
HOLD
  then n=''; fi
  if [ -z "$n" ]; then
    log "claude-hold.json ignored: not an account and its times"
    return 0
  fi
  [ "$until" -gt "$at" ] || { log "account $n: the user's hold is over"; rm -f "$hold_file"; return 0; }
  ours=0; is_held "$n" && ours=1
  why=$(printf '%s\n' "$list" | jq -r --argjson n "$n" --arg ours "$ours" --argjson age "$((at - since))" \
    --arg now "$(date -u +%FT%TZ)" "$hold_over_jq" 2>/dev/null) || why=''
  if [ -z "$why" ]; then pick=$n; return 0; fi
  # the user may have picked again since: that hold is not ours to end
  [ "$(cat "$hold_file" 2>/dev/null)" = "$hold_was" ] || return 0
  jq -n --argjson account "$n" --argjson at "$at" --arg why "$why" '{account: $account, at: $at, why: $why}' \
    > "$state/claude-hold-ended.json.tmp" && mv -f "$state/claude-hold-ended.json.tmp" "$state/claude-hold-ended.json"
  rm -f "$hold_file"
  ended=$n
  log "account $n: the user's hold ended early: $why"
}

pass() {
  if ! list=$(cswap list --json </dev/null 2>/dev/null); then
    log "cswap list --json failed: nothing changed this pass"
    return 0
  fi
  load_caps
  load_hold
  fable=0
  fable_running && fable=1
  if ! rows=$(printf '%s\n' "$list" \
      | jq -r --argjson caps "$caps" --arg fable "$fable" --arg fable_cap "$FABLE_CAP" \
        --arg now "$(date -u +%FT%TZ)" "$rows_jq" 2>/dev/null); then
    log "cswap list --json gave no account list: nothing changed this pass"
    return 0
  fi
  move='' fable_move=''
  while read -r n active disabled fable_trip trip known what; do
    [ -n "$n" ] || continue
    if [ "$n" = "$pick" ]; then
      if [ "$disabled" = true ] && is_held "$n"; then release "$n" "the user switched to it"; fi
      continue
    fi
    # a hold that just ended: off the account at once, whatever its caps say
    [ "$n" != "$ended" ] || [ "$active" != true ] || move=$n
    if [ "$trip" = true ]; then
      if [ "$active" = true ]; then
        move=$n
        [ "$fable_trip" = true ] && fable_move=1
      fi
      [ "$disabled" = true ] || hold "$n" "$what"
    elif [ "$disabled" = true ]; then
      # Back only when every rule is known and clear, and only if this loop held it.
      if [ "$known" = true ] && is_held "$n"; then release "$n" "$what"; fi
    elif is_held "$n"; then
      # Enabled again by hand: no longer ours, so a later hand disable is never undone here.
      unhold "$n"
      log "account $n was enabled by hand: no longer held here"
    fi
  done <<ROWS
$rows
ROWS
  [ -n "$move" ] || return 0
  if [ -n "$fable_move" ]; then
    log "moving off account $move: $(cswap switch --strategy best --model Fable </dev/null 2>&1 | tail -n 1)"
  else
    log "moving off account $move: $(cswap switch --strategy best </dev/null 2>&1 | tail -n 1)"
  fi
}

while :; do
  pass
  [ "${FABLE_CAP_ONCE:-}" = 1 ] && exit 0
  sleep "$interval"
done
