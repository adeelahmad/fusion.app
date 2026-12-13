"""Voices: CAM++ voiceprints (ONNX), speaker clustering into turns, and the pyannote alternative.

CAM++ is the model audiosift settled on (2.2x faster than ResNet34 at equal accuracy). On real
LibriSpeech voices with 3 s windows: same speaker 0.71 +/- 0.10 cosine, different 0.13 +/- 0.11,
EER 1.2% at 0.36. Embeddings are computed on the prepared (denoised + levelled) audio, and search
queries go through the same chain, so both sides of a comparison are processed alike.
"""

import logging
import os
import urllib.parse
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

logger = logging.getLogger("pytts")

MODEL_REPO = "csukuangfj/speaker-embedding-models"
MODEL_FILE = "wespeaker_en_voxceleb_CAM++.onnx"
MODEL_ID = "wespeaker-voxceleb-campplus"
SR = 16000
WIN_S, HOP_S, MIN_WIN_S = 3.0, 1.5, 1.0
STORE_EVERY = 2          # every 2nd window (3 s spacing) goes into the voice index
CLUSTER_SIM = 0.5        # a window joins a speaker at this cosine to its centroid
MERGE_SIM = 0.6          # two speakers this alike are one
MIN_SHARE = 0.03         # smaller speakers fold into their nearest neighbour
MATCH_SIM = 0.45         # search: a voice "matches" from this cosine (EER point on LibriSpeech: 0.36)
MIN_RMS_DB = -50.0       # windows quieter than this carry no voice


def download(url: str, dest: Path) -> Path:
    from .provision import fetch
    logger.warning("downloading %s", url)
    return fetch(url, dest, lambda m: logger.warning("%s", m))


def hf_file(repo: str, name: str, cache: Path) -> Path:
    dest = cache / "models" / name
    if dest.is_file() and dest.stat().st_size > 100_000:
        return dest
    return download(f"https://huggingface.co/{repo}/resolve/main/{urllib.parse.quote(name)}", dest)


def ensure_model(path: str, cache: Path) -> Path:
    if path:
        p = Path(path).expanduser()
        if not p.is_file():
            raise FileNotFoundError(f"voice_model not found: {p}")
        return p
    return hf_file(MODEL_REPO, MODEL_FILE, cache)


# --------------------------------------------------------------------------- #
# Features + embedder
# --------------------------------------------------------------------------- #
_BANKS = None


