"""Punjabi in Gurmukhi read off a picture and a scan (ADR-215), with the real app and the real models (downloaded on
first use into the copy's home; or PUNJABI_E2E_MODELS, a models folder that has `ocrs/` and `ocr-scripts/`). The files
are invented, in rust/vision/tests/pictures. Nobody says they are Punjabi:

- both are put in a watched folder and looked at by the built-in workflows by themselves;
- the text read is Punjabi, in the picture its English line stays English, and the scan's lines are in order;
- search finds each file by a Punjabi word, whole or its beginning, and not by one that isn't there.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/punjabi_ocr_e2e.py
Its work is PUNJABI_E2E_WORK, else PARITY_FIXTURES/punjabi-ocr-e2e, removed at the end unless KEEP=1."""
import json
import os
import shutil
import sys
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import sources_e2e as sources  # noqa: E402  (resources(), old())

base.WORK = Path(os.environ.get("PUNJABI_E2E_WORK") or base.FIXTURES / "punjabi-ocr-e2e")
check, until = base.check, base.until
PICTURES = base.ROOT / "rust/vision/tests/pictures"


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    models = os.environ.get("PUNJABI_E2E_MODELS")
    if models and Path(models).is_dir():
        shutil.copytree(models, home / "models", dirs_exist_ok=True)
    inbox = base.WORK / "inbox"
    inbox.mkdir()
    for name in ("punjabi.png", "punjabi-scan.pdf"):
        shutil.copy(PICTURES / name, inbox / name)
        sources.old(inbox / name)
    app = base.App(env, home)
    app.start()
    try:
        st, r = app.api("POST", "/api/watch", {"path": str(inbox), "options": {"kinds": ["image", "document"]}})
        check(st == 200, f"a folder that takes pictures and documents ({st}, {str(r)[:200]})")
        app.api("POST", "/api/watch/scan", {})
        rows = until("both files", lambda: sources.resources(home, str(inbox)), lambda r: len(r) >= 2, 120)
        ids = {Path(r[1]).name: r[0] for r in rows}
        check(len(ids) == 2, f"both files are in the library ({rows})")

        def found(rid, words):
            st, r = app.api("GET", f"/api/resources/results?q={quote(words)}&of=x{rid}")
            # (only the hits: the answer repeats the question)
            return json.dumps(r.get("hits"), ensure_ascii=False) if st == 200 else ""

        for name, first, begins in (("punjabi.png", "ਲਾਹੌਰ", "ਦੁਕਾ"), ("punjabi-scan.pdf", "ਬੱਚਿਆਂ", "ਅਧਿਆ")):
            rid = ids.get(name)
            got = until(f"{name} read", lambda: found(rid, first), lambda t: first in t, 240, 2)
            check(first in got, f"{name}: search finds it by {first} ({got[:200]})")
            check(begins in found(rid, begins), f"{name}: and by the beginning of a word, {begins}")
            check(found(rid, "ਹਵਾਈ") == "[]", f"{name}: and not by a word it doesn't have")
        check("Open 9 to 5" in found(ids["punjabi.png"], "Open"), "the picture's English line is read in English")

        # ਸ਼ is typed as one character on some keyboards and two on others, and both find it
        for typed in ("\u0a36ਾਮ", "\u0a38\u0a3cਾਮ"):
            check(found(ids["punjabi-scan.pdf"], typed) != "[]", f"found by {len(typed)} characters typed for ਸ਼ਾਮ")
            st, r = app.api("GET", f"/api/search/all?q={quote(typed)}")
            check(st == 200 and "punjabi-scan" in json.dumps((r or {}).get("results")), "and on the Search page")

        # the box on the Search page, over everything
        st, r = app.api("GET", f"/api/resources/results?q={quote('ਮੀਟਿੰਗ')}")
        text = json.dumps((r or {}).get("hits"), ensure_ascii=False)
        check(st == 200 and f"x{ids['punjabi-scan.pdf']}" in text, f"a search over every file finds the scan ({text[:300]})")
        st, r = app.api("GET", f"/api/resources/x{ids['punjabi-scan.pdf']}/reader")
        page = json.dumps(r, ensure_ascii=False)
        order = [page.find(w) for w in ("ਚਿੱਠੀ", "ਮੀਟਿੰਗ", "ਕਿਰਪਾ", "ਧੰਨਵਾਦ")]
        check(st == 200 and -1 not in order and order == sorted(order), f"the scan reads in order ({st}, {order})")
    finally:
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if not os.environ.get("KEEP"):
        shutil.rmtree(base.WORK, ignore_errors=True)
    sys.exit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
