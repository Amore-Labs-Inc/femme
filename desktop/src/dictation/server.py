"""FEMME dictation: Duyu-small (Turkish and English, on the CPU) behind one local HTTP endpoint.

POST /transcribe with a 16 kHz mono wav as the body answers {"text": "..."}; GET /health answers
{"ok": true, "pid": ...} once the model is loaded: the pid tells FEMME that it is its own server
that answers and not another program on the port. Started by install.py with the Python it set up, as one
program: engine.py, then this.

  python -c <engine.py + server.py> <model dir> <port> <int8|q4|fp32> <tr|en|mix|auto>
"""
import json  # noqa: E402 (engine.py is above)
import os
import struct
import sys
import time
import urllib.request
from http.client import HTTPException
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

model_dir, port, quant, lang = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]


def samples(wav: bytes):
    """The sound of a wav as pw-record writes it, float32 from -1 to 1."""
    if wav[:4] != b"RIFF" or wav[8:12] != b"WAVE":
        raise ValueError("not a wav file")
    at, kind = 12, None
    while at + 8 <= len(wav):
        name, size = struct.unpack_from("<4sI", wav, at)
        at += 8
        if name == b"fmt " and at + 16 <= len(wav):
            tag, channels, rate, _, _, bits = struct.unpack_from("<HHIIHH", wav, at)
            if tag == 0xFFFE and size >= 26 and at + 26 <= len(wav):  # extensible: the real tag is inside
                tag = struct.unpack_from("<H", wav, at + 24)[0]
            kind = (tag, channels, rate, bits)
        elif name == b"data":
            if kind != (1, 1, SAMPLE_RATE, 16):
                raise ValueError(f"the recording is not 16 kHz mono 16-bit: {kind}")
            # a recorder that was cut off leaves the length at 0 or too long: take what is there
            data = wav[at : at + size] if size else wav[at:]
            data = data[: len(data) // 2 * 2]
            return np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768.0
        at += size + size % 2
    raise ValueError("the wav has no sound in it")


def transcribe(wav: bytes) -> str:
    sound = samples(wav)
    return model.transcribe(sound).strip() if sound.any() else ""


class Handler(BaseHTTPRequestHandler):
    timeout = 10  # each caller has a thread; one that says nothing does not keep it

    def answer(self, code: int, body: dict) -> None:
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self) -> None:
        self.answer(200, {"ok": True, "pid": os.getpid()})

    def do_POST(self) -> None:
        try:
            wav = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            self.answer(200, {"text": transcribe(wav)})
        except Exception as e:  # the desktop shows it; the server stays up
            self.answer(500, {"error": str(e)})

    def log_message(self, *_: object) -> None:
        pass


def taken() -> None:
    """Says who has the port, by the answer to /health. Nothing else is ever sent there."""
    who = f"another program has port {port}"
    try:
        straight = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with straight.open(f"http://127.0.0.1:{port}/health", timeout=3) as r:
            health = json.loads(r.read(1000))
        if health == {"ok": True}:  # FEMME's server until 2026-12: no pid, and it outlived a crash
            who = "Odesa, the old speech model, was left running (restarting the computer ends it)"
        elif isinstance(health, dict) and "pid" in health:
            who = "dictation is on in a second FEMME"
    except (OSError, ValueError, HTTPException):
        pass
    print(f"femme: {who}", flush=True)
    sys.exit(1)


# The port is taken before the model is loaded and listened on after it: a port in use is said soon,
# and nothing answers /health before the model can. A FEMME that is just closing gets 5 s to let go.
http = ThreadingHTTPServer(("127.0.0.1", port), Handler, bind_and_activate=False)
for left in range(10, -1, -1):
    try:
        http.server_bind()
        break
    except OSError:
        if not left:
            taken()
        time.sleep(0.5)

print("now: loading the speech model", flush=True)
model = DuyuSmall(
    model_dir,
    quant=quant,
    threads=min(4, os.cpu_count() or 1),
    lang=None if lang == "auto" else lang,
)
model.transcribe(np.zeros(SAMPLE_RATE, np.float32))  # the first run is the slowest: not the user's
try:
    http.server_activate()
except OSError:  # two that started together can both bind; only one can listen
    taken()
print("ready", flush=True)
http.serve_forever()
