"""A small, realistic catalogue for the web/AI tests and for looking at the UI: recordings (real audio when
LibriSpeech clips are around, else tones), Roman Urdu / English transcripts with speakers, named and
unnamed voices with voiceprints, runs with timings, and an AI note.

  python tests/demo_catalog.py /tmp/demo     -> /tmp/demo/home/pytts.db + /tmp/demo/media/*.wav
"""

import asyncio
import json
import os
import sys
import time
from pathlib import Path

import numpy as np
import soundfile as sf

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

LINES = {
    "launch": [("Hina", "Tariq sahab aaj shaam ko khana jaldi khayenge, Rashid sahab aa rahe hain"),
               ("Ali", "theek hai hina, main dukaan se doodh aur anday le aaunga"),
               ("Hina", "aur Sara ko bhi bata dena ke launch party ka card aa gaya hai"),
               ("Sara", "mujhe pata hai, card bohat khoobsurat hai, Lahore wale ghar ka pata likha hai"),
               ("Ali", "party agle mahine pandrah tareekh ko hai na"),
               ("Hina", "haan, aur humein tickets bhi book karni hain Lahore ke liye")],
    "work": [("Ali", "let's go through the budget for the house renovation before Friday"),
             ("Bilal", "the contractor quoted twelve lakh for the kitchen and bathroom"),
             ("Ali", "that is more than we planned, can we ask for a second quote"),
             ("Bilal", "yes, I will call Khan sahab tomorrow and send you the numbers"),
             ("Ali", "and the car payment is due on the first, remind me on Thursday"),
             ("Bilal", "noted, action items: second quote, car payment reminder")],
    "call": [("Sara", "hello Ali, Lahore pohanch gayi hoon, flight theek thi"),
             ("Ali", "shukar hai, ghar ka kya haal hai, renovation shuru hui"),
             ("Sara", "haan kitchen ka kaam chal raha hai, Khan sahab ne kaha do hafte lagenge"),
             ("Ali", "acha, budget ka khayal rakhna, twelve lakh se zyada nahi"),
             ("Sara", "bilkul, aur party ki tayyari bhi ho rahi hai")],
}
FILES = [("2024-03-02 Launch planning.wav", "launch", "2024-03-02T19:30:00", "roman-urdu"),
         ("2024-04-15 Budget meeting.wav", "work", "2024-04-15T10:00:00", "english"),
         ("2024-05-20 Call from Lahore.wav", "call", "2024-05-20T21:10:00", "roman-urdu"),
         ("2024-06-01 Launch planning 2.wav", "launch", "2024-06-01T20:00:00", "roman-urdu"),
         ("2023-11-11 Budget review.wav", "work", "2023-11-11T09:00:00", "english")]
VOICE_SEED = {"Hina": 1, "Ali": 2, "Sara": 3, "Bilal": 4}


def speech_bank():
    meta = Path(os.environ.get("PYTTS_TEST_SPEECH", "/tmp/pytts_test_speech")) / "meta.json"
    if not meta.is_file():
        return None
    items = json.loads(meta.read_text())
    return [sf.read(meta.parent / it["file"], dtype="float32")[0] for it in items]


def render(lines, bank, rng, sr=16000, reps=6):
    """Audio + segment times: each line is a clip (or a tone), repeated to make a few minutes."""
    parts, segs, t = [], [], 0.0
    for r in range(reps):
        for i, (who, text) in enumerate(lines):
            if bank:
                x = bank[(VOICE_SEED[who] * 7 + i + r) % len(bank)]
            else:
                n = int(sr * (2.0 + (i % 3)))
                x = (0.2 * np.sin(2 * np.pi * (220 + 40 * VOICE_SEED[who]) * np.arange(n) / sr)).astype(np.float32)
            gap = np.zeros(int(sr * rng.uniform(0.3, 1.2)), np.float32)
            segs.append((round(t, 2), round(t + len(x) / sr, 2), who, text if r == 0 else f"{text} ({r + 1})"))
            parts += [x, gap]
            t += (len(x) + len(gap)) / sr
    return np.concatenate(parts), segs


