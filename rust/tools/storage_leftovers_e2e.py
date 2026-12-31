#!/usr/bin/env python3
"""The leftovers of local storage in the real app and a browser (ADR-039, amended), with a stand-in for rclone whose
remote `disk:` is a folder: a file moved to the store and thrown away here since is found and deleted from
Settings › Storage; one still pointed to and another computer's stay.

Run from the repository's root after building web and rust/app: python3 rust/tools/storage_leftovers_e2e.py
(needs Playwright; CHROME names the browser). KEEP=1 keeps its work folder.
"""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402

fe.WORK = fe.ROOT / "rust/app/target/storage-leftovers"
CHROME = os.environ.get("CHROME") or next(
    (str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), "/usr/bin/google-chrome")
RCLONE = r"""#!/bin/sh
shift 2
case "$1" in
version) echo 'rclone v1.70.0' ;;
listremotes) echo 'disk:' ;;
config) echo '{"disk": {"type": "local"}}' ;;
copyto) src=${2#disk:}; dst=${3#disk:}; mkdir -p "$(dirname "$dst")" && cp -p "$src" "$dst" ;;
lsjson)
  d=${5#disk:}; [ -d "$d" ] || exit 3
  cd "$d" || exit 1; printf '['; sep=
  find . -type f | sed 's|^\./||' | { while read -r f; do
    printf '%s{"Path":"%s","Size":%s}' "$sep" "$f" "$(($(wc -c < "$f")))"; sep=,; done; }
  printf ']' ;;
delete) cd "${2#disk:}" || exit 3; while read -r f; do rm "$f" || exit 1; done < "$4" ;;
*) exit 2 ;;
esac
"""


def main():
    env = fe.setup()
    home = Path(env.get("FUSION_HOME") or env["PYTTS_HOME"])
    vault = fe.WORK / "vault"
    store = vault / ".fusion/offload/derived"
    rc = fe.WORK / "rclone"
    rc.write_text(RCLONE)
    rc.chmod(0o755)
    names = {k: f"{k * 2}/{k * 64}/{k}.jpg" for k in "abc"}
    for k, rel in names.items():
        (store / rel).parent.mkdir(parents=True)
        (store / rel).write_bytes(b"x" * 2_000_000)
    # a: moved and still used; b: its folder is gone; c: another computer's
    here = home / "derived" / names["a"]
    here.parent.mkdir(parents=True)
    (here.parent / ".a.jpg.remote").write_text(
        json.dumps({"remote": f"disk:{store}/{names['a']}", "size": 2_000_000, "mtime": 1}))
    (home / "offloaded.txt").write_text(f"disk:{store}/{names['b']}\n")
    app = fe.App(env)
    app.start()
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    from playwright.sync_api import sync_playwright
    try:
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        code, got = app.api("POST", "/api/settings", {"rclone_path": str(rc), "archive_store": f"disk:{vault}"})
        fe.check(code == 200, f"the store is set ({code} {got if code != 200 else ''})")
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1400, "height": 1000})
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{base}/storage/places", wait_until="networkidle")
            page.get_by_role("button", name="Find leftover copies").click()
            page.get_by_text("1 copy of deleted files").wait_for(timeout=15000)
            fe.check(page.get_by_text("can't be matched to this computer").count() == 1, "another computer's copy is counted apart")
            page.get_by_role("button", name="Delete 1 copy").click()
            page.get_by_role("dialog").get_by_text(names["b"]).wait_for(timeout=5000)
            fe.check(all((store / n).is_file() for n in names.values()), "nothing is deleted before it's confirmed")
            if os.environ.get("SHOTS"):
                page.screenshot(path=str(Path(os.environ["SHOTS"]) / "leftovers.png"))
            page.get_by_role("dialog").get_by_role("button", name="Delete").click()
            page.get_by_text("No leftover copies.").wait_for(timeout=15000)
            b.close()
        fe.check(not (store / names["b"]).exists(), "the leftover is gone from the store")
        fe.check((store / names["a"]).is_file(), "the copy still pointed to stays")
        fe.check((store / names["c"]).is_file(), "the other computer's copy stays")
    finally:
        web.terminate()
        app.stop()
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed")
    if not os.environ.get("KEEP") and not fe.FAILS:
        shutil.rmtree(fe.WORK, ignore_errors=True)
    return 1 if fe.FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
