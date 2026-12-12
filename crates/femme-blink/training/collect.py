"""Turns openly licensed talking-head videos into training samples for the eye network.

usage: collect.py <videos.json> <out dir> <yunet.onnx> <face_landmarker.task> <worker> <workers> [reverse]

For each video of the list (see videos.py) that this worker owns: download it, and for up to 2700
frames from the sixth second on, cut both eyes exactly as the watcher would (YuNet on the 640x480
frame shrunk four times, a grey 32x32 square round each eye point) and note the eye aspect ratio that
MediaPipe's FaceLandmarker measures on the full picture. That ratio is what the network learns to
read. The video is deleted afterwards; `<out dir>/<name>.npz` keeps:

  G  uint8 [frames, 2 square sizes (0.6 and 0.8 of the eye distance), 2 eyes (picture's left first), 32, 32]
  E  float32 [frames, 2]  eye aspect ratio, picture's left eye first
  B  float32 [frames, 2]  MediaPipe's eyeBlinkLeft / eyeBlinkRight scores (not used by fit.py)
  D  float32 [frames]     the distance between the eyes in the watcher's frame, pixels
  title, license, artist  from Wikimedia Commons

Several workers share a list: worker `w` of `n` takes every n-th video from the w-th on; with
`reverse` it walks the list from its end, so late workers can be added without doing videos twice.
`face_landmarker.task` is MediaPipe's model (Apache-2.0), `yunet.onnx` is
`../models/face_detection_yunet_2023mar.onnx`.
"""
import json
import os
import subprocess
import sys
import time

import cv2
import mediapipe as mp
import numpy as np
from mediapipe.tasks import python as mp_tasks
from mediapipe.tasks.python import vision

LIST, OUT, YUNET, LANDMARKER = sys.argv[1:5]
WORKER, WORKERS = int(sys.argv[5]), int(sys.argv[6])
REVERSE = len(sys.argv) > 7
AGENT = "blink-model-research/0.1 (automated; research)"
SIZES = [0.6, 0.8]
MAX_FRAMES = 2700
SKIP_SECONDS = 6.0
# MediaPipe's landmark numbers round each eye: corner, two on the upper lid, corner, two on the lower lid.
EYES = ([33, 160, 158, 133, 153, 144], [362, 385, 387, 263, 373, 380])

videos = json.load(open(LIST))
videos = (videos[::-1] if REVERSE else videos)[WORKER::WORKERS]
os.makedirs(OUT, exist_ok=True)
detector = cv2.FaceDetectorYN.create(YUNET, "", (160, 120), 0.6, 0.3, 50)
rng = np.random.default_rng((5678 if REVERSE else 1234) + WORKER)


def square(grey, cx, cy, side):
    """The 32x32 square of `side` pixels centred on (cx, cy): `src/eye.rs` `cut`."""
    half = side / 2.0
    to_square = np.float32([[32.0 / side, 0, -(cx - half) * 32.0 / side], [0, 32.0 / side, -(cy - half) * 32.0 / side]])
    return cv2.warpAffine(grey, to_square, (32, 32), flags=cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)


def download(url, to):
    for attempt in range(4):
        got = subprocess.run(["curl", "-sL", "-m", "300", "-A", AGENT, "-o", to, "-w", "%{http_code}", url],
                             capture_output=True, text=True).stdout.strip()
        if got == "200" and os.path.getsize(to) > 100000:
            return True
        time.sleep(15 * (attempt + 1))
    print("FAILED download", url, got, flush=True)
    return False


