#!/bin/sh
# Tests that laptop/femme-desktop-update.sh brings the add-on and the app each on its own, with a made-up
# checkout, home, box and cargo in a temp folder.   sh laptop/test/desktop-update.sh
set -u
root=$(cd "$(dirname "$0")/../.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/update-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
fails=0
check() { # name, want, got
  if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: want [$2] got [$3]"; fails=$((fails + 1)); fi
}
R=$T/repo H=$T/home
mkdir -p "$R/laptop" "$R/browser" "$R/assets" "$R/desktop" "$H/.cargo/bin" "$T/bin"
cp -r "$root/browser/meet" "$R/browser/"; cp "$root/laptop/femme-desktop-update.sh" "$R/laptop/"
echo x > "$R/assets/logo.svg"; echo x > "$R/desktop/Cargo.toml"; echo HOST=box > "$R/.env"
printf '#!/bin/sh\ncat %s/deployed\n' "$T" > "$T/bin/ssh"
printf '#!/bin/sh\n' > "$T/bin/notify-send"
cat > "$H/.cargo/bin/cargo" <<C
#!/bin/sh
echo run >> $T/builds
[ ! -f $T/no-build ] || exit 1
cd $R/desktop && mkdir -p target/quick target-femmed/release
for f in target/quick/femme-desktop target-femmed/release/femmed target-femmed/release/femme-holder; do cp /bin/true \$f; done
C
chmod +x "$T/bin/"* "$H/.cargo/bin/cargo"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
g() { git -C "$R" "$@"; }
release() { g add -A browser laptop assets desktop/Cargo.toml && g commit -qm "$1" && g rev-parse HEAD > "$T/deployed"; }
version() { sed -i "s/\"version\": .*/\"version\": \"$1\",/" "$R/browser/meet/manifest.json"; }
tick() { : > "$T/builds"; env -i HOME="$H" PATH="$T/bin:$PATH" TMPDIR="$T" bash "$R/laptop/femme-desktop-update.sh" > "$T/out" 2>&1; }
at() { [ "$(cat "$H/.local/state/femme/$1-commit" 2>/dev/null)" = "$(cat "$T/deployed")" ] && echo new || echo old; }
state() { echo "app $(at desktop) add-on $(at addon) $(sed -n 's/.*"version": "\(.*\)".*/\1/p' "$H/.local/share/femme/addon/manifest.json" 2>/dev/null) builds $(wc -l < "$T/builds")"; }

g init -q; version 0.9.0; release "before the installer"; tick
check "a commit from before the installer" "app new add-on old  builds 2" "$(state)"
cp "$root/laptop/addon-install.sh" "$R/laptop/"; release first; : > "$T/no-build"; tick
check "the app does not build: the add-on comes all the same" "app old add-on new 0.9.0 builds 1" "$(state)"
L=$H/Documents/FEMME-addon
check "a folder to click leads to it" "0.9.0" "$(sed -n 's/.*"version": "\(.*\)".*/\1/p' "$L/manifest.json")"
rm "$T/no-build"; tick
check "then the app does" "app new add-on new 0.9.0 builds 2" "$(state)"
tick; check "nothing new: nothing is done" "app new add-on new 0.9.0 builds 0" "$(state)"
version 0.10.0; mv "$R/browser/meet/call.js" "$T/"; release broken; tick
check "a broken add-on does not hold up the app" "app new add-on old 0.9.0 builds 2" "$(state)"
tick; check "and is tried again, without a build" "app new add-on old 0.9.0 builds 0 1" "$(state) $(grep -c 'add-on stays' "$T/out")"
mv "$T/call.js" "$R/browser/meet/"; release repaired; tick
check "the next release repairs it" "app new add-on new 0.10.0 builds 2" "$(state)"
check "and the folder to click leads to the new one" "0.10.0" "$(sed -n 's/.*"version": "\(.*\)".*/\1/p' "$L/manifest.json")"
rm "$L"; mkdir "$L"; echo mine > "$L/note"; version 0.10.1; release "with a folder in the way"; tick
check "a folder of the user's by that name stays" "app new add-on new 0.10.1 builds 2 mine" "$(state) $(cat "$L/note")"
rm -r "$L"; ln -s "$T/elsewhere" "$L"; version 0.10.2; release "with a link in the way"; tick
check "nor is a link of the user's changed, even one to nowhere" "app new add-on new 0.10.2 builds 2 $T/elsewhere 1" "$(state) $(readlink "$L") $(grep -c 'something else' "$T/out")"
echo "// unfinished" >> "$R/browser/meet/hook.js"; version 0.11.0; tick
check "what is only in the checkout stays out" "app new add-on new 0.10.2 builds 0" "$(state)"
[ "$fails" = 0 ] || exit 1
