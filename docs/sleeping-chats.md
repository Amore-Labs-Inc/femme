# Sleeping chats: an idle chat holds no memory

A chat that has been quiet for 30 minutes has its agent's process ended. The chat stays in the
sidebar with its whole transcript; the next message (from an app, `femmed send`, a push) starts the
agent again on the same conversation, a few seconds later. Nothing is written in the chat about it.
Only the chat's `femme-holder`, a small process, stays.

If the agent does not start, the message is refused with "the chat did not start, so it did not get
this message. Send it again to try once more." Each message tries once; nothing else tries. The same
holds for a chat whose agent died twice within 30 seconds, also after a daemon restart. A co-lead is
tried again by `say it again` instead (`docs/org.md`).

`FEMME_IDLE_SLEEP_SECS` in the daemon's environment sets the time (default 1800; 0 = never).

A chat stays awake while any of these holds (`Actor::restartable`, `crates/femmed/src/headless.rs`):

- a turn runs, a question waits for you, or a message is waiting to be sent;
- a background task runs, a `/goal` is pursued, or a wakeup or scheduled task is set;
- its permission mode is not the one chats start in (a new process would lose it);
- it is open in its own terminal (TUI). Shell terminals never sleep.

What does not wake it: a daemon restart or deploy, a `/model` pick on the same engine (the next
process starts on it), looking at it. Opening its MCP panel does.

A sleeping Claude chat is not in Claude Code's own list of agents (`ListAgents`), which shows
running processes: `femmed send <chat>` reaches it and wakes it.

Sleeping frees memory, not AWS credits: the box is billed by the hour whatever runs on it.
