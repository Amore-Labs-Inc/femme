# Troubleshooting

Start with `./doctor.sh`: it checks the laptop, the server, the services, the sign-ins and the board, and prints the fix for each problem. Logs of a service on the server: `ssh <alias> journalctl --user -u <service> -n 50` (services: `herdr-server`, `herdr-notify`, `femme-board`, `femme-worker`, `femme-cswap`, `femme-fable-cap`, `femme-deploy`, `femme-box-health`).

## Common errors

| You see | Why | Do |
|---|---|---|
| `doctor.sh`: herdr versions differ | the server runs the laptop's herdr version, and the laptop updated | `./laptop/sync.sh` |
| Claude in a server terminal asks you to log in | the server has no Claude login yet, or it expired | `ssh <alias>`, run `claude`, then `/login` |
| Board card: `could not clone owner/repo` | the server's GitHub CLI is not signed in, or has no access to that repo | `ssh <alias> 'gh auth login && gh auth setup-git'` |
| No sign-in email | no `RESEND_API_KEY`, or `MAIL_FROM` is not a sender your Resend domain allows | the link is in `journalctl --user -u femme-board -n 20` on the server; fix `.env`, then `./laptop/sync.sh` |
| `this link has expired or was already used` | sign-in links work once, for 15 minutes | ask for a new one (one a minute) |
| `femme-board` restarts over and over | `BOARD_EMAIL` or `BOARD_URL` is empty | set both in `.env`, then `./laptop/sync.sh` |
| Public board: no HTTPS, certificate errors | the DNS A record does not point at the server yet, a proxy sits in front, or ports 80/443 are closed | fix the record (DNS only), open the ports, then `./laptop/sync.sh` |
| `laptop not linked` (drop box, `pc`) | the laptop is asleep, or `femme-link` is not running | wake it; `./laptop/laptop-setup.sh` once; on Linux `systemctl --user status femme-link`, on macOS `~/Library/Logs/femme-link.log` |
| `pc: ... is not shared from the laptop` | that folder is not in sync | on the laptop: `sh laptop/sync-dir.sh <folder>` |
| A file shows a conflict, neither side changes | both sides edited it; Mutagen pauses it instead of overwriting | `mutagen sync list`, keep the right copy, delete the other |
| Agents pause with `paused at N% of the 5-hour window` | the worker leaves the rest of the window to you (`CAP` in `.env`) | wait for the reset, raise `CAP`, or turn on account rotation |
| `rsync is too old (macOS ships openrsync)` | macOS's built-in rsync lacks options FEMME uses | `brew install rsync`, open a new terminal, run it again |
| `./install.sh`: `must run Ubuntu 24.04 on x86_64 or arm64` | another OS or release | use Ubuntu 24.04 |

## When a turn takes forever

It is rarely the network. A long silence is, in order of likelihood: the model thinking (`effortLevel: xhigh` thinks for minutes with nothing on screen), an auto-compaction (about 2 minutes, at 310k tokens), a prompt queued behind a running turn (Esc stops the turn first), or a usage cap (the accounts window shows it). Every session writes `~/.claude/debug/<session>.txt` (`bootstrap.sh` sets `DEBUG_SDK=1`), so the next long wait has a timestamped record. What the last hour's requests waited for, by session and time:

```sh
find ~/.claude/debug -name '*.txt' -mmin -60 -exec awk '/API REQUEST|first byte|engine\] turn .* end|autocompact|api_error|[Rr]etry|watchdog/ {
  print substr(FILENAME, length(FILENAME) - 11, 8), substr($0, 12, 8), substr($0, index($0, "] ") + 2, 110) }' {} + | sort -k2
```

A stream with no bytes for 60 s (`CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS`) is retried once, instead of after the default 180 s; the API pings every few seconds while the model thinks, so a minute of silence is a real stall.

## When the box is slow or full

`femme-box-health.timer` runs `server/box-health.sh` every hour: it sweeps cargo build output older than 14 days (`server/sweep.sh`; not while a deploy builds or a session holds `~/femme-work/.build-lock`), Claude's stale `/tmp/claude-<uid>` dirs, Docker build cache and the journal, then checks disk (over 85 %), load (over twice the cores), swap (over 2 GB) and orphaned `femme-desktop`/`Xvfb` processes older than 30 minutes (a demo recording whose parent died; `Xvfb :1` is left alone), which it kills. A problem is logged as a warning (`journalctl --user -u femme-box-health`), written to `~/.local/state/femme/box-health.json` and opened once as a GitHub issue `box: <problem>` labelled `box-health` (the scheduler never works GitHub issues, only the board's). It also looks at the nightly copies of the disk (`server/backup-check.sh`; [aws.md](aws.md), Backups): a fault is a snapshot policy on ERROR, or a newest completed copy older than 36 hours. That fault, and a disk over 85 % (over again at 80 %), is told to the chat on the org's seat `desk` once when it starts and once when it is over, as a note from FEMME that asks Desk to tell the user and change nothing (`server/tell-desk.sh`; what was told is in `~/.local/state/femme/told/`). When AWS does not answer, the journal says `backup skipped: ...` and nobody is told, until 72 looks in a row (3 days) got no answer: then Desk is told once that the backup could not be looked at. Run it now: `systemctl --user start femme-box-health`. `bootstrap.sh` also caps a cargo build at 3 of the 4 cores (`~/.cargo/config.toml`, only when there is none).

**`box: nightly backup`**: `server/backup-check.sh` prints the fault, and AWS's reason under it. "Not authorized to perform sts:AssumeRole" means the policy names a role that does not exist or that Data Lifecycle Manager may not use: compare `aws dlm get-lifecycle-policy --policy-id <id> --query Policy.ExecutionRoleArn` with `aws iam get-role --role-name AWSDataLifecycleManagerDefaultRole --query Role.Arn`, path included, then `aws dlm update-lifecycle-policy --policy-id <id> --execution-role-arn <the role's address> --state ENABLED`.

## When the daemon stood still

A daemon whose tasks do not run for 20 seconds writes one report into its log, before systemd's watchdog restarts it at 60: `journalctl --user -u femmed | grep 'stall:'`. It names no chat, only threads and numbers.

- Threads in state `D`, many `majflt`, high `memory` or `io` pressure, or a look that came late itself: the box was starved.
- All threads `S` at `futex` and low pressure: the daemon waited for itself, a fault of FEMME's.
- One thread `R` with much `cpu`: a loop, a fault of FEMME's too.
- `stall: over` means it went on by itself.

## When a chat does not answer after a restart

The daemon asks each open chat's holder at its start and waits 5 seconds for one. A holder that says nothing holds up nobody: the other chats work, and it is taken over when it answers. It is not stopped, since its chat may be in the middle of a turn. `journalctl --user -u femmed | grep 'holder'` names it: `holder does not answer yet`, and `holder still silent; session interrupted` after 5 minutes. Until it answers a message to that chat is refused, with "this chat is not back yet": it is not kept, so send it again. Messages between managers and their chats from before the restart wait up to 2 minutes for it. Closing the chat stops the holder.
