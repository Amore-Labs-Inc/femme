#!/usr/bin/env bash
# Sweeps cargo build output older than $days (14) days (server/box-health.sh, hourly). A sweep also takes
# files of a build that is running, which then stops half way, so it holds two locks while it
# deletes and leaves out this hour when one is taken:
#   ~/femme-work/.build-lock                 the sessions' builds: flock ~/femme-work/.build-lock cargo ...
#   ~/.local/state/femme/deploy-build.lock   server/deploy.sh, while it builds in ~/femme
set -eu
command -v cargo-sweep >/dev/null || exit 0
state=${FEMME_STATE:-$HOME/.local/state/femme}
mkdir -p "$state"
if [ -d "$HOME/femme-work" ]; then
  exec 8>>"$HOME/femme-work/.build-lock"
  flock -n 8 || { echo "sweep skipped: a build is running"; exit 0; }
fi
exec 9>>"$state/deploy-build.lock"
flock -n 9 || { echo "sweep skipped: a deploy is building"; exit 0; }
for d in "$HOME/femme-work" "$HOME/Documents/Web_Apps/femme" "$HOME/femme"; do
  [ -d "$d" ] || continue
  # quiet: it lists every project it walks; its last line is the total
  cargo sweep --time "${days:-14}" -r "$d" 2>&1 | tail -n1 | sed "s|^|sweep $d: |" || echo "sweep $d failed"
done
