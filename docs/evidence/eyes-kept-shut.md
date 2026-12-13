# Evidence: eyes kept shut (D5)

Code: `crates/femme-blink/src/vision.rs` (`Eyes::judge`). Commits `069e5f8` (rule and tests),
`fd2b3ac` (desktop), `e6d1b1c` (scores).

## Red, then green

`eyes_kept_shut_stay_shut_for_as_long_as_they_are` feeds 60 s of one labelled person's real
shut readings. On the old rule it failed (the level followed the shut eyes after 3 s); on the
new rule it passes. Crate: 31 passed, 1 ignored (`cargo test -p femme-blink`).

## Measured

| | Old rule | New rule |
|---|---|---|
| Blinks said during a 30 s hold (worst clip) | 140 | 0 |
| Shut frames read open, 30 s holds | 28.5% | 0.7% |
| Complete blinks found, nine labelled videos | 437 of 439 | 437 of 439 |
| Other closures a minute | 1.37 | 1.27 |
| Dry hearts: on time / late / never / false | 53 / 10 / 19 / 0 | 55 / 9 / 18 / 0 |

On screen: the held-shut clip fed to the desktop as the camera; the top-bar eye stayed shut
through the hold and opened after it.

## Mutations (2026-12-13)

| Mutation | Caught by |
|---|---|
| `SETTLE` 1.0 → 100.0 (a dropped gaze never becomes the level) | `a_gaze_that_drops_and_stays_becomes_the_level` |
| `SHUT_UNDER` 0.09 → 0.0 (no floor for a watch that starts on shut eyes) | `eyes_shut_from_the_first_frame_are_shut_by_what_they_read` |
| The `!shut` guard removed from the settle branch | `eyes_shut_from_the_first_frame_are_shut_by_what_they_read` |
| `LIFTED` 0.15 → 0.01 (any steady reading counts as a dropped gaze) | Survived at first. Added `eyes_shut_that_read_steady_and_low_are_not_a_dropped_gaze`, which fails on it. |

4 of 4 killed after the added test; 3 of 4 before.

## Not covered

The owner's own camera and lighting (`awaiting-human`). A gaze that settles very low for good.
