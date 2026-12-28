#!/usr/bin/env bash
# Runs on the VPS from femme-deploy.timer. When main moves on GitHub (a PR merged), check it out
# here and rerun bootstrap.sh, which rebuilds the board and restarts the services. The result
# shows on the board until you close it.
set -uo pipefail
cd "$(dirname "$0")/.."  # the checkout root: .env and every path below are relative to it
# Braces: bash reads the whole block before running it, so the reset below can rewrite this file.
{
  state=${FEMME_STATE:-$HOME/.local/state/femme}
  mkdir -p "$state"
  report() {  # ok(true/false/null) message
    jq -nc --argjson ok "$1" --arg m "$2" '{ok:$ok, message:$m, at:now}' > "$state/deploy.tmp" && mv "$state/deploy.tmp" "$state/deploy.json"
  }
  # What the deploy waited for, from its own cgroup: seconds in which something of it stood waiting for
  # the CPU, memory or the disk, beside the CPU time it used. A slow one names its cause by this line.
  waited() {  # seconds at the lock
    local g=/sys/fs/cgroup$(sed -n 's/^0:://p' /proc/self/cgroup) k out=
    for k in cpu memory io; do
      out+=", $k $(awk '/^some/ {sub("total=", "", $5); printf "%d", $5 / 1000000}' "$g/$k.pressure") s"
    done
    echo "deploy took $SECONDS s: waited for the lock $1 s$out; used the CPU $(awk '/^usage_usec/ {printf "%d", $2 / 1000000}' "$g/cpu.stat") s; swapped $(($(cat "$g/memory.swap.peak") / 1048576)) MB at most"
  }
  git fetch -q origin main || exit 0  # offline: next tick tries again
  new=$(git rev-parse origin/main)
  [ -s "$state/deployed" ] || git rev-parse HEAD > "$state/deployed"  # first run: what sync.sh put here is live
  [ "$new" = "$(cat "$state/deployed")" ] && exit 0
  echo "$new" > "$state/deployed"  # before deploying: a broken commit is tried once, not every tick
  git reset -q --hard "$new"
  what=$(git log -1 --format='%h %s')
  report null "deploying $what"
  # the hourly sweep keeps off the build while this is held (server/sweep.sh); it is waited for, but
  # never so long that it stops a deploy. Not handed on: what bootstrap.sh starts would keep it.
  exec 9>>"$state/deploy-build.lock"
  SECONDS=0
  flock -w 300 9 || echo "deploy-build.lock is still taken: building without it"
  at_lock=$SECONDS
  if out=$(HERDR_VERSION=$(herdr --version 2>/dev/null | cut -d' ' -f2) ./server/bootstrap.sh 2>&1 9>&-); then
    report true "deployed $what"
  else
    report false "$what failed to deploy (full log: journalctl --user -u femme-deploy)
$(tail -n 5 <<<"$out")"
  fi
  echo "$out"
  (waited "$at_lock") 2>/dev/null || true  # a box without cgroup v2 prints nothing
  exit
}