def _mel_banks():
    import numpy as np
    global _BANKS
    if _BANKS is None:
        def mel(f):
            return 1127.0 * np.log(1.0 + f / 700.0)
        nfft, bins = 512, 80
        lo, hi = mel(20.0), mel(SR / 2)
        delta = (hi - lo) / (bins + 1)
        m = mel(np.arange(nfft // 2) * SR / nfft)
        left = lo + np.arange(bins)[:, None] * delta
        w = np.maximum(0, np.minimum((m - left) / delta, (left + 2 * delta - m) / delta))
        _BANKS = np.pad(w, ((0, 0), (0, 1))).T.astype(np.float64)  # [257, 80]
    return _BANKS


def fbank(x):
    """Kaldi-compatible 80-bin log fbank (hamming, 25/10 ms, no dither), mean-normalised, as WeSpeaker
    trains CAM++. Matches kaldi_native_fbank to 1e-4."""
    import numpy as np
    x = np.asarray(x, dtype=np.float64) * 32768.0
    flen, shift = 400, 160
    n = 1 + (len(x) - flen) // shift
    if n <= 0:
        return np.zeros((0, 80), np.float32)
    idx = np.arange(flen)[None, :] + shift * np.arange(n)[:, None]
    fr = x[idx]
    fr = fr - fr.mean(axis=1, keepdims=True)
    fr = np.concatenate([fr[:, :1] * 0.03, fr[:, 1:] - 0.97 * fr[:, :-1]], axis=1)
    fr *= 0.54 - 0.46 * np.cos(2 * np.pi * np.arange(flen) / (flen - 1))
    feats = np.log(np.maximum((np.abs(np.fft.rfft(fr, 512)) ** 2) @ _mel_banks(), np.finfo(np.float32).eps))
    return (feats - feats.mean(axis=0, keepdims=True)).astype(np.float32)


class Embedder:
    def __init__(self, model_path: Path, device: str = "cpu", threads: int = 1):
        import onnxruntime as ort
        from .settings import ort_providers
        so = ort.SessionOptions()
        so.intra_op_num_threads = max(1, threads)
        so.inter_op_num_threads = 1
        self.sess = ort.InferenceSession(str(model_path), so, providers=ort_providers(device))
        self.input = self.sess.get_inputs()[0].name
        self.dim = int(self.sess.get_outputs()[0].shape[-1])

    def embed(self, clips: Sequence, batch: int = 32):
        """float32 [-1, 1] 16 kHz clips -> [N, dim] L2-normalised voiceprints."""
        import numpy as np
        feats = [fbank(c) for c in clips]
        out = np.zeros((len(feats), self.dim), np.float32)
        by_len: Dict[int, List[int]] = {}
        for i, f in enumerate(feats):
            if len(f):
                by_len.setdefault(len(f), []).append(i)
        for _, idx in by_len.items():
            for k in range(0, len(idx), batch):
                part = idx[k:k + batch]
                e = self.sess.run(None, {self.input: np.stack([feats[i] for i in part])})[0]
                out[part] = e / np.maximum(np.linalg.norm(e, axis=1, keepdims=True), 1e-9)
        return out


_EMBEDDER: Optional[Embedder] = None


def embedder(model_path: Path, device: str, threads: int) -> Embedder:
    global _EMBEDDER
    if _EMBEDDER is None:
        _EMBEDDER = Embedder(model_path, device, threads)
    return _EMBEDDER


# --------------------------------------------------------------------------- #
# Windows, clustering, turns
# --------------------------------------------------------------------------- #
def voice_windows(spans: Optional[Sequence[Tuple[int, int]]], total: int) -> List[Tuple[int, int]]:
    """Fixed 3 s windows (1.5 s hop) inside each speech span; a 1-3 s span is one window."""
    win, hop, min_len = int(WIN_S * SR), int(HOP_S * SR), int(MIN_WIN_S * SR)
    out: List[Tuple[int, int]] = []
    for a, b in (spans if spans is not None else [(0, total)]):
        b = min(b, total)
        if b - a < min_len:
            continue
        if b - a <= win:
            out.append((a, b))
            continue
        s = a
        while s + win <= b:
            out.append((s, s + win))
            s += hop
        if b - out[-1][1] >= hop // 2:
            out.append((b - win, b))
    return out


def _norm(v):
    import numpy as np
    return v / max(float(np.linalg.norm(v)), 1e-9)


def _centroids(E, labels):
    import numpy as np
    keys = sorted(set(int(l) for l in labels))
    C = np.stack([_norm(E[labels == k].mean(axis=0)) for k in keys])
    remap = {k: i for i, k in enumerate(keys)}
    return C, np.array([remap[int(l)] for l in labels])


def cluster(E, sim: float = CLUSTER_SIM, merge: float = MERGE_SIM, min_share: float = MIN_SHARE):
    """Speakers from time-ordered window voiceprints: online pass, k-means refinement, merge of
    near-identical speakers, tiny clusters folded into their nearest, then a 3-window majority vote."""
    import numpy as np
    n = len(E)
    if n == 0:
        return np.zeros(0, int)
    cents, counts, labels = [E[0].copy()], [1], np.zeros(n, int)
    for i in range(1, n):
        s = np.stack(cents) @ E[i]
        j = int(s.argmax())
        if s[j] >= sim:
            labels[i] = j
            cents[j] = _norm(cents[j] * counts[j] + E[i])
            counts[j] += 1
        else:
            cents.append(E[i].copy())
            counts.append(1)
            labels[i] = len(cents) - 1
    C, labels = _centroids(E, labels)
    for _ in range(5):
        C, labels = _centroids(E, (E @ C.T).argmax(axis=1))
    while len(C) > 1:
        S = C @ C.T
        np.fill_diagonal(S, -1)
        i, j = np.unravel_index(int(S.argmax()), S.shape)
        if S[i, j] < merge:
            break
        labels[labels == j] = i
        C, labels = _centroids(E, labels)
    counts = np.bincount(labels, minlength=len(C))
    small = counts < max(2, min_share * n)
    if small.any() and (~small).any():
        big = np.flatnonzero(~small)
        for i in np.flatnonzero(np.isin(labels, np.flatnonzero(small))):
            labels[i] = big[int((C[big] @ E[i]).argmax())]
        C, labels = _centroids(E, labels)
    if n >= 3:
        sm = labels.copy()
        for i in range(1, n - 1):
            if labels[i - 1] == labels[i + 1] != labels[i]:
                sm[i] = labels[i - 1]
        labels = sm
    order = list(dict.fromkeys(int(l) for l in labels))  # first appearance -> S1, S2, ...
    return np.array([order.index(int(l)) for l in labels])


def turns_from_windows(windows: Sequence[Tuple[int, int]], labels: Sequence[int]) -> List[Tuple[int, int, int]]:
    """Each window owns the middle hop of itself (whole span edges at span ends); same-label
    neighbours closer than 0.3 s merge into one turn."""
    hop, gap = int(HOP_S * SR), int(0.3 * SR)
    cores = []
    for i, ((a, b), lab) in enumerate(zip(windows, labels)):
        c = (a + b) // 2
        s = a if i == 0 or windows[i - 1][1] <= a else max(a, c - hop // 2)
        e = b if i + 1 == len(windows) or windows[i + 1][0] >= b else min(b, c + hop // 2)
        cores.append([s, e, int(lab)])
    out: List[List[int]] = []
    for s, e, lab in cores:
        if out and out[-1][2] == lab and s - out[-1][1] <= gap:
            out[-1][1] = max(out[-1][1], e)
        else:
            out.append([s, e, lab])
    return [tuple(t) for t in out]  # type: ignore[misc]


def assign_speakers(segs: Sequence[Tuple[Optional[float], Optional[float], str]],
                    turns: Sequence[Tuple[float, float, str]], reach: float = 2.0) -> List[Optional[str]]:
    """Speaker of each segment: most overlap with its turns, else the nearest turn within `reach` s."""
    out: List[Optional[str]] = []
    for s, e, _ in segs:
        if s is None or e is None or not turns:
            out.append(None)
            continue
        overlap: Dict[str, float] = {}
        for ts, te, lab in turns:
            o = min(e, te) - max(s, ts)
            if o > 0:
                overlap[lab] = overlap.get(lab, 0.0) + o
        if overlap:
            out.append(max(overlap, key=overlap.get))
            continue
        mid = (s + e) / 2
        dist, lab = min((min(abs(mid - ts), abs(mid - te)), lab) for ts, te, lab in turns)
        out.append(lab if dist <= reach else None)
    return out


# --------------------------------------------------------------------------- #
# pyannote (optional, better turn boundaries and overlaps; needs its HF terms accepted)
# --------------------------------------------------------------------------- #
_PYANNOTE = None


def pyannote_turns(audio, model: str, device: str) -> List[Tuple[int, int, str]]:
    global _PYANNOTE
    import torch
    from .settings import torch_device
    if _PYANNOTE is None:
        from pyannote.audio import Pipeline
        token = os.environ.get("HF_TOKEN") or os.environ.get("HUGGINGFACE_TOKEN")
        try:
            pipe = Pipeline.from_pretrained(model, token=token)
        except TypeError:  # pyannote < 4
            pipe = Pipeline.from_pretrained(model, use_auth_token=token)
        if pipe is None:
            raise RuntimeError(f"can't load {model}: accept its terms on huggingface.co and set HF_TOKEN")
        pipe.to(torch.device(torch_device(device)))
        _PYANNOTE = pipe
    out = _PYANNOTE({"waveform": torch.from_numpy(audio[None, :]), "sample_rate": SR})
    ann = getattr(out, "exclusive_speaker_diarization", None) or getattr(out, "speaker_diarization", None) or out
    return [(int(seg.start * SR), int(seg.end * SR), str(lab)) for seg, _, lab in ann.itertracks(yield_label=True)]


# --------------------------------------------------------------------------- #
# Worker entry point
# --------------------------------------------------------------------------- #
def voiceprint(wav: str, spans: Optional[List[Tuple[int, int]]], model_path: str, device: str, threads: int,
               backend: str = "windows", pyannote_model: str = "") -> Dict[str, Any]:
    """Voiceprints and speaker turns for a prepared 16 kHz file (prepared-audio samples).
    backend: windows (CAM++ clustering) | pyannote (its turns, CAM++ prints for search)."""
    import numpy as np
    import soundfile as sf
    audio, sr = sf.read(wav, dtype="float32")
    if audio.ndim > 1:
        audio = audio.mean(axis=1)
    windows = voice_windows(spans, len(audio))
    keep = []
    for a, b in windows:
        seg = audio[a:b]
        if len(seg) and 10 * np.log10(float(np.mean(seg ** 2)) + 1e-12) > MIN_RMS_DB:
            keep.append((a, b))
    windows = keep
    result: Dict[str, Any] = {"model": MODEL_ID, "backend": backend, "windows": [], "labels": [], "turns": [],
                              "embs": np.zeros((0, 0), np.float16), "note": ""}
    if not windows:
        return result
    E = embedder(Path(model_path), device, threads).embed([audio[a:b] for a, b in windows])
    labels = None
    turns: List[Tuple[int, int, str]] = []
    if backend == "pyannote":
        try:
            pturns = pyannote_turns(audio, pyannote_model, device)
            names = list(dict.fromkeys(lab for _, _, lab in pturns))
            labels = []
            for a, b in windows:
                ov = {}
                for ts, te, lab in pturns:
                    o = min(b, te) - max(a, ts)
                    if o > 0:
                        ov[lab] = ov.get(lab, 0) + o
                labels.append(names.index(max(ov, key=ov.get)) if ov else -1)
            labels = np.array(labels)
            if (labels < 0).all():
                raise RuntimeError("pyannote found no speech")
            if (labels < 0).any():  # windows pyannote left out join the nearest of its speakers
                C, _ = _centroids(E[labels >= 0], labels[labels >= 0])
                known = sorted(set(labels[labels >= 0].tolist()))
                for i in np.flatnonzero(labels < 0):
                    labels[i] = known[int((C @ E[i]).argmax())]
            order = list(dict.fromkeys(int(l) for l in labels))
            labels = np.array([order.index(int(l)) for l in labels])
            relabel = {names[o]: f"S{i + 1}" for i, o in enumerate(order)}
            turns = [(a, b, relabel[lab]) for a, b, lab in pturns if lab in relabel]
        except Exception as e:  # missing package, gated model, no token: fall back to clustering
            result["note"] = f"pyannote unavailable ({type(e).__name__}: {str(e)[:120]}); used CAM++ clustering"
            result["backend"] = "windows"
            labels = None
    if labels is None:
        labels = cluster(E)
        turns = [(a, b, f"S{lab + 1}") for a, b, lab in turns_from_windows(windows, labels)]
    result.update(windows=windows, labels=[f"S{int(l) + 1}" for l in labels], turns=turns,
                  embs=E.astype(np.float16), dim=int(E.shape[1]))
    return result


def centroids(embs, labels: Sequence[str]) -> Dict[str, Any]:
    import numpy as np
    E = np.asarray(embs, dtype=np.float32)
    out = {}
    for lab in dict.fromkeys(labels):
        m = np.array([l == lab for l in labels])
        out[lab] = _norm(E[m].mean(axis=0)).astype(np.float32)
    return out
