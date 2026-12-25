#!/bin/sh
# Tests laptop/addon-install.sh in a temp folder: a release, the same again, a half-written one, an
# older one, a changed one without a new number, and what an interrupted run leaves.   sh laptop/test/addon-install.sh
set -u
root=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/addon-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
fails=0
check() { # name, want, got
  if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: want [$2] got [$3]"; fails=$((fails + 1)); fi
}
put() { bash "$root/laptop/addon-install.sh" "$1" "$T/addon" 2>/dev/null && echo done || echo refused; }
has() { sed -n 's/.*"version": "\(.*\)".*/\1/p' "$T/addon/manifest.json"; }
release() { cp -r "$root/browser/meet" "$T/$1" && sed -i "s/\"version\": .*/\"version\": \"$1\",/" "$T/$1/manifest.json"; }
release 0.9.0; release 0.10.0; release 0.11.0; release 0.12.0; release 0.13.0

check "the first release" "done 0.9.0" "$(put "$T/0.9.0") $(has)"
check "has its list" "\"version\": \"0.9.0\"," "$(sed -n 's/^ \("version.*\)/\1/p' "$T/addon/released.json")"
check "has no tests in it" 0 "$(find "$T/addon" -name '*test*' | wc -l)"
was=$(stat -c %i "$T/addon")
check "the same again touches nothing" "done $was" "$(put "$T/0.9.0") $(stat -c %i "$T/addon")"
check "0.10 is above 0.9" "done 0.10.0" "$(put "$T/0.10.0") $(has)"
check "an older one" "refused 0.10.0" "$(put "$T/0.9.0") $(has)"
cp -r "$T/0.10.0" "$T/changed"; echo "// changed" >> "$T/changed/hook.js"
check "changed, with the same number" "refused 0" "$(put "$T/changed") $(grep -c '// changed' "$T/addon/hook.js")"
echo cut > "$T/addon/hook.js"
check "damaged, a changed one comes" "refused cut" "$(put "$T/changed") $(cat "$T/addon/hook.js")"
check "damaged, the same one comes" "done 0" "$(put "$T/0.10.0") $(grep -cx cut "$T/addon/hook.js")"
L=$T/addon/released.json M=$T/addon/manifest.json; cp "$L" "$T/list"; cp "$M" "$T/mani"
rm "$T/addon/relay.js"
check "a file is gone, an older one comes" "refused 0.10.0" "$(put "$T/0.9.0") $(has)"
check "a file is gone, the same one comes" "done yes" "$(put "$T/0.10.0") $([ -f "$T/addon/relay.js" ] && echo yes)"
rm "$L"
check "the list is gone, an older one comes" "refused 0.10.0" "$(put "$T/0.9.0") $(has)"
check "the list is gone, the same one comes" "refused no" "$(put "$T/0.10.0") $([ -f "$L" ] && echo yes || echo no)"
echo '{"version": "0.1' > "$L"
check "half a list, an older one comes" "refused 0.10.0" "$(put "$T/0.9.0") $(has)"
echo '[]' > "$L"
check "a list that is none" "refused 0.10.0" "$(put "$T/0.9.0") $(has)"
cp "$T/list" "$L"; rm "$M"
check "the manifest is gone, an older one comes" "refused" "$(put "$T/0.9.0")"
check "the manifest is gone, the same one comes" "done 0.10.0" "$(put "$T/0.10.0") $(has)"
cp "$T/0.9.0/manifest.json" "$M"
check "an older manifest beside the list" "refused" "$(put "$T/0.9.0")"
rm "$M" "$L"
check "nothing tells the version" "refused" "$(put "$T/0.13.0")"
cp "$T/list" "$L"; cp "$T/mani" "$M"
rm "$T/0.11.0/call.js"
check "one without a file its manifest names" "refused 0.10.0" "$(put "$T/0.11.0") $(has)"
rm "$T/0.12.0/update.js"
check "one without a file its worker loads" "refused 0.10.0" "$(put "$T/0.12.0") $(has)"
head -c 200 "$T/0.12.0/manifest.json" > "$T/m" && mv "$T/m" "$T/0.12.0/manifest.json"
check "one with half a manifest" "refused 0.10.0" "$(put "$T/0.12.0") $(has)"
mkdir -p "$T/addon.new" && echo left > "$T/addon.new/hook.js"
check "after a run cut off while writing" "done 0.13.0" "$(put "$T/0.13.0") $(has)"
mv "$T/addon" "$T/addon.old"
check "after a run cut off while swapping" "refused 0.13.0" "$(put "$T/0.9.0") $(has)"
check "nothing is left beside it" 0 "$(find "$T" -maxdepth 1 -name 'addon.*' | wc -l)"
[ "$fails" = 0 ] || exit 1
