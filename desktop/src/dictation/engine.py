"""The Duyu-small speech engine: log-mel features, the ONNX graphs and the beam search, in numpy.

From the `duyu_small` package of https://huggingface.co/KaanAydinli/Duyu-small at revision
a9aa7975 (audio.py, features.py, decode.py, model.py), by Kaan Aydinli, Apache License 2.0. Kept
here so that FEMME runs no code it downloads. Changed: one file instead of four; the parts that
read audio files, call ffmpeg or look for the model's folder are left out.

server.py comes after this text in the same program (see SERVER in dictation.rs).
"""
import json
import time
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import onnxruntime as ort
import sentencepiece as spm

SAMPLE_RATE = 16000
TAIL_PAD_S = 0.4          # push-to-talk cuts the last word: trailing silence for the decoder
QUANTS = ("fp32", "int8", "q4")


# --- features -------------------------------------------------------------------
# Log-mel fbank as the model was trained on: Kaldi framing 25 ms / 10 ms, DC removal, pre-emphasis,
# Povey window, 80 mel bins, per-utterance normalization, two frames stacked.
WIN, HOP, NFFT, MELS = 400, 160, 512, 80
EPS = 1.192092955078125e-07


class Fbank:
    def __init__(self, tables: Path):
        z = np.load(tables)
        self.window = z["window"].astype(np.float64)          # (400,)
        self.mel = z["mel"].astype(np.float64)                # (257, 80)

    def __call__(self, wav: np.ndarray) -> np.ndarray:
        """16 kHz float32 waveform in [-1, 1] -> (T', 160) float32."""
        x = np.asarray(wav, dtype=np.float64) * 32768.0
        if x.shape[0] < WIN:
            x = np.pad(x, (0, WIN - x.shape[0]))
        n = (x.shape[0] - WIN) // HOP + 1
        idx = np.arange(WIN)[None, :] + HOP * np.arange(n)[:, None]
        frames = x[idx]                                        # (N, 400)
        frames = frames - frames.mean(1, keepdims=True)
        pre = np.concatenate([frames[:, :1] * (1 - 0.97), frames[:, 1:] - 0.97 * frames[:, :-1]], axis=1)
        spec = np.abs(np.fft.rfft(pre * self.window, n=NFFT)) ** 2       # (N, 257)
        logmel = np.log(np.maximum(spec @ self.mel, EPS))               # (N, 80)
        mean = logmel.mean(0, keepdims=True)
        var = logmel.var(0, ddof=1, keepdims=True) if n > 1 else np.ones_like(mean)
        logmel = (logmel - mean) / np.sqrt(var + 1e-7)
        t = n - n % 2
        return logmel[:t].reshape(t // 2, 2 * MELS).astype(np.float32)


# --- decoding --------------------------------------------------------------------
NEG = -1e30


@dataclass
class Special:
    pad: int
    bos: int
    eos: int
    unk: int
    lang: dict          # name -> id
    style: dict         # name -> id

    @property
    def control(self) -> list[int]:
        return sorted(set(self.lang.values()) | set(self.style.values()))


def log_softmax(x: np.ndarray, axis: int = -1) -> np.ndarray:
    m = x.max(axis=axis, keepdims=True)
    y = x - m
    return y - np.log(np.exp(y).sum(axis=axis, keepdims=True))


def ctc_greedy_ids(logp: np.ndarray, blank: int) -> list[int]:
    """logp (T, V) -> collapsed argmax token ids."""
    ids = logp.argmax(-1)
    out, prev = [], -1
    for t in ids.tolist():
        if t != prev and t != blank:
            out.append(t)
        prev = t
    return out


# --- runaway / silence guards (train/asr/decode.py constants) -----------------
MAX_REPEAT_RUN = 6
RUNAWAY_RATIO = 1.5
RUNAWAY_SLACK = 10
RUNAWAY_SLACK_SHORT = 4
RUNAWAY_SHORT = 8


def runaway_bound(ctc_len: int) -> int:
    slack = RUNAWAY_SLACK_SHORT if ctc_len < RUNAWAY_SHORT else RUNAWAY_SLACK
    return int(RUNAWAY_RATIO * ctc_len + slack)


def is_runaway(seq: list[int], ctc_len: int) -> bool:
    if len(seq) > runaway_bound(ctc_len):
        return True
    for n in (1, 2, 3, 4):
        run = 1
        for i in range(n, len(seq) - n + 1, n):
            if seq[i:i + n] == seq[i - n:i]:
                run += 1
                if run >= MAX_REPEAT_RUN:
                    return True
            else:
                run = 1
    return False


def ctc_nll(logp: np.ndarray, seq: list[int], blank: int) -> float:
    """-log p_CTC(seq | logp) by the forward algorithm (log domain). +inf when
    the sequence cannot be aligned to the frames (longer than the frames allow)."""
    T = logp.shape[0]
    if not seq:
        return float(-logp[:, blank].sum())
    ext = [blank]
    for s in seq:
        ext += [s, blank]
    S = len(ext)
    ext = np.asarray(ext)
    if T < (S + 1) // 2:
        return float("inf")
    # positions that may skip the blank between two different labels
    skip = np.zeros(S, dtype=bool)
    skip[2:] = (ext[2:] != blank) & (ext[2:] != ext[:-2])
    alpha = np.full(S, NEG)
    alpha[0] = logp[0, blank]
    if S > 1:
        alpha[1] = logp[0, ext[1]]
    emit = logp[:, ext]                                   # (T, S)
    for t in range(1, T):
        a1 = np.concatenate([[NEG], alpha[:-1]])
        a2 = np.concatenate([[NEG, NEG], alpha[:-2]])
        a2 = np.where(skip, a2, NEG)
        m = np.maximum(alpha, np.maximum(a1, a2))
        alpha = m + np.log(np.exp(alpha - m) + np.exp(a1 - m) + np.exp(a2 - m)) + emit[t]
    tail = alpha[-1] if S == 1 else np.logaddexp(alpha[-1], alpha[-2])
    return float(-tail) if tail > NEG / 2 else float("inf")


class BeamSearch:
    def __init__(self, run_decoder, sp: Special, max_positions: int):
        """run_decoder(tokens (K, L) int64, h (1, T, d)) -> logits (K, L, V) float32."""
        self.run_decoder = run_decoder
        self.sp = sp
        self.max_positions = max_positions

    def __call__(self, h: np.ndarray, ctc_logp: np.ndarray, beam: int = 5, lang: str | None = "mix",
                 style: str = "cased", ctc_weight: float = 0.3, alpha: float = 1.0) -> tuple[str, list[int]]:
        """One utterance: h (1, T, d), ctc_logp (T, V). Returns (token ids, language id used)."""
        sp = self.sp
        T, V = ctc_logp.shape
        ctc_seq = ctc_greedy_ids(ctc_logp, sp.pad)
        max_len = int(min(self.max_positions - 4, 8 + T // 3))
        if ctc_weight > 0:
            max_len = min(max_len, runaway_bound(len(ctc_seq)))
        K = beam
        n_prefix = 3
        control = np.asarray(sp.control)
        lang_ids = np.asarray(sorted(sp.lang.values()))
        tokens = np.full((K, 1), sp.bos, dtype=np.int64)
        scores = np.full(K, NEG); scores[0] = 0.0
        finished = np.zeros(K, dtype=bool)
        for t in range(max_len + n_prefix - 1):
            logits = self.run_decoder(tokens, h)[:, -1].astype(np.float32)      # (K, V)
            logp = log_softmax(logits)
            if t == 0:
                keep = np.full(V, NEG)
                keep[lang_ids if lang is None else [sp.lang[lang]]] = 0.0
                logp = logp + keep
            elif t == 1:
                forced = np.full_like(logp, NEG)
                forced[:, sp.style[style]] = 0.0
                logp = forced
            else:
                logp[:, sp.pad] = NEG
                logp[:, sp.bos] = NEG
                logp[:, control] = NEG
            if finished.any():
                logp[finished] = NEG
                logp[finished, sp.eos] = 0.0
            cand = (scores[:, None] + logp).reshape(-1)
            top = np.argpartition(-cand, K - 1)[:K]
            top = top[np.argsort(-cand[top])]
            beam_idx, tok_idx = top // V, top % V
            tokens = np.concatenate([tokens[beam_idx], tok_idx[:, None]], axis=1)
            finished = finished[beam_idx] | (tok_idx == sp.eos)
            scores = cand[top]
            if t >= n_prefix and finished.all():
                break
        return self._finalize(tokens, scores, ctc_logp, ctc_seq, ctc_weight, alpha, n_prefix)

    def _finalize(self, tokens, scores, ctc_logp, ctc_seq, ctc_weight, alpha, n_prefix):
        sp = self.sp
        K = tokens.shape[0]
        hyps, lens = [], np.zeros(K)
        for k in range(K):
            seq = tokens[k, n_prefix:].tolist()
            if sp.eos in seq:
                seq = seq[:seq.index(sp.eos)]
            hyps.append(seq)
            lens[k] = len(seq) + 1
        total = scores.astype(np.float64).copy()
        if ctc_weight > 0:
            nll = np.asarray([ctc_nll(ctc_logp, s, sp.pad) for s in hyps])
            total = (1 - ctc_weight) * total - ctc_weight * nll
        total = np.where(np.isfinite(total), total / np.maximum(lens, 1) ** alpha, -np.inf)
        order = np.argsort(-total)
        lang_used = int(tokens[0, 1])
        if ctc_weight > 0:
            if len(ctc_seq) <= 1 and len(hyps[int(order[0])]) > len(ctc_seq) + 1:
                return [], lang_used                                   # silence veto
            for j in order:
                if np.isfinite(total[j]) and not is_runaway(hyps[int(j)], len(ctc_seq)):
                    return hyps[int(j)], int(tokens[int(j), 1])
            return ctc_seq, lang_used                                  # every beam loops: the CTC text
        return hyps[int(order[0])], int(tokens[int(order[0]), 1])


# --- the engine ------------------------------------------------------------------
def chunks(audio: np.ndarray, max_s: float = 25.0, limit_s: float = 30.0, search_s: float = 4.0,
           sr: int = SAMPLE_RATE) -> list[np.ndarray]:
    """<= limit_s: one chunk. Longer: a cut every ~max_s at the lowest-energy
    20 ms frame within +-search_s of the boundary."""
    if len(audio) <= limit_s * sr:
        return [audio]
    frame = sr // 50
    rms = np.sqrt(np.convolve(audio.astype(np.float64) ** 2, np.ones(frame) / frame, mode="same") + 1e-12)
    out, start = [], 0
    while len(audio) - start > limit_s * sr:
        target = start + int(max_s * sr)
        lo = max(start + sr, target - int(search_s * sr))
        hi = min(len(audio) - sr, target + int(search_s * sr))
        cut = lo + int(np.argmin(rms[lo:hi])) if hi > lo else target
        out.append(audio[start:cut])
        start = cut
    out.append(audio[start:])
    return out


class DuyuSmall:
    def __init__(self, path: str | Path, quant: str = "int8", threads: int = 4, beam: int = 5,
                 lang: str | None = "mix", ctc_weight: float = 0.3):
        self.dir = Path(path)
        if quant not in QUANTS:
            raise ValueError(f"quant must be one of {QUANTS}")
        self.quant, self.beam, self.ctc_weight = quant, beam, ctc_weight
        meta = json.loads((self.dir / "engine.json").read_text())
        self.meta = meta
        self.sp = Special(pad=meta["pad"], bos=meta["bos"], eos=meta["eos"], unk=meta["unk"],
                          lang=meta["lang"], style=meta["style"])
        if lang is not None and lang not in self.sp.lang:
            raise ValueError(f"unknown lang {lang!r} (available: {sorted(self.sp.lang)}, None = auto)")
        self.lang = lang
        self.tok = spm.SentencePieceProcessor(model_file=str(self.dir / "spm.model"))
        self.fbank = Fbank(self.dir / "fbank.npz")
        so = ort.SessionOptions()
        so.intra_op_num_threads = int(threads)
        so.log_severity_level = 3
        qdir = self.dir / quant                                 # int8/ q4/ fp32/: one full set of graphs each
        if not qdir.is_dir():
            raise FileNotFoundError(f"{qdir} missing: this package has {[d.name for d in self.dir.iterdir() if d.is_dir() and (d / 'encoder_pass.onnx').exists()]}")
        sess = lambda n: ort.InferenceSession(str(qdir / f"{n}.onnx"), so, providers=["CPUExecutionProvider"])  # noqa: E731
        self.pre, self.pas, self.post = sess("encoder_pre"), sess("encoder_pass"), sess("encoder_post")
        z = np.load(self.dir / "passes.npz")
        self.gates, self.pass_embed = z["gates"].astype(np.float32), z["pass_embed"].astype(np.float32)
        self.dec = None
        if (qdir / "decoder.onnx").exists():
            self.dec = sess("decoder")
            self.search = BeamSearch(self._run_decoder, self.sp, meta["max_positions"])

    # --- graphs -----------------------------------------------------------------
    def encode(self, wav: np.ndarray):
        """-> h (1, T', d) float32, ctc log-probs (T', V) float32"""
        feats = self.fbank(wav)[None]
        x = self.pre.run(None, {"feats": feats})[0]
        for p in range(len(self.gates)):                       # shared refinement passes
            x_in = x
            y = self.pas.run(None, {"x": x_in + self.pass_embed[p][None, None, :]})[0]
            x = y if p == 0 else x_in + self.gates[p] * (y - x_in)
        logp = self.post.run(None, {"x": x})[0]
        return x, logp[0]

    def _run_decoder(self, tokens: np.ndarray, h: np.ndarray) -> np.ndarray:
        # h stays batch 1: the graph broadcasts it over the K beams (cross-attention
        # projections once per step instead of K times; logits identical)
        return self.dec.run(None, {"tokens": tokens.astype(np.int64), "memory": h})[0]

    # --- decoding ---------------------------------------------------------------
    def decode_ids(self, ids: list[int]) -> str:
        return self.tok.decode([int(i) for i in ids if i not in (self.sp.pad, self.sp.bos, self.sp.eos)
                                and i not in self.sp.control]).strip()

    def transcribe_utterance(self, wav: np.ndarray, mode: str = "auto", lang: str | None = "unset",
                             beam: int | None = None, tail_pad: bool = True) -> str:
        """One utterance (<= ~30 s). mode: auto = attention beam search when the
        package has a decoder, ctc = CTC greedy. tail_pad: 0.4 s of silence after
        the audio (push-to-talk recordings end on the last word); off = the exact
        benchmark numerics."""
        lang = self.lang if lang == "unset" else lang
        x = np.asarray(wav, dtype=np.float32)
        if tail_pad:
            x = np.concatenate([x, np.zeros(int(TAIL_PAD_S * SAMPLE_RATE), np.float32)])
        h, logp = self.encode(x)
        if mode == "ctc" or self.dec is None:
            return self.decode_ids(ctc_greedy_ids(logp, self.sp.pad))
        ids, _ = self.search(h, logp, beam=beam or self.beam, lang=lang, ctc_weight=self.ctc_weight)
        return self.decode_ids(ids)

    def transcribe(self, wav: np.ndarray, mode: str = "auto", lang: str | None = "unset",
                   beam: int | None = None, return_stats: bool = False, tail_pad: bool = True):
        """Any length: long audio is cut into <= 25 s chunks at energy minima."""
        t0 = time.perf_counter()
        parts = chunks(np.asarray(wav, dtype=np.float32))
        texts = [self.transcribe_utterance(p, mode, lang, beam, tail_pad) for p in parts]
        text = " ".join(t for t in texts if t)
        if not return_stats:
            return text
        dt = time.perf_counter() - t0
        secs = len(wav) / SAMPLE_RATE
        return text, {"seconds": round(secs, 2), "infer_s": round(dt, 3), "rtf": round(dt / secs, 4) if secs else None,
                      "chunks": len(parts), "quant": self.quant, "mode": "ctc" if (mode == "ctc" or self.dec is None) else "attn"}
