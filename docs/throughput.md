# The speed leaderboard

How fast each model writes, for every engine FEMME runs (Claude, Codex, pi, Antigravity, opencode, Qwen
Code): `femmed speed`, the desktop's and the phone's speed panel, and `GET /api/throughput[/<days>]`
(default 7, `0` = all; the apps ask through `BoardApi`).

## What the numbers are

- **Speed** (`tok_s`, the bar and the order): the tokens a model writes a second from its first token to
  its last. The median over its calls of 200 tokens or more; a shorter call is mostly its first token.
  An agent that does not stream its thinking (Antigravity, opencode) has only its text in both the
  tokens and the time.
- **First token** (`ttft_ms`): from the request to the first token that can be seen, per call. Where the
  thinking is not streamed it is in there.
- **Effective** (`effective`): every token of a call, thinking too, over the time from the request to
  the last one. What the wait feels like.
- **Few samples** (`few`): fewer than 20 timed calls. Such a row has no speed (`tok_s` is null) and comes
  last.
- **≈** (`estimated`; `~` in the terminal): worked out from the agents' own transcripts, see below.

`calls` is how many model calls there were and `timed` how many the speed rests on. `turns`, `wall_ms`,
`tool_ms` and `tokens` come from the turns that wrote something, `model_ms` from their calls.

A row is an engine and a model. The same model on two engines is two rows: `deepseek` runs in pi and in
Claude Code. A turn belongs to the engine that ran it, also when `/model` has moved the chat since.

## Where they come from

Every model call is timed as it streams (`crates/femme-agents/src/calls.rs`: what each agent says at
which moment) and stored as a row of `model_calls` (`crates/femme-store/src/calls.rs`), about 100 bytes
each. Tools, questions, an agent that is starting and a message that waits are in none of them. Lines
read again after a restart of the daemon are not timed.

Codex does not stream a tool's arguments: a call that ends in a tool counts for `effective`, not for the
speed. Anthropic at times holds an answer back after a tool's result and then sends most of it at once:
that call too counts for `effective` only. opencode gives its tokens once a turn, so its row is a whole
turn, and only turns of one call have a speed. A call in which Anthropic or OpenAI searched the web is
left out.

## Calls from before

```
femmed speed --backfill            # the last 30 days
femmed speed --backfill --days 90
```

reads the calls of FEMME's chats from the transcripts Claude Code, Codex and pi keep themselves. It runs
in its own process and writes in short steps, so the daemon goes on; run again it adds nothing, and a
call timed live is never replaced. Chats that ran only in a terminal get their numbers this way too.

Transcripts say when a call was asked for and when it was done, not when its first token came. The wait
that is usual for the model is read off its calls (the longer ones take longer by the writing alone) and
taken from each. From 20 live calls on, only those count.

Against the real streams of all six agents (`crates/femme-agents/tests/speed.rs`, recorded 2026-12-30)
the live times are within 5%. The estimates for Claude and Codex were within 15% of the same day's.

## Exposure Inference

`exposure` has its own per-server numbers for the vault's `EXPOSURE_INFERENCE_KEY` (`/api/v1/usage`). It
is null while Exposure does not have that endpoint (404 since 2026-12-30), and a line in `errors` says
when Exposure does not answer.
