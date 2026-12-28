#!/usr/bin/env bash
# Tests server/box-health.sh with backup-check.sh and tell-desk.sh, in a throwaway home where every
# command that reaches out or cleans up is a fake: no AWS, no GitHub, no chat, nothing deleted or killed.
#   bash server/test/box-health.sh
set -u
src=$(cd "$(dirname "$0")/.." && pwd)/box-health.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/box-health-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
export T HOME="$T" FEMME_STATE="$T/state"
b=$T/.local/bin  # box-health.sh puts it before /usr/bin
mkdir -p "$b" "$T/state"
fake() { printf '#!/bin/bash\n%s\n' "$2" >"$b/$1"; chmod +x "$b/$1"; }
fake id 'echo 99999999'  # so no real /tmp/claude-<uid> is looked at
for c in docker sudo; do fake $c 'exit 1'; done
for c in cargo journalctl logger ps; do fake $c ':'; done
fake df 'case "$*" in *used*) echo "1G 50%" ;; *) cat "$T/pct" ;; esac'
fake findmnt 'echo /dev/nvme9n1p1'
fake lsblk 'case "$*" in *PKNAME*) echo nvme9n1 ;; *) echo vol0123 ;; esac'
fake curl 'case "$*" in *token) echo tok ;; *) echo xx-test-1 ;; esac'
fake gh 'case "$1 $2" in "issue create") printf "%s\n" "$*" >>"$T/issues" ;; esac'
fake aws '[ ! -e "$T/away" ] || exit 255
case "$*" in *get-lifecycle-policies*) cat "$T/policies" ;; *get-lifecycle-policy*) cat "$T/policy" ;; *Values=vol-0123*) cat "$T/snaps" ;; *) exit 2 ;; esac'
fake femmed 'case $1 in
  org) cat "$T/org" ;;
  send) [ ! -e "$T/mute" ] || exit 1; printf "%s\n" "$2 $3" >>"$T/sent" ;; esac'
printf 'other (Other): x\n  One: zzz999 "Other", idle\ndesk (Desk): mail: and more\n  Neon: abc123 "Desk", idle\n    def456 "a worker"\nlast (Last): y\n  Two: yyy888 "Last", idle\n' >"$T/org"

failed=0
check() { if [ "$2" = "$3" ]; then echo "ok - $1"; else echo "not ok - $1: '$2', not '$3'"; failed=1; fi; }
sent() { if [ -e "$T/sent" ]; then wc -l <"$T/sent"; else echo 0; fi; }
last() { tail -n 1 "$T/sent" 2>/dev/null; }
has() { case $1 in *"$2"*) echo yes ;; *) echo no ;; esac; }
policy() { printf '{"Policy":{"State":"%s","StatusMessage":"SECRET-REASON","DateModified":"%s"}}' "$1" "$(date -Is -d "$2")" >"$T/policy"; }
snap() { printf '{"Snapshots":[{"StartTime":"%s"},{"StartTime":"%s"}]}' "$(date -Is -d '9 days ago')" "$(date -Is -d "$1")" >"$T/snaps"; }
none() { echo '{"Snapshots":[]}' >"$T/snaps"; }
run() { "$src" >"$T/out" 2>&1; line=$(grep '^backup ' "$T/out"); }

echo ' 50%' >"$T/pct"
echo '{"Policies":[{"PolicyId":"p-0","Description":"another"},{"PolicyId":"p-1","Description":"femme nightly"}]}' >"$T/policies"
policy ENABLED '30 days ago'; snap '30 hours ago'
run; check "a fresh copy is fine" "$line" "backup ok: the newest nightly copy is 30 h old"
check "nothing told" "$(sent)" 0

snap '40 hours ago'; run
check "an old copy is a fault" "$line" "backup fault: the newest completed nightly copy is 40 h old (over 36 h)"
check "told to the chat on the seat desk" "$(last | cut -d' ' -f1)" abc123
run; check "told once" "$(sent)" 1
check "never as the user's own words" "$(last | grep -c '^abc123 (FEMME: .* Tell the user; change nothing yourself\.)$')" 1
touch "$T/away"; run
check "AWS away is no fault" "$line" "backup skipped: AWS did not answer (policies)"
check "AWS away is not 'works again'" "$(sent)" 1
rm "$T/away"; run; check "still the same fault after it: silent" "$(sent)" 1
snap '1 hour ago'; run
check "works again: told" "$(has "$(last)" 'works again')" yes
run; check "works again: once" "$(sent)" 2

