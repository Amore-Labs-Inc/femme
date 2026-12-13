# Plan: eye care tells eyes kept shut from a blink

Written up 2026-12-13 from the session that did the work; the adaptations are what changed on
the way.

**Goal.** Someone who rests with their eyes shut is resting. The watcher must not count blinks
or call the eyes dry during it, and the top-bar eye must show shut for as long as they are. Who
is harmed if this slips: the user gets a "blink!" heart while doing exactly what eye care asks.

**Order.** (1) Measure how shut eyes read on the labelled videos. (2) Change the rule in
`crates/femme-blink/src/vision.rs` so the level is learnt from open eyes only, test first.
(3) Mirror it in `training/rule.py` and rescore all nine videos. (4) Show it in the desktop
(`care.rs`, `blink.rs`). (5) Docs. Not in scope: a new model, the laptop camera.

**Check.** A failing test with one person's real shut readings; the full `score.py` run must not
lose blinks (437 of 439 before); a 30 s held-shut clip through the real desktop.

## Adaptations

- Freezing the level broke a real case: looking down at the keys reads low and stays low, and
  the eyes then read shut for good. Added the way out: a reading too open for shut eyes that
  holds for 1 s becomes the new level (`LIFTED`, `SETTLE`).
- The first shut-eye numbers were wrong: the trace reader counted rows, but the scanner skips
  frames, so readings sat a few frames off their labels. Read by frame number instead and redid
  the numbers; "shut eyes read 0.06" became 0.05 to 0.10, one person near 0.23. That person is
  why the rule is relative to the level and not one fixed cut.
