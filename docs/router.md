# Router: which model and effort a piece of work runs on

The daemon reads what is about to run and picks the fastest setting that should still do. A
decision model (TypeSafe's System One, "Jev") does the reading: it writes no text, only answers
fixed questions, in about 200 ms.

| what | when | what happens |
|---|---|---|
| a subagent | Claude calls the `Agent` tool | the model and effort are set on the call |
| your own message | you stop typing for 600 ms | one line under the composer offers a lower effort; Tab takes it for that message |
| a finished turn | it ends | its last words are read: a question to you is pushed as `asks you`, not `finished`; one that ended with an error as `failed`, and in a chat that others write to only once until a turn there ends well |
| your rating | you click `good`, `fine` or `bad` on a turn's fold line | it is logged, and once a day the ratings may move a kind's effort one step |

## Subagents

Before every `Agent` call the brief (its first 4,000 characters) is read for two things: the
kind of work (`hard`, `implement`, `review`, `read`, `web`, `lookup`) and the least effort that
reliably handles it (`low`, `medium`, `high`, `max`).

- The effort is that answer, leaning to the higher one when the model wavers.
- A `web` or `lookup` brief read as `low` (mechanical: find, fetch, list) that it is sure of runs
  on Haiku; everything else on Opus.
- It only lowers: never above the chat's own effort, nor above the chat's model.
- A brief read as `hard`, or as needing `max`, is left alone: it runs as the chat does.
- A model or an effort the parent set on the call stays. A `fork` is never touched.
- No key, an error, or no answer in 1.5 s: the call is left alone.
- One routed spawn in five runs one effort step lower and is marked `explore`, so the ratings can
  say whether less would have done.

It works through three hooks in the settings a headless Claude chat is started with
(`PreToolUse`, `PostToolUse` and `SubagentStop`, each running `femmed route <event>`); they do
nothing unless the daemon set `FEMME_ROUTE`. A chat on another maker's model (through the
gateway) is only given an effort.

## Your own messages

The draft is read the same way, together with the end of the chat's last answer, so that "do it"
is read against what "it" is (on 2,351 past messages this moved 331 from `low` to `medium` and
put 10 more hours of the long turns under `high` and `max`; a quarter of `low` still became
real work, so the floor below stays). In a running chat only a lower effort is offered, never a model:
a change of model makes the next call read the whole conversation again. The offer is never
below `medium`. The line gives where the middle half of your past turns of that kind ended, at
the offered effort and at the chat's own:

```
tab  medium should do: 5 to 73 s, max takes 15 s to 3 min
```

Tab takes it (Tab again gives it back). A message sent with it taken goes out as `/effort
medium`, the message, then `/effort max` again, so the choice holds for that one message.

`auto off` at the end of the line is a switch for that chat (desktop). With `auto on` every
suggestion arrives already taken, and Tab gives one back. The switch is kept across restarts.

## Ratings and learning

`good`, `fine`, `bad` on the latest finished turn's fold line; older lines show the word they
got. A turn nobody rated gets a weaker label, counted half: `bad` when it was interrupted, or
when the next message of the chat reads as a correction of it. A subagent's run takes the label
of the turn it was started in.

`femmed learn` (the daemon runs it once a day) fits one thing per kind of brief, and only once
that kind has 200 labelled runs: one effort step lower when the runs that explored one step
lower were rated no worse, one step higher when the picks go badly three times in ten.

## Commands

```
femmed speed             # every model ranked by speed, then what the router did and your own turns
femmed speed --days 7
femmed learn             # what the ratings say; writes <state>/router/learned.json
echo '{"text":"where is the accent colour set","model":"claude-opus-5-5","effort":"max"}' | femmed route hint
echo '{"text":"Which one do you want?"}' | femmed route asks
```

## The speed leaderboard

`femmed speed` starts with every engine's models (Claude, Codex, pi, Antigravity, opencode, Qwen)
ranked by median output tokens a second of model time, from the chats' own transcripts
(`crates/femmed/src/throughput.rs`). Model time is a turn's wall time less the time its tools ran
(overlapping calls counted once); "first token" is from the message to the first thing the model
wrote (its first finished block: an upper bound). Tokens come from each turn's end; a turn with
none counts in time only. The box answers the same as JSON at `GET /api/throughput[/<days>]`
(default 7, `0` = all; desktop and phone through `BoardApi`), with `exposure`: Exposure
Inference's own per-server stats for the vault's `EXPOSURE_INFERENCE_KEY` (its `/api/v1/usage`),
or an entry in `errors` when Exposure does not answer.

## Settings

`<state>/router.json`, every key optional:

```json
{"spawn": "on", "hint": true, "asks": true, "explore": 0.2, "sure": 0.6}
```

- `spawn`: `on`, `log` (asks and writes down, changes nothing) or `off`.
- `hint`, `asks`: the suggestion line and the `asks you` push.
- `explore`: the share of routed spawns that run one step lower.
- `sure`: how sure of the kind the model has to be before Haiku is used.

The key is `TYPESAFE_API_KEY`, else `~/.config/typesafe/key`. Without one nothing is asked and
nothing changes.

## What is kept, and what leaves the machine

Kept in `<state>/router/`, on this machine only:

- `spawns.jsonl`: each subagent's title, the reading, the pick, and what the run added up to.
- `turns.jsonl`: each of your turns: model, effort, time, tokens, the first 2,000 characters of
  what you asked, and the reading of the draft.
- `ratings.jsonl`, `weak.jsonl`, `learned.json`.

Sent to TypeSafe, with anything that looks like a credential replaced first: a subagent's brief
(first 4,000 characters) and title; your draft, once it is 12 characters long and you pause, with the end of the chat's last answer; the
last 1,500 characters of an answer; and, for an unrated turn, the message you sent next.

## Measured (2026-12-12)

Six of the user's own past read-only briefs, run again as subagents:

| brief | as it ran then | Opus at max | Opus at medium (the pick) | Haiku at medium |
|---|---|---|---|---|
| eye-health research (web) | 6.2 min, Opus medium | over 30 min, stopped | | 8.9 min |
| yt-dlp research (web) | 4.5 min, Opus medium | 23.0 min | | 3.4 min |
| trace tooling research (web) | 6.8 min, Opus medium | over 17 min, stopped | | 1.4 min |
| model plumbing map (code) | 4.6 min, Opus medium | 9.1 min | 3.0 min | |
| backfill map (code) | 7.1 min, Opus max | 7.0 min | 1.3 min | |
| transcript rows map (code) | 7.5 min, Opus max | 5.2 min | 1.4 min | |

A blind judge checked each new answer against the one from then, claim by claim (8 or more
`file:line` claims per code answer, 5 or more sourced claims per web answer):

- Opus at medium on the three code maps: as accurate as the earlier answers (0 or 1 wrong claim
  each, the same as theirs), once as good, twice a little less complete than Opus at max (a
  secondary code path missed), in a fifth of the time.
- Haiku at medium on the three research briefs: worse every time. It covered about half of what
  was asked, called sources unavailable that were not, and in each had a wrong fact its
  recommendation rested on. That is why research does not go to Haiku.

Read through the hook in log mode, 882 past briefs came back as low 5%, medium 56%, high 31%,
max 8%, and the runs then took 3, 12, 17 and 59 minutes (median): the reading follows the real
size of the job. 2,462 past messages came back as low 50%, medium 38%, high 8%, max 4%, with
turns of 19 s, 47 s, 230 s and 84 s.
