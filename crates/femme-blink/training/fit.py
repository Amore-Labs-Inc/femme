"""Trains the eye network on what collect.py gathered: from a 32x32 grey square round an eye to the
eye aspect ratio MediaPipe measured there.

usage: fit.py <collected dir> <square: 0.6 | 0.8> <width> <epochs> <out.pt> [threads]

Every eighth video is held back and the trained network is checked on those: how closely it follows
MediaPipe's numbers, and how many of the closures MediaPipe's numbers give (by the watcher's own rule)
its numbers give too. The check on human labels is score.py, on the watcher itself.

The second eye of each frame is mirrored, so the network only ever sees "a left eye". It is trained to
give four times the ratio (numbers near 1 train better); export.py divides that out.
"""
import glob
import os
import math
import sys
import time
import warnings

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # also when run with -I
import rule  # noqa: E402

warnings.simplefilter("ignore")
torch.manual_seed(0)
np.random.seed(0)
COLLECTED, SQUARE, OUT = sys.argv[1], sys.argv[2], sys.argv[5]
WIDTH, EPOCHS = int(sys.argv[3]), int(sys.argv[4])
torch.set_num_threads(int(sys.argv[6]) if len(sys.argv) > 6 else 3)
SIZE = {"0.6": 0, "0.8": 1}[SQUARE]
BATCH = 512


def net(width):
    """32x32 -> 1: three 3x3 convolutions, each followed by a halving, then a 2x2 one."""
    return nn.Sequential(
        nn.Conv2d(1, width, 3), nn.BatchNorm2d(width), nn.ReLU(), nn.MaxPool2d(2),
        nn.Conv2d(width, 2 * width, 3), nn.BatchNorm2d(2 * width), nn.ReLU(), nn.MaxPool2d(2),
        nn.Conv2d(2 * width, 3 * width, 3), nn.BatchNorm2d(3 * width), nn.ReLU(), nn.MaxPool2d(2),
        nn.Conv2d(3 * width, 1, 2))


SOFT = torch.tensor([[1., 2., 1.], [2., 4., 2.], [1., 2., 1.]]).view(1, 1, 3, 3) / 16.0


def like_a_webcam(x):
    """What a webcam does to an eye: it sits a little off, turned, nearer or farther, soft, dark or
    bright, and noisy."""
    n = x.shape[0]
    turn = (torch.rand(n) - 0.5) * 2 * math.radians(12)
    size = 1.0 + (torch.rand(n) - 0.5) * 0.26
    dx, dy = (torch.rand(n) - 0.5) * 0.28, (torch.rand(n) - 0.5) * 0.28
    cos, sin = torch.cos(turn) * size, torch.sin(turn) * size
    move = torch.stack([torch.stack([cos, -sin, dx], 1), torch.stack([sin, cos, dy], 1)], 1)
    grid = F.affine_grid(move, list(x.shape), align_corners=False)
    out = F.grid_sample(x, grid, mode="bilinear", padding_mode="border", align_corners=False)
    soft = F.conv2d(F.pad(out, (1, 1, 1, 1), mode="replicate"), SOFT)
    share = (torch.rand(n, 1, 1, 1) * 1.6 - 0.6).clamp(0, 1)  # most a little soft, some sharp, some very soft
    out = out * (1 - share) + soft * share
    out = out.clamp(1e-4, 1) ** torch.exp((torch.rand(n, 1, 1, 1) - 0.5) * 0.9)
    gain = 1.0 + (torch.rand(n, 1, 1, 1) - 0.5) * 0.7
    bias = (torch.rand(n, 1, 1, 1) - 0.5) * 0.3
    noise = torch.randn_like(out) * (0.005 + 0.04 * torch.rand(n, 1, 1, 1))
    return (out - 0.5) * gain + 0.5 + bias + noise


def eyes_of(file):
    """(squares uint8 [frames, 2, 32, 32] with the second eye mirrored, ratios [frames, 2])."""
    with np.load(file) as z:
        squares = z["G"][:, SIZE].copy()
        squares[:, 1] = squares[:, 1, :, ::-1]
        return squares, z["E"]


files = sorted(glob.glob(COLLECTED + "/*.npz"))
held = files[3::8]
learn = [f for f in files if f not in held]
X, Y, W = [], [], []
for f in learn:
    squares, ratios = eyes_of(f)
    for eye in (0, 1):
        ratio = ratios[:, eye]
        X.append(squares[:, eye])
        Y.append(ratio)
        # Eyes on their way shut are few and are what matters: they weigh nine times an open eye.
        W.append(1.0 + 8.0 * (ratio < 0.7 * np.median(ratio)))
X = torch.tensor(np.ascontiguousarray(np.concatenate(X)[:, None]))
Y = torch.tensor(np.concatenate(Y))
W = torch.tensor(np.concatenate(W), dtype=torch.float32)
print(f"{len(learn)} videos to learn from, {len(held)} held back; {len(X)} eyes,"
      f" {float((W > 1).float().mean()) * 100:.1f}% of them well under their video's usual openness", flush=True)

model = net(WIDTH)
steps = EPOCHS * (len(X) // BATCH)
optimizer = torch.optim.AdamW(model.parameters(), 2e-3, weight_decay=1e-3)
schedule = torch.optim.lr_scheduler.OneCycleLR(optimizer, 5e-3, total_steps=steps)
started = time.time()
model.train()
for step in range(steps):
    pick = torch.randint(0, len(X), (BATCH,))
    read = model(like_a_webcam(X[pick].float() / 255.0)).flatten()
    loss = (W[pick] * F.smooth_l1_loss(read, Y[pick] * 4.0, reduction="none", beta=0.1)).mean()
    optimizer.zero_grad()
    loss.backward()
    optimizer.step()
    schedule.step()
    if step % 250 == 0 or step == steps - 1:
        print(f"  step {step}/{steps} loss {float(loss):.4f} ({time.time() - started:.0f} s)", flush=True)
model.eval()
torch.save(model.state_dict(), OUT)

# The held-back videos: MediaPipe is the judge.
follows = []
found = missed = extra = frames = 0
for f in held:
    squares, ratios = eyes_of(f)
    with torch.no_grad():
        read = np.stack([np.concatenate([model(torch.tensor(np.ascontiguousarray(squares[i:i + 4096, eye][:, None])).float() / 255.0)
                                         .flatten().numpy() for i in range(0, len(squares), 4096)]) for eye in (0, 1)], 1) / 4.0
    follows.append(np.corrcoef(read.flatten(), ratios.flatten())[0, 1])
    # A video's kept frames are not all neighbours (frames with no face are left out): close enough for a count.
    a, b, c = rule.match(rule.track(rule.looks(read.mean(1)))[0], rule.track(rule.looks(ratios.mean(1)))[0])
    found, missed, extra, frames = found + a, missed + b, extra + c, frames + len(read)
print(f"held-back videos: correlation with MediaPipe median {np.median(follows):.3f} (lowest {min(follows):.3f});"
      f" of MediaPipe's {found + missed} closures {found / max(found + missed, 1) * 100:.1f}% found,"
      f" {extra * 60 * rule.FPS / frames:.2f} others a minute", flush=True)
