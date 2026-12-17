#!/bin/sh
# Tests femme_block, the function server/bootstrap.sh keeps the agents' notes with (a block between
# two marker lines in a harness's instructions file), in a temp folder: no real home is touched.
#   sh server/test/rules.sh
set -u
boot=$(cd "$(dirname "$0")/.." && pwd)/bootstrap.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/rules-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
trap 'exit 1' HUP INT TERM
fn=$(sed -n '/^femme_block() {$/,/^}$/p' "$boot")
[ -n "$fn" ] || { echo "FAIL femme_block not found in $boot"; exit 1; }
eval "$fn"

fails=0
check() { # name, want, got
  if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: want [$2] got [$3]"; fails=$((fails + 1)); fi
}
S='<!-- femme start -->' E='<!-- femme end -->'
printf 'note one\nnote two\n' > "$T/note.md"
block="$S
note one
note two
$E"

f=$T/home/.agent/AGENTS.md
femme_block "$f" "$S" "$E" "$T/note.md"
check "a missing file and folder are made, holding the block" "$block" "$(cat "$f")"

f=$T/codex.md
printf '# API keys\nkeep me\n<!-- rtk start -->\nrtk rule\n<!-- rtk end -->\n<!-- femme pc start -->\npc note\n<!-- femme pc end -->\n' > "$f"
before=$(cat "$f")
femme_block "$f" "$S" "$E" "$T/note.md"
check "a file without the block keeps all it had and gets the block at the end" "$before
$block" "$(cat "$f")"
cp "$f" "$T/first"
femme_block "$f" "$S" "$E" "$T/note.md"
cmp -s "$f" "$T/first"; check "a second run changes no byte" 0 $?

printf 'pc note\n' > "$T/pc.md"
femme_block "$f" '<!-- femme pc start -->' '<!-- femme pc end -->' "$T/pc.md"
femme_block "$f" "$S" "$E" "$T/note.md"
cmp -s "$f" "$T/first"; check "two blocks in one file, each kept in turn, change no byte" 0 $?

printf 'new text\n' > "$T/note2.md"
printf 'after\n' >> "$f"
femme_block "$f" "$S" "$E" "$T/note2.md"
check "a new text replaces only its own block, in place" "$before
$S
new text
$E
after" "$(cat "$f")"

f=$T/nonl.md
printf 'last line without newline' > "$f"
femme_block "$f" "$S" "$E" "$T/note.md"
check "a last line without its newline gets one, then the block" "last line without newline
$block" "$(cat "$f")"
cp "$f" "$T/nonl1"
femme_block "$f" "$S" "$E" "$T/note.md"
cmp -s "$f" "$T/nonl1"; check "and a second run changes no byte" 0 $?

f=$T/broken.md
printf 'top\n%s\nhalf a block\n' "$S" > "$f"
femme_block "$f" "$S" "$E" "$T/note.md"
check "a start marker without its end is kept, and the block is added" "top
$S
half a block
$block" "$(cat "$f")"

printf 'x\n' > "$T/real.md"; chmod 640 "$T/real.md"; ln -s real.md "$T/link.md"
femme_block "$T/link.md" "$S" "$E" "$T/note.md"
check "a symlink stays a symlink" yes "$([ -L "$T/link.md" ] && echo yes)"
check "the file keeps its mode" 640 "$(stat -c %a "$T/real.md")"
check "the text lands in the file it points at" "x
$block" "$(cat "$T/real.md")"

f=$T/keep.md
printf 'keep\n' > "$f"
femme_block "$f" "$S" "$E" "$T/missing.md"; check "a missing note fails" 1 $?
check "and leaves the file as it was" keep "$(cat "$f")"
check "no temp file is left" "" "$(find "$T" -name '*.femme-new')"

echo "$fails failed"
[ "$fails" -eq 0 ]
