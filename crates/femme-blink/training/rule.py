"""The watcher's rule and count, in Python: `src/vision.rs` (`judge`) and `src/track.rs`, frame for frame.

For trying settings on a series of per-frame eye openness without decoding video again, and for
scoring against labels. Frames are 1/30 s apart, as the watcher makes a video file's.
"""
import numpy as np

FPS = 30.0
# A closure and a labelled blink this many frames apart still belong together.
TOLERANCE = 4

# vision.rs
CLOSED_UNDER = 0.6
OPEN_OVER = 0.8
SHUT_UNDER = 0.09
MEMORY = 3.0  # seconds
LEVEL = 0.7
ENOUGH = 15
LIFTED = 0.15
SETTLE = 1.0  # seconds
# track.rs
LOST_AFTER = 1.0
BLIND_AFTER = 0.12
DRY_AFTER = 10.0

AWAY, OPEN, CLOSED = 0, 1, 2


def looks(openness, closed_under=CLOSED_UNDER, open_over=OPEN_OVER, memory=MEMORY, level=LEVEL, every=1, first=0):
    """What each frame shows (AWAY, OPEN or CLOSED) from how open the eyes read (NaN: no face).

    In the watcher's own arithmetic (times in 64 bits, openness in 32), so that both say the same of
    a reading on the edge. `every` and `first` keep only each `every`-th frame from frame `first` on,
    as a slower camera would give them; `track` must be told the same.
    """
    f32 = np.float32
    closed_under, open_over, shut_under, lifted_over = f32(closed_under), f32(open_over), f32(SHUT_UNDER), f32(LIFTED)
    out = np.zeros(len(openness), np.int8)
    recent = []  # (time, openness) of the last `memory` seconds the eyes were open
    lifted = []  # the readings since closed eyes last read too open to be shut
    closed = False
    openness = np.asarray(openness, f32)
    for i in range(first, len(openness), every):
        value = openness[i]
        if not np.isfinite(value):
            closed, lifted = False, []
            continue
        t = i / FPS
        if len(recent) < ENOUGH:
            recent.append((t, value))
            closed = False
            out[i] = OPEN
            continue
        usual = sorted(v for _, v in recent)[int((len(recent) - 1) * level)]
        share = value / max(usual, f32(1e-3))
        shut = value < shut_under
        if not closed:
            closed = bool(share < closed_under or shut)
            lifted = []
        elif share >= open_over and not shut:
            closed = False
        elif not shut and (share >= closed_under or value >= lifted_over):
            lifted.append((t, value))
            if t - lifted[0][0] >= SETTLE:
                # The gaze has dropped and stayed: this is how these eyes read now.
                recent, lifted, closed = lifted, [], False
                out[i] = OPEN
                continue
        else:
            lifted = []
        if closed:
            out[i] = CLOSED  # not remembered: the level is of these eyes open
            continue
        recent.append((t, value))
        while len(recent) > ENOUGH and t - recent[0][0] > memory:
            recent.pop(0)
        out[i] = OPEN
    return out


def track(look, limit=DRY_AFTER, every=1, first=0, blind_after=BLIND_AFTER):
    """The blinks, each as the (first, last) frame of its closure, and the frames of `Dry`."""
    blinks, dries = [], []
    face = closed = False
    seen = since = last = 0.0
    start = 0
    for i in range(first, len(look), every):
        now = look[i]
        t = i / FPS
        if t - last > blind_after:
            since = t
        last = t
        if now == AWAY:
            if face and t - seen >= LOST_AFTER:
                face = closed = False
            continue
        seen = t
        if not face:
            face, closed, since = True, False, t
        if not closed and now == CLOSED:
            closed, start = True, i
        elif closed and now == OPEN:
            closed, since = False, t
            blinks.append((start, i - 1))
        if not closed and t - since >= limit:
            since = t
            dries.append(i)
    return blinks, dries




