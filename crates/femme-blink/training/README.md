# How the eye network was made, and how to make it again

`../models/eye_openness.onnx` reads how open an eye is from a 32x32 grey square. Nobody publishes a
small network for that under a licence FEMME can ship, so this one was trained for the crate. It is
a student of MediaPipe's FaceLandmarker (Apache-2.0): MediaPipe measured the eye aspect ratio (the
lids' gap over the eye's width, from six landmarks an eye) on every frame of openly licensed videos
of people talking, and the network learned to read that number from the square the watcher cuts
round the eye. Nothing of MediaPipe and no picture is in the repository, only the student's weights.

## The steps

```sh
uv venv && uv pip install numpy opencv-python-headless mediapipe torch onnx onnxruntime
# MediaPipe's model: https://ai.google.dev/edge/mediapipe/solutions/vision/face_landmarker
python videos.py videos.json
python collect.py videos.json collected ../models/face_detection_yunet_2023mar.onnx face_landmarker.task 0 2 &
python collect.py videos.json collected ../models/face_detection_yunet_2023mar.onnx face_landmarker.task 1 2
python fit.py collected 0.8 8 5 eye.pt
python export.py eye.pt 8 ../models/eye_openness.onnx      # then put its number in EXPORT_CHECK, src/vision.rs
cargo build --release -p femme-blink --example scan
python score.py ../../../target/release/examples/scan <labelled videos> traces
```

| Script | What it does |
|---|---|
| `videos.py` | Lists Wikitongues' videos on Wikimedia Commons under CC0, public domain, CC BY 3.0 or CC BY 4.0 (no share-alike), 45 s to 25 min long. |
| `collect.py` | Downloads each, cuts the eyes as the watcher does (YuNet on the frame shrunk four times, squares of 0.6 and of 0.8 of the eye distance, at several distances from the camera), labels them with MediaPipe's eye aspect ratio, deletes the video. About a minute a video and worker. |
| `fit.py` | Trains the network (three 3x3 convolutions and a 2x2 one), showing it each eye as a webcam might: shifted, turned, soft, dark, noisy. Holds every eighth video back and checks itself on those against MediaPipe. |
| `export.py` | Writes the ONNX file the crate reads (Conv, Relu, MaxPool only) and the number `the_eye_network_reads_what_onnxruntime_reads` checks. |
| `rule.py` | The watcher's rule and count in Python, frame for frame (`python rule.py` checks itself). |
| `score.py` | Runs the watcher itself (`examples/scan.rs`) over human-labelled videos and counts blinks found and hearts sent on time. |

## What it learned from

109 recordings of people talking to a camera, by [Wikitongues](https://wikitongues.org) on Wikimedia
Commons: 75 under CC BY 3.0, 22 under CC0, 6 in the public domain and 6 under CC BY 4.0, none with a
share-alike term. `VIDEOS.md` names each with its licence. 237,898 of their frames had a face that
both YuNet and MediaPipe found. Every eighth video (14) was held back; the other 95 gave 417,620
eyes to learn from, five passes over them.

Both squares were tried, with 8 channels in the first convolution (4,825 weights). On the held-back
videos:

| Square | Reading against MediaPipe's (correlation, median of the videos) | MediaPipe's 536 closures found | Others a minute |
|---|---|---|---|
| 0.6 of the eye distance | 0.82 | 93.8% | 2.66 |
| 0.8 | 0.85 | 94.6% | 2.35 |

The 0.8 one is in the crate (`EYE_SQUARE` in `src/vision.rs`). On one held-back video the two
readings agree poorly (0.32); the median says how it usually goes.

## How well the watcher does

Eyeblink8 and Talking Face: nine videos of five people in front of a camera, 42.4 minutes, every
blink marked by hand (439 that shut both eyes, 30 that stop short). `score.py` runs the watcher as
built over them. It first holds `rule.py` to the watcher's own events (they agree on every blink and
every heart), then counts. Next to it, MediaPipe's own reading through the same rule:

| | The watcher | MediaPipe |
|---|---|---|
| Complete blinks found | 437 of 439 (99.5%) | 436 (99.3%) |
| Blinks that stop short, counted as well | 27 of 30 | 16 |
| Other closures (no blink is marked there) | 1.27 a minute | 0.57 |
| The 82 moments ten seconds after a complete blink: dry said on time (1 s early to 2 s late) | 55 | 64 |
| ... said 2 to 10 s late | 9 | 9 |
| ... not said | 18 | 9 |
| Dry said less than 9 s after a complete blink (a false heart) | 0 of 62 | 1 of 74 |

So where it errs it errs towards silence: a closure that was no blink starts the count again, and a
heart comes late or not at all. It did not send one to eyes that had just blinked.

The same table for other cuts (closed under, open over, as shares of the eyes' own level):

| Cut | Complete | Stop short | Others a minute | On time | Late | Never | False |
|---|---|---|---|---|---|---|---|
| 0.75, 0.875 | 99.5% | 30 | 4.20 | 35 | 10 | 37 | 0 |
| 0.70, 0.85 | 99.5% | 30 | 2.97 | 46 | 11 | 25 | 0 |
| 0.65, 0.80 | 99.5% | 28 | 1.98 | 54 | 9 | 19 | 0 |
| **0.60, 0.80** | 99.5% | 27 | 1.27 | 55 | 9 | 18 | 0 |
| 0.55, 0.80 | 99.3% | 26 | 0.85 | 59 | 7 | 16 | 0 |
| 0.50, 0.75 | 98.6% | 20 | 0.68 | 62 | 6 | 14 | 1 |

A lower cut takes fewer other closures for blinks and starts to miss real ones; 0.6 keeps a
margin for people whose shut eyes read higher than these five's.

A camera in a dim room gives fewer frames a second, and a blink is over in a fifth of one. The
same videos with only every n-th frame kept, the watcher's rule otherwise unchanged:

| Frames a second | Complete blinks found | Dry said | Of them false |
|---|---|---|---|
| 30 | 99.5% | 62 | 0 |
| 15 | 99.0% | 63 | 0 |
| 10 | 97.8% | 64 | 1 |
| 7.5 | 94.4% | 70 | 6 |
| 6 | 88.2% | 79 | 16 |
| 5 | 80.6% | 90 | 28 |

So frames more than 0.12 s apart start the count again (`BLIND_AFTER` in `src/track.rs`): under
some nine frames a second the watcher says no dry moment at all. A slow camera makes it quiet,
not wrong. (Thinning does not blur a blink as a long exposure does, so the real numbers in a dim
room are somewhat worse than these.)

## Eyes kept shut

No closure in these videos lasts a second, so four were made, one from each of four of the people:
the shut frames of a labelled closure played there and back for 30 s, between the ten seconds
before it and the ten after. Three people's shut eyes read under 0.09 all the while, and that alone
keeps them shut (`SHUT_UNDER`). The fourth's read 0.04 to 0.21, half of the frames 0.09 or more.
A level taken from the last three seconds, whatever the eyes did in them, becomes the shut reading
itself there: the watcher said the eyes were resting for 0.6 s, then 140 blinks in the half minute.
So the level is taken from open eyes only (`src/vision.rs`), and all four are one closure of 30 s.
The price is a gaze that drops for good (to the keys, a phone): it reads closed until it has stayed
a second at a reading too open for shut eyes (`LIFTED`, `SETTLE`), then becomes the level.

What these videos do not show: glasses with strong reflections, a room dark enough to blur the
frames, a camera far off to the side. The watcher reads no eyes it cannot find (it then says
nothing), but it was not measured there.
