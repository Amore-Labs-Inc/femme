"""FEMME dictation: Odesa-1 Mini behind one local HTTP endpoint.

POST /transcribe with a wav file as the body answers {"text": "..."}; GET /health answers
{"ok": true} once the model is loaded. Started and stopped by the desktop's Dictation switch.

  python server.py <model dir> [port] [16|8]

16 (default) is the published weights: about 3.9 GB of VRAM and 0.7 s for a 6 s clip on an
RTX 4050. 8 is bitsandbytes 8-bit: 2.3 GB, but 2.8 s for the same clip.
"""
import json
import sys
import tempfile
from http.server import BaseHTTPRequestHandler, HTTPServer

import torch
from transformers import AutoModelForMultimodalLM, AutoProcessor, BitsAndBytesConfig

model_dir = sys.argv[1]
port = int(sys.argv[2]) if len(sys.argv) > 2 else 8177
bits = sys.argv[3] if len(sys.argv) > 3 else "16"

how = (
    {"quantization_config": BitsAndBytesConfig(load_in_8bit=True)}
    if bits == "8"
    else {"dtype": torch.bfloat16}
)
processor = AutoProcessor.from_pretrained(model_dir)
model = AutoModelForMultimodalLM.from_pretrained(model_dir, device_map="cuda", **how).eval()


def transcribe(wav: bytes) -> str:
    with tempfile.NamedTemporaryFile(suffix=".wav") as f:
        f.write(wav)
        f.flush()
        inputs = processor.apply_transcription_request(audio=f.name).to(model.device, model.dtype)
    with torch.inference_mode():
        out = model.generate(**inputs, max_new_tokens=512, do_sample=False)
    new = out[:, inputs["input_ids"].shape[1] :]
    return processor.decode(new, return_format="transcription_only")[0].strip()


class Handler(BaseHTTPRequestHandler):
    def answer(self, code: int, body: dict) -> None:
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self) -> None:
        self.answer(200, {"ok": True})

    def do_POST(self) -> None:
        try:
            wav = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            self.answer(200, {"text": transcribe(wav)})
        except Exception as e:  # the desktop shows it; the server stays up
            self.answer(500, {"error": str(e)})

    def log_message(self, *_: object) -> None:
        pass


print("ready", flush=True)
HTTPServer(("127.0.0.1", port), Handler).serve_forever()
