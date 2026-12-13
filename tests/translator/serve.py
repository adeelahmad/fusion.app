"""roman-urdu-translator stand-in.
FAKE_TRANSLATOR_CRASH_ONCE=<flagfile>  first translate() call kills its process (pool crash)
text containing CRASHME                kills the process every time (a genuinely bad input)
FAKE_TRANSLATOR_LOG=<file>             one line per model load / per translate call"""
import json
import os
import time

UR = {"hai", "haan", "bhai", "yeh", "woh", "nahi", "theek", "hum", "main", "aap", "ko", "ne", "jo",
      "baat", "kal", "karte", "hain", "phir", "tha", "bataya"}


def _log(**kw):
    if os.environ.get("FAKE_TRANSLATOR_LOG"):
        with open(os.environ["FAKE_TRANSLATOR_LOG"], "a") as f:
            f.write(json.dumps({"pid": os.getpid(), **kw}) + "\n")


class Translator:
    def __init__(self, export_dir, device="cpu"):
        _log(event="load", device=device)

    def translate(self, text, tgt):
        flag = os.environ.get("FAKE_TRANSLATOR_CRASH_ONCE")
        if flag and not os.path.exists(flag):
            open(flag, "w").close()
            os._exit(3)
        if "CRASHME" in text:
            os._exit(3)
        time.sleep(float(os.environ.get("FAKE_TRANSLATOR_DELAY", "0")))
        _log(event="translate", text=text)
        return "EN<" + text + ">"


def detect_target_language(text):
    words = set(w.strip(".,?!").lower() for w in text.split())
    return "en" if words & UR else "ur"
