#!/usr/bin/env bash
# usage: addon-install.sh <browser/meet of a released commit> [folder]
# Puts the browser add-on where Chromium loads it from (docs/meetings.md). Only a release writes that
# folder (femme-desktop-update.sh). The new version is written beside it with `released.json`, its version
# and the checksum of every file, and swapped in whole. The folder only ever goes to a higher version,
# because Chromium loads whatever is there at its next start: taking a release back needs a new number.
set -euo pipefail
from=$1 to=${2:-${XDG_DATA_HOME:-$HOME/.local/share}/femme/addon}
# Chromium's "Load unpacked" window shows no hidden folders, so there is one to click: Documents/FEMME-addon.
# Chromium follows it once, when it loads the add-on. Anything else of that name, a link too, is left alone.
link() {
  local docs at
  docs=$(xdg-user-dir DOCUMENTS 2>/dev/null) || docs=
  # without a folder of its own it answers with the home folder
  [ -n "$docs" ] && [ "${docs%/}" != "${HOME%/}" ] || docs=$HOME/Documents
  at=$docs/FEMME-addon
  if [ -L "$at" ] && [ "$(readlink "$at")" = "$to" ]; then
    :
  elif [ -L "$at" ] || [ -e "$at" ]; then
    echo "addon-install: $at is something else, it stays" >&2
  else
    mkdir -p "$docs" && ln -s "$to" "$at" || echo "addon-install: no link at $at" >&2
  fi
}
new=$to.new old=$to.old
# a run that was cut off between the two moves below
[ -d "$to" ] || [ ! -d "$old" ] || mv -T "$old" "$to"
rm -rf "$new" "$old"
mkdir -p "$new"
cp "$from"/*.js "$from/manifest.json" "$new/"
python3 - "$new" "$to" <<'P' || { rc=$?; rm -rf "$new"; [ $rc = 3 ] || exit $rc; [ $# -gt 1 ] || link; exit 0; }
import hashlib, json, os, re, sys

new, to = sys.argv[1:]
read = lambda d, f: open(os.path.join(d, f), "rb").read()
sums = lambda d, fs: {f: hashlib.sha256(read(d, f)).hexdigest() for f in sorted(fs)}
m = json.loads(read(new, "manifest.json"))
named = [m["background"]["service_worker"]] + [f for c in m["content_scripts"] for f in c["js"]]
named += re.findall(r'importScripts\("([^"]+)"\)', read(new, m["background"]["service_worker"]).decode())
gone = [f for f in named if not os.path.exists(os.path.join(new, f)) or not read(new, f)]
if gone:
    sys.exit(f"addon-install: missing or empty: {gone}")
here = {"version": m["version"], "files": sums(new, os.listdir(new))}
number = lambda v: ([int(n) for n in v.split(".")] + [0] * 4)[:4]


def there(file):
    """What `file` says of the add-on that is there, if it can be read and names a version."""
    try:
        said = json.loads(read(to, file))
        number(said["version"])
        return said
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return None


mine = here["version"]
manifest, listed = there("manifest.json"), there("released.json")
said = [d["version"] for d in (manifest, listed) if d]
if said:
    was = max(said, key=number)
    if number(mine) < number(was):
        sys.exit(f"addon-install: {mine} is below {was}, which stays")
    if number(mine) == number(was):
        # the same again, or a damaged one repaired: only with the very files that were released as it
        if not listed or number(listed["version"]) != number(was) or listed.get("files") != here["files"]:
            sys.exit(f"addon-install: {was} is there and its list does not name these files: it needs a new number")
        try:
            if sums(to, here["files"]) == here["files"]:
                sys.exit(3)  # nothing new
        except OSError:
            pass  # a file is gone: repair
elif os.path.isdir(to) and os.listdir(to):
    sys.exit(f"addon-install: {to} does not say which version it is: look at it, then remove it")
json.dump(here, open(os.path.join(new, "released.json"), "w"), indent=1)
P
# one step where mv can; else the folder is away for a moment, which the add-on takes for "nothing new"
if [ -d "$to" ] && mv --exchange -T "$new" "$to" 2>/dev/null; then
  rm -rf "$new"
else
  [ ! -d "$to" ] || mv -T "$to" "$old"
  mv -T "$new" "$to"
  rm -rf "$old"
fi
[ $# -gt 1 ] || link
