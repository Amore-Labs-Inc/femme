"""Scores the watcher itself (the `scan` example) on human-labelled videos.

usage: score.py <scan binary> <videos dir> <traces dir> [again]

`videos dir` holds one folder a video, each with the video and its `.tag` file in the format of the
Eyeblink8 and Talking Face sets (https://www.blinkingmatters.com/research): after `#start`, a line a
frame of a blink, `frame:blink id:NF:left FC:left NV:right FC:right NV:...`, where `C` in an `FC`
field means that eye is fully closed. Those videos are for research only and are not in this
repository. Each video's trace (what `scan <video> 10 frames` prints) is kept in `traces dir` and
used again unless `again` is given.

A complete blink has a frame with both eyes marked fully closed; the rest are partial. The watcher is
meant to count the complete ones (see the crate's notes), so hearts are judged against those.
"""
import glob
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # also when run with -I
import rule  # noqa: E402

scan, videos, traces = sys.argv[1:4]
again = len(sys.argv) > 4
os.makedirs(traces, exist_ok=True)
FILES = sorted(f for ext in ("avi", "mp4", "webm") for f in glob.glob(f"{videos}/*/*.{ext}"))


def name(video):
    return os.path.basename(os.path.dirname(video))


def trace(video):
    out = f"{traces}/{name(video)}.txt"
    if again or not os.path.exists(out):
        with open(out + ".part", "w") as f:
            subprocess.run([scan, video, "10", "frames"], stdout=f, check=True)
        os.replace(out + ".part", out)
    return out


def read_trace(path):
    """(openness per frame with NaN for no face, [(frame, event)])."""
    openness, events = [], []
    for line in open(path):
        t, what = line.split(None, 1)
        what = what.strip()
        if what == "-":
            openness.append(np.nan)
        elif what[0].isdigit() or what[0] == "-":
            openness.append(float(what))
        else:
            events.append((int(round(float(t) * rule.FPS)), what))
    return np.array(openness, np.float32), events


def read_tags(video, frames):
    """Per-frame blink ids (-1: none), three times: all blinks, the complete ones, the partial ones."""
    ids = np.full(frames, -1, np.int32)
    shut = np.zeros((frames, 2), bool)
    started = False
    for line in open(glob.glob(os.path.dirname(video) + "/*.tag")[0], errors="ignore"):
        line = line.strip()
        if line == "#start":
            started = True
        elif started and line and not line.startswith("#"):
            p = line.split(":")
            if int(p[0]) < frames:
                ids[int(p[0])] = int(p[1])
                shut[int(p[0])] = (p[3] == "C", p[5] == "C")
    complete, partial = ids.copy(), ids.copy()
    for first, last in rule.spans(ids):
        if shut[first:last + 1].all(axis=1).any():
            partial[first:last + 1] = -1
        else:
            complete[first:last + 1] = -1
    return ids, complete, partial


with ThreadPoolExecutor(2) as pool:
    paths = list(pool.map(trace, FILES))
V = {}
for video, path in zip(FILES, paths):
    openness, events = read_trace(path)
    V[name(video)] = (openness, events) + read_tags(video, len(openness))
frames = sum(len(v[0]) for v in V.values())
n_complete = sum(len(rule.spans(v[3])) for v in V.values())
n_partial = sum(len(rule.spans(v[4])) for v in V.values())
print(f"{len(V)} videos, {frames} frames ({frames / rule.FPS / 60:.1f} min), {n_complete} complete blinks, {n_partial} partial")

# The watcher's own events against the Python copy of its rule on the same trace: they must agree, or
# the table below is about something else than the watcher.
for nm, (openness, events, ids, complete, partial) in V.items():
    blinks, dries = rule.track(rule.looks(openness))
    said = [f for f, what in events if what.startswith("Blink")]
    sent = [f for f, what in events if what == "Dry"]
    if [last + 1 for _, last in blinks] != said or dries != sent:
        print(f"  {nm}: the watcher said {len(said)} blinks and {len(sent)} hearts, rule.py makes it {len(blinks)} and {len(dries)}")
print("per video, as the watcher is built (complete blinks found, partial ones, other closures; hearts on time, late, never, false):")
for nm, (openness, events, ids, complete, partial) in V.items():
    blinks, dries = rule.track(rule.looks(openness))
    c, p = rule.spans(complete), rule.spans(partial)
    h = rule.hearts(complete, len(openness), dries)
    print(f"  {nm[:8]:8s} {len(openness):5d} frames, {int(np.isnan(openness).sum()):4d} with no face | complete {rule.match(blinks, c)[0]}/{len(c)},"
          f" partial {rule.match(blinks, p)[0]}/{len(p)}, other {rule.match(blinks, rule.spans(ids))[2]} | hearts {h[0]}, {h[1]}, {h[2]}, {h[3]}")

# All videos together, under the watcher's cut and others (closed under, open over).
print("all videos, by cut (closed under, open over):")
for under, over in ((0.75, 0.875), (0.7, 0.85), (0.65, 0.8), (0.6, 0.8), (0.55, 0.8), (0.5, 0.75)):
    hit_c = hit_p = other = 0
    total = np.zeros(4, int)
    for openness, _, ids, complete, partial in V.values():
        blinks, dries = rule.track(rule.looks(openness, under, over))
        hit_c += rule.match(blinks, rule.spans(complete))[0]
        hit_p += rule.match(blinks, rule.spans(partial))[0]
        other += rule.match(blinks, rule.spans(ids))[2]
        total += rule.hearts(complete, len(openness), dries)
    print(f"  {under:.2f} {over:.3f}: complete {hit_c / n_complete * 100:5.1f}% ({n_complete - hit_c:2d} missed),"
          f" partial {hit_p / max(n_partial, 1) * 100:5.1f}%, other closures {other * 60 * rule.FPS / frames:4.2f} a minute"
          f" | hearts on time {total[0]:2d}, late {total[1]:2d}, never {total[2]:2d} of {total[:3].sum()}; false {total[3]:2d}", flush=True)

# A camera in a dim room gives fewer frames. The same videos with only every n-th frame kept, and the
# gaps not starting the count again (src/track.rs BLIND_AFTER off), show from where on blinks go unseen.
print("with fewer frames a second, were the count not started again by the gaps:")
for every in (1, 2, 3, 4, 5, 6):
    hit = said = false = 0
    for first in range(every):
        for openness, _, ids, complete, partial in V.values():
            look = rule.looks(openness, every=every, first=first)
            blinks, dries = rule.track(look, every=every, first=first, blind_after=float("inf"))
            hit += rule.match(blinks, rule.spans(complete), max(rule.TOLERANCE, every))[0]
            said += len(dries)
            false += rule.hearts(complete, len(openness), dries)[3]
    print(f"  {rule.FPS / every:4.1f}: complete {hit / every / n_complete * 100:5.1f}%, dry said {said / every:5.1f} times, {false / every:4.1f} of them false", flush=True)

# What the person is shown: the hearts the dose (src/dose.rs) makes of those dry moments.
sent = false = 0
for openness, _, ids, complete, partial in V.values():
    shown = rule.dose(rule.track(rule.looks(openness))[1])
    sent += len(shown)
    false += rule.hearts(complete, len(openness), shown)[3]
print(f"after the dose: {sent} hearts in {frames / rule.FPS / 60:.0f} minutes, {false} of them false")