def spans(ids):
    """Labelled blinks as (first, last) frames, from the per-frame blink id (-1: none)."""
    out = {}
    for i, blink in enumerate(ids):
        if blink >= 0:
            out.setdefault(int(blink), [i, i])[1] = i
    return sorted(tuple(v) for v in out.values())


def match(found, labelled, tolerance=TOLERANCE):
    """(labelled blinks found, labelled blinks missed, closures no label covers)."""
    used = set()
    hit = 0
    for first, last in labelled:
        over = [j for j, (a, b) in enumerate(found) if a <= last + tolerance and b >= first - tolerance]
        if over:
            hit += 1
            used.update(over)
    return hit, len(labelled) - hit, len(found) - len(used)


def label_dries(ids, frames, limit=DRY_AFTER):
    """The frames at which the labels say the eyes had been open for the limit (and each further one)."""
    ends = {last for _, last in spans(ids)}
    out = []
    since = 0.0
    for i in range(frames):
        t = i / FPS
        if i in ends:
            since = t
        if t - since >= limit:
            out.append(i)
            since = t
    return out


def hearts(complete, frames, sent, limit=DRY_AFTER):
    """How the hearts the watcher sent (`Dry` frames) compare with the labels' complete blinks.

    (on time, late, never, false). The labels call for a heart when the eyes have been open for the
    limit, and at each further one: on time is a heart between 1 s early and 2 s late, late one 2 to
    10 s after, never none. A false heart is one sent less than a second short of the limit after a
    labelled complete blink: the watcher missed that blink.
    """
    wanted = [f / FPS for f in label_dries(complete, frames, limit)]
    ends = [last / FPS for _, last in spans(complete)]
    sent = [f / FPS for f in sent]
    on_time = sum(any(-1.0 <= s - w <= 2.0 for s in sent) for w in wanted)
    late = sum(not any(-1.0 <= s - w <= 2.0 for s in sent) and any(2.0 < s - w <= 10.0 for s in sent) for w in wanted)
    false = sum(any(0.0 <= s - e < limit - 1.0 for e in ends) for s in sent)
    return on_time, late, len(wanted) - on_time - late, false


if __name__ == "__main__":
    # A second of open eyes, a blink, then eleven seconds open: one blink, one Dry ten seconds after it.
    series = np.array([0.30] * 30 + [0.25, 0.12, 0.10, 0.23, 0.30] + [0.30] * 330)
    blinks, dries = track(looks(series))
    assert blinks == [(31, 33)], blinks
    assert dries == [34 + 300], dries
    # Every fifth frame of it (a camera at 6 frames a second): the gaps start the count again, no Dry.
    assert track(looks(series, every=5), every=5)[1] == []
    assert track(looks(series, every=5), every=5, blind_after=float("inf"))[1] != []
    # A glance down (two thirds of the level) is no blink.
    assert track(looks(np.array([0.30] * 30 + [0.20] * 30 + [0.30] * 30)))[0] == []
    # Eyes kept shut stay shut for as long as they are, also when they read over SHUT_UNDER: the
    # level does not follow them.
    assert track(looks(np.array([0.30] * 30 + [0.11] * 900 + [0.30] * 30)))[0] == [(30, 929)]
    # A gaze that drops and stays (too open to be shut) is closed for a second, then the new level.
    (first, last), = track(looks(np.array([0.30] * 30 + [0.17] * 90 + [0.30] * 30)))[0]
    assert first == 30 and 59 <= last <= 61, (first, last)
    assert match([(31, 33)], [(30, 34), (200, 205)]) == (1, 1, 0)
    # Labels with one complete blink on frames 31 to 33: a heart is called for ten seconds after it.
    labels = np.full(365, -1)
    labels[31:34] = 0
    assert label_dries(labels, 365) == [333]
    assert hearts(labels, 365, [334]) == (1, 0, 0, 0) and hearts(labels, 365, []) == (0, 0, 1, 0)
    assert hearts(labels, 365, [200]) == (0, 0, 1, 1), "five seconds after a blink: a false heart"
    print("ok")
