"""The translator in Rust (fusion-candle) against the original, string for string.

    cd rust/candle-models && cargo build --release --example translate_probe
    python3.11 -I rust/candle-models/tools/translator_parity.py [--dir ../roman-urdu-translator] [--probe PATH]

Runs serve.Translator(<dir>/export, device="cpu") the way pytts/pipeline.py does (the translator's folder
first on sys.path) on every input below, to English, to Roman Urdu and with the direction detected, plus
serve.detect_target_language; runs examples/translate_probe on the same; prints every difference and the
time per sentence of each. Exit status 1 when anything differs.
"""

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", HERE.parents[1] / "app" / "target"))

LONG_UR = ("mera naam Ahmed hai aur main Lahore mein rehta hoon aur mere do bhai hain jo Karachi mein "
           "kaam karte hain ")
LONG_EN = ("The committee met on Tuesday to review the budget for the coming year, and after a long "
           "discussion about the costs of the new building, the rising price of fuel and the salaries of "
           "the staff, it decided to postpone the final decision until the next meeting in March. ")

INPUTS = [
    # Roman Urdu
    "wo larki pyari ha", "mera naam Ahmed hai aur main Lahore mein rehta hoon.", "aap kaise hain?",
    "mujhe pani chahiye", "kal hum bazaar jayenge", "yeh kitab bohat achi hai", "tum kahan ja rahe ho?",
    "main ghar ja raha hoon", "us ne kaha ke woh nahi aayega", "kya aap meri madad kar sakte hain?",
    "bhai, ajj bohat garmi hai", "mujhe nahi pata", "hum ne khana kha liya",
    "acha theek hai, phir milte hain", "manager ne kaha ke jaldi office aao", "is saal fasal achi nahi hui",
    "bachay school ja rahe hain", "woh mera dost hai", "kitne paise hain?", "shukriya, aap ka bohat shukriya",
    # English
    "the girl is pretty", "How are you?", "I will call you tomorrow morning.",
    "The meeting has been moved to Friday.", "Please send me the report by email.",
    "We need to discuss the budget for next year.", "My brother lives in Karachi.",
    "It is raining heavily today.", "Where is the nearest hospital?", "Thank you very much for your help.",
    "The children are playing in the garden.", "I don't know what to do.",
    "She bought three apples and two oranges.", "Can you hear me?", "This is a test.",
    # mixed
    "meeting kal hai, please time pe aana", "mera phone charge nahi ho raha", "office mein bohat kaam hai today",
    "yaar, the traffic was so bad aaj", "doctor ne kaha ke medicine time pe lena", "boss ne email bheja hai",
    "main late ho jaunga, sorry", "kya tum ne report submit kar di?",
    # Arabic script (Urdu, and Arabic letters folded to Urdu ones)
    "آپ کیسے ہیں؟", "کتاب میز پر ہے۔", "مجھے پاکستان بہت پسند ہے",
    "میرا نام احمد ہے اور میں لاہور میں رہتا ہوں۔", "یہ 25 سال پرانی بات ہے، کیا آپ کو یاد ہے؟", "شکریہ",
    "۲۵ روپے", "کِتاب‌خانہ", "میں office جا رہا ہوں", "كيف حالك", "ً",
    # empty and blank
    "", "   ", "\t\n", " ", "​", "\x1c",
    # punctuation and numbers
    "123", "3.14159", "!!!", "...", "?", "(+92) 300-1234567", "25 December 2024 ko meeting hai",
    "Rs. 500 ka note", "50% discount", "email: test@example.com",
    # very long (cut to the model's 350 positions) and a pytts-sized 40-word chunk
    LONG_UR * 30, LONG_EN * 8, " ".join(["kal", "subah", "hum", "sab", "log", "ghar", "se", "niklenge"] * 5),
    "مجھے پاکستان بہت پسند ہے " * 40,
    # the tokenizer's own special tokens typed in, other scripts, case
    "[EOS] hello [2UR]", "<unk> [PAD]", "😀 khush raho", "Привет", "你好", "HAI", "Ka",
]
DIRECTIONS = ("en", "ur", "auto")


def python_side(translator_dir):
    sys.path.insert(0, str(translator_dir))
    import serve  # roman-urdu-translator
    engine = serve.Translator(Path(translator_dir) / "export", device="cpu")
    rows = []
    for i, text in enumerate(INPUTS):
        for to in DIRECTIONS:
            t = time.perf_counter()
            out = engine.translate(text, to)
            rows.append({"id": f"{i}:{to}", "out": out, "detect": serve.detect_target_language(text),
                         "ms": (time.perf_counter() - t) * 1000})
    return rows


def rust_side(probe, export):
    lines = [json.dumps({"id": f"{i}:{to}", "text": text, "to": to}, ensure_ascii=False)
             for i, text in enumerate(INPUTS) for to in DIRECTIONS]
    proc = subprocess.run([str(probe), str(export)], input="\n".join(lines) + "\n", capture_output=True,
                          text=True, encoding="utf-8")
    if proc.returncode:
        sys.exit(f"the probe failed: {proc.stderr.strip()}")
    return [json.loads(l) for l in proc.stdout.splitlines() if l.strip()]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", default=str(HERE.parents[3] / "roman-urdu-translator"))
    ap.add_argument("--probe", default=str(TARGET / "release" / "examples" / "translate_probe"))
    ap.add_argument("--save", help="write both sides' outputs here (JSON)")
    args = ap.parse_args()
    rust = rust_side(args.probe, Path(args.dir) / "export")
    py = python_side(args.dir)
    if args.save:
        Path(args.save).write_text(json.dumps({"inputs": INPUTS, "python": py, "rust": rust},
                                              ensure_ascii=False, indent=1), encoding="utf-8")
    differ = 0
    for p, r in zip(py, rust):
        i = int(p["id"].split(":")[0])
        for key in ("out", "detect"):
            if p[key] != r[key] or p["id"] != r["id"]:
                differ += 1
                print(f"DIFFERS {p['id']} {key}: {INPUTS[i][:60]!r}\n  python: {p[key]!r}\n  rust:   {r[key]!r}")
    print(f"{len(py)} translations of {len(INPUTS)} inputs ({', '.join(DIRECTIONS)}) and their detected "
          f"directions: {len(py) * 2 - differ} of {len(py) * 2} the same")
    # time per sentence: the non-blank inputs, to English (what pytts asks for)
    timed = [(p["ms"], r["ms"]) for p, r in zip(py, rust)
             if p["id"].endswith(":en") and INPUTS[int(p["id"].split(":")[0])].strip()]
    pm = sum(t[0] for t in timed) / len(timed) / 1000
    rm = sum(t[1] for t in timed) / len(timed) / 1000
    print(f"seconds per sentence to English ({len(timed)} sentences, CPU): python {pm:.3f}, rust {rm:.3f} "
          f"({pm / rm:.1f}x)")
    sys.exit(1 if differ else 0)


if __name__ == "__main__":
    main()
