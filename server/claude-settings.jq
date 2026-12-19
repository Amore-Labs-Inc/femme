# ~/.claude/settings.json, as FEMME keeps it. server/bootstrap.sh applies this on the box
# (--argjson box true), laptop/sync.sh on the laptop (box false: only the retention below);
# server/test/claude-settings.sh tests it.
#
# Claude Code deletes a conversation's transcript (~/.claude/projects/<project>/<session>.jsonl, its
# subagents, tool results and file checkpoints) once it has gone cleanupPeriodDays without a write:
# 30 by default, swept silently by whichever claude starts first that day. The owner's call of
# 2026-12-18 is to keep every chat, and `previous chat…` and `--resume` need the transcript, so it
# is ten years here; a larger value already set is kept.
.cleanupPeriodDays = ([.cleanupPeriodDays // 0, 3650] | max)
| if $box then
    # Every Claude on the box runs as `claude --dangerously-skip-permissions` (same mode, no dialog):
    # nobody is at the keyboard to answer prompts.
    .permissions.defaultMode = "bypassPermissions" | .skipDangerousModePermissionPrompt = true
    # Every session writes ~/.claude/debug/<session>.txt, so a turn that "hangs" has a timestamped
    # record (DEBUG_SDK is Claude's own switch; DEBUG=1 would leak into make and Django). A stream
    # silent for 60 s is retried, instead of the default 180 s.
    | .env.DEBUG_SDK = "1" | .env.CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS = "60000"
  else . end