async def build(dest: Path) -> Path:
    os.environ["PYTTS_HOME"] = str(dest / "home")
    from pytts.store import Store, media_date  # noqa: F401  (after PYTTS_HOME)
    from pytts import catalog as C
    media_dir = dest / "media"
    media_dir.mkdir(parents=True, exist_ok=True)
    (dest / "home").mkdir(parents=True, exist_ok=True)
    db = dest / "home" / "pytts.db"
    if db.exists():
        db.unlink()
    store = await Store(str(db)).open()
    rng = np.random.default_rng(1)
    bank = speech_bank()
    centroids = {name: rng.normal(size=192).astype(np.float32) for name in VOICE_SEED}
    try:
        for name, kind, date, lang in FILES:
            path = media_dir / name
            audio, segs = render(LINES[kind], bank, rng)
            sf.write(path, audio, 16000, subtype="PCM_16")
            ts = time.mktime(time.strptime(date, "%Y-%m-%dT%H:%M:%S"))
            os.utime(path, (ts, ts))
            st = path.stat()
            info = {"duration": len(audio) / 16000, "codec": "pcm_s16le", "sample_rate": 16000, "channels": 1,
                    "format_name": "wav", "created": date + "Z"}
            mid = await store.upsert_media(path, {"size": st.st_size, "mtime_ns": st.st_mtime_ns, "birthtime": None},
                                           info, f"key-{name}")
            people = list(dict.fromkeys(w for _, _, w, _ in segs))
            labels = {p: f"S{i + 1}" for i, p in enumerate(people)}
            await store.save_result(mid, None, kind="ok", status=f"transcribed ({lang})", language=lang, model="demo",
                                    timings={"decode": 1.2, "quality": 0.4, "prepare": 3.1, "speech_check": 6.0,
                                             "whisper": 41.0, "voiceprints": 5.5},
                                    transcript="\n".join(s[3] for s in segs), source="run", voice_model="demo")
            await store.save_segments(mid, [(a, b, text) for a, b, _, text in segs], [labels[w] for _, _, w, _ in segs],
                                      [lang] * len(segs))
            from pytts import text as T  # the files a run leaves next to a recording (txt, srt, dialog)
            plain = [(a, b, text) for a, b, _, text in segs]
            Path(str(path) + ".transcription.txt").write_text("\n".join(t for *_, t in plain) + "\n")
            Path(str(path) + ".transcription.srt").write_text(T.to_srt(plain))
            Path(str(path) + ".transcription.dialog.txt").write_text(T.to_dialog(plain, [labels[w] for _, _, w, _ in segs]))
            speakers = {}
            for p in people:
                secs = sum(b - a for a, b, w, _ in segs if w == p)
                speakers[labels[p]] = {"seconds": secs, "turns": sum(1 for *_, w, _t in segs if w == p),
                                       "centroid": centroids[p] + rng.normal(scale=0.05, size=192)}
            windows = [(a, b, labels[w], centroids[w] + rng.normal(scale=0.1, size=192)) for a, b, w, _ in segs]
            await store.save_voice(mid, "demo", speakers, windows, [(a, b, labels[w]) for a, b, w, _ in segs])
            sp_rows = await store._all("SELECT id, label FROM speakers WHERE media_id = ?", (mid,))
            for row in sp_rows:
                person = next(p for p, lab in labels.items() if lab == row["label"])
                if person in ("Ali", "Sara", "Hina"):
                    await store.name_speakers(person, [row["id"]])
        await store.group_speakers(None, 0.70)  # Bilal becomes "Unknown 1"
        for i, (secs, hours, x, busy) in enumerate([(600, 0.4, 2.4, 61.0), (900, 0.9, 3.6, 78.5), (420, 0.5, 4.3, 92.0)]):
            rid = await store.begin_run({"demo": True})
            await store.end_run(rid, {"files": 3 + i, "ok": 3 + i, "failed": 0, "seconds": secs, "audio_hours": hours,
                                      "x_realtime": x, "gpu_busy_pct": busy})
        await C.save_doc(store, 1, "workflow", "Summary - 2024-03-02 Launch planning.wav",
                         "## Overview\nLaunch planning: Hina plans the evening; the launch party card arrived [#1 @ 00:00:09].\n\n"
                         "## Action items\n- Ali - buy milk and eggs [#1 @ 00:00:04]\n- Book tickets to Lahore",
                         "summary", "", "demo-model", {"calls": 2})
    finally:
        await store.close()
    return db


if __name__ == "__main__":
    out = Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/demo")
    print(asyncio.run(build(out)))
