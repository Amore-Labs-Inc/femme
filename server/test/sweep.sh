#!/bin/sh
# Tests server/sweep.sh in a throwaway home with a fake cargo that notes its call and tries the locks.
#   sh server/test/sweep.sh
set -u
src=$(cd "$(dirname "$0")/.." && pwd)/sweep.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/sweep-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/femme-work" "$T/femme" "$T/state"
build=$T/femme-work/.build-lock deploy=$T/state/deploy-build.lock
printf '#!/bin/sh\necho "$*" >> "%s/calls"\nfor l in "%s" "%s"; do flock -n "$l" true && echo free >> "%s/free"; done\necho total\n' \
  "$T" "$build" "$deploy" "$T" > "$T/bin/cargo"
printf '#!/bin/sh\n' > "$T/bin/cargo-sweep"
chmod +x "$T/bin/cargo" "$T/bin/cargo-sweep"
export HOME="$T" FEMME_STATE="$T/state" PATH="$T/bin:$PATH"
failed=0
check() { if [ "$2" = "$3" ]; then echo "ok - $1"; else echo "not ok - $1: '$2', not '$3'"; failed=1; fi; }
calls() { if [ -e "$T/calls" ]; then wc -l < "$T/calls" | tr -d ' '; else echo 0; fi; }
check "a build runs: one line" "$(flock "$build" "$src")" "sweep skipped: a build is running"
check "a deploy builds: one line" "$(flock "$deploy" "$src")" "sweep skipped: a deploy is building"
check "nothing swept in either" "$(calls)" 0
"$src" > "$T/out"; check "it ends well" $? 0
check "both folders that are there are swept" "$(calls)" 2
check "no build or deploy can start under it" "$([ -e "$T/free" ] && echo free)" ""
check "the locks are free after it" "$(flock -n "$build" flock -n "$deploy" echo yes)" yes
rm -r "$T/femme-work"
"$src" > "$T/out"; check "a box without ~/femme-work is swept too" "$(calls)" 3
exit $failed