for video in videos:
    key = "".join(c if c.isalnum() else "_" for c in video["title"][5:60])
    done, skipped = f"{OUT}/{key}.npz", f"{OUT}/{key}.skip"
    if os.path.exists(done) or os.path.exists(skipped) or (REVERSE and os.path.exists(f"{OUT}/{key}.video")):
        continue
    file = f"{OUT}/{key}.video" + (f"R{WORKER}" if REVERSE else "")
    if not download(video["src"], file):
        open(skipped, "w").write("download")
        continue
    capture = cv2.VideoCapture(file)
    fps = capture.get(cv2.CAP_PROP_FPS) or 30.0
    capture.set(cv2.CAP_PROP_POS_MSEC, SKIP_SECONDS * 1000)
    landmarker = vision.FaceLandmarker.create_from_options(vision.FaceLandmarkerOptions(
        base_options=mp_tasks.BaseOptions(model_asset_path=LANDMARKER),
        running_mode=vision.RunningMode.VIDEO, num_faces=1, output_face_blendshapes=True))
    G, E, B, D = [], [], [], []
    zoom = 1.0
    natural = None  # the eye distance in the watcher's frame with no zoom
    frames = 0
    while frames < MAX_FRAMES:
        ok, picture = capture.read()
        if not ok:
            break
        # Every ten seconds another distance from the camera: eyes 28 to 95 px apart in the watcher's frame.
        if frames % 300 == 0 and natural:
            zoom = float(np.clip(rng.uniform(28, 95) / natural, 0.35, 1.7))
        frames += 1
        high, wide = picture.shape[:2]
        rgb = mp.Image(image_format=mp.ImageFormat.SRGB, data=cv2.cvtColor(picture, cv2.COLOR_BGR2RGB))
        seen = landmarker.detect_for_video(rgb, int(frames * 1000 / fps))
        if not seen.face_landmarks:
            continue
        points = np.array([(p.x * wide, p.y * high) for p in seen.face_landmarks[0]], np.float32)

        # The watcher's frame: the picture fitted into 640x480 (here also zoomed), black round it.
        scale = min(640 / wide, 480 / high) * zoom
        w, h = int(round(wide * scale)), int(round(high * scale))
        left, top = (640 - w) // 2, (480 - h) // 2
        scaled = cv2.resize(picture, (w, h), interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_CUBIC)
        frame = np.zeros((480, 640, 3), np.uint8)
        x0, y0 = max(left, 0), max(top, 0)
        sx, sy = max(-left, 0), max(-top, 0)
        cw, ch = min(640 - x0, w - sx), min(480 - y0, h - sy)
        frame[y0:y0 + ch, x0:x0 + cw] = scaled[sy:sy + ch, sx:sx + cw]

        # The watcher's eye points: YuNet on the frame shrunk four times, the biggest face.
        small = frame.reshape(120, 4, 160, 4, 3).mean(axis=(1, 3)).round().astype(np.uint8)
        _, faces = detector.detect(small)
        if faces is None or not len(faces):
            continue
        face = max(faces, key=lambda f: f[2] * f[3])
        ax, ay, bx, by = face[4:8] * 4.0
        if ax > bx:
            ax, ay, bx, by = bx, by, ax, ay
        distance = float(np.hypot(bx - ax, by - ay))
        natural = distance / zoom if natural is None else 0.9 * natural + 0.1 * distance / zoom
        if distance < 22:
            continue

        # MediaPipe's eyes: the aspect ratio of each, and where it is in the watcher's frame.
        ratios, centres = [], []
        for ix in EYES:
            p = points[ix]
            lids = np.linalg.norm(p[1] - p[5]) + np.linalg.norm(p[2] - p[4])
            ratios.append(lids / (2 * np.linalg.norm(p[0] - p[3]) + 1e-6))
            centres.append(p.mean(0) * scale + (left, top))
        first, second = (0, 1) if centres[0][0] < centres[1][0] else (1, 0)
        # The two detectors must mean the same eyes, or the label belongs to another picture.
        if np.hypot(*(centres[first] - (ax, ay))) > 0.3 * distance or np.hypot(*(centres[second] - (bx, by))) > 0.3 * distance:
            continue

        grey = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
        G.append(np.stack([np.stack([square(grey, x, y, size * distance) for x, y in ((ax, ay), (bx, by))]) for size in SIZES]))
        E.append((ratios[first], ratios[second]))
        D.append(distance)
        scores = {c.category_name: c.score for c in seen.face_blendshapes[0]}
        B.append((scores["eyeBlinkLeft"], scores["eyeBlinkRight"]))
    capture.release()
    landmarker.close()
    os.remove(file)
    if len(G) < 200:
        print("skipped (few faces)", key, len(G), "of", frames, flush=True)
        open(skipped, "w").write("few")
        continue
    if os.path.exists(done):
        continue
    np.savez_compressed(done, G=np.array(G, np.uint8), E=np.array(E, np.float32), B=np.array(B, np.float32),
                        D=np.array(D, np.float32), title=video["title"], license=video["license"], artist=video["artist"])
    print(f"done {key}: {len(G)} of {frames} frames kept, eye distance {np.median(D):.0f} px"
          f" (min {np.min(D):.0f}, max {np.max(D):.0f}), EAR median {np.median(E):.3f}", flush=True)
    time.sleep(2)
print("WORKER-DONE", WORKER, flush=True)