echo '<html>' >"$T/snaps"; run; check "an unreadable answer is no fault" "$(has "$line" skipped)" yes
none; run; check "no copy at all is a fault" "$line" "backup fault: there is no completed nightly copy at all"
n=$(sent); policy ENABLED '2 hours ago'; run; check "a mended policy without a copy is not 'works again'" "$(sent)" "$n"
echo '{"Policy":{"State":"ENABLED"}}' >"$T/policy"; run; check "a policy without a date is unknown" "$line" "backup skipped: unreadable date (policy)"
policy ENABLED '2 hours ago'; run; check "a policy set up just now: not due yet" "$line" "backup waiting: the first nightly copy is not due yet"
echo '{"Policies":[]}' >"$T/policies"; run; check "a box without the policy is left alone" "$line" "backup skipped: no nightly snapshot policy"
snap '40 hours ago'; run; check "a deleted policy shows by its old copies" "$(has "$line" fault)" yes
echo '{"Policies":[{"PolicyId":"p-1","Description":"femme nightly"}]}' >"$T/policies"
snap '1 hour ago'; policy ENABLED '30 days ago'; run

n=$(sent); touch "$T/away"; for _ in $(seq 70); do date -Is; done >"$T/state/backup-skips"
run; check "71 looks without an answer: silent" "$(sent)" "$n"
run; check "72, three days: told" "$(sent) $(has "$(last)" 'Nobody knows')" "$((n + 1)) yes"
run; check "told once, and no fault" "$(sent) $(grep -c 'PROBLEM: backup' "$T/out")" "$((n + 1)) 0"
rm "$T/away"; run; check "an answer again: told" "$(sent) $(has "$(last)" 'looked at again')" "$((n + 2)) yes"
touch "$T/away"; run; rm "$T/away"; run; check "the count starts anew" "$(sent) $(wc -l <"$T/state/backup-skips")" "$((n + 2)) 0"
rm "$T/state/backup-skips"; touch "$T/away"; run; rm "$T/away"
check "a box that never had an answer counts nothing" "$([ -e "$T/state/backup-skips" ] && echo counted)" ""

rm -f "$T/issues"; n=$(sent); policy ERROR '30 days ago'
touch "$T/mute"; run; check "a message that fails is not counted" "$(sent)" "$n"
rm "$T/mute"; run; check "it is sent the next hour" "$(sent)" $((n + 1))
check "Desk gets AWS's reason" "$(has "$(last)" SECRET-REASON)" yes
check "the public issue has its title" "$(has "$(cat "$T/issues")" 'box: nightly backup')" yes
check "the public issue has not the reason" "$(has "$(cat "$T/issues")" SECRET-REASON)" no
check "nor has the state file" "$(has "$(cat "$T/state/box-health.json")" SECRET-REASON)" no
policy ENABLED '30 days ago'; run
n=$(sent)
echo ' 86%' >"$T/pct"; run; check "disk over 85 %: told" "$(sent) $(has "$(last)" 'disk is at 86 %')" "$((n + 1)) yes"
echo ' 97%' >"$T/pct"; run; check "disk: told once" "$(sent)" $((n + 1))
echo ' 83%' >"$T/pct"; run; echo ' 87%' >"$T/pct"; run; check "disk back and forth around 85 %: silent" "$(sent)" $((n + 1))
echo ' 80%' >"$T/pct"; run; check "disk at 80 %: over, told" "$(sent) $(has "$(last)" 'fine again')" "$((n + 2)) yes"
run; check "disk is over: once" "$(sent)" $((n + 2))
echo 'desk (Desk): x' >"$T/org"; snap '40 hours ago'; n=$(sent); run
check "nobody on the seat: not told, the check goes on" "$(sent) $(has "$(cat "$T/state/box-health.json")" 'backup: ')" "$n yes"
exit $failed
