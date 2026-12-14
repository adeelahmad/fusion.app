"""The last two commands that were the Python CLI's, against `python -m pytts`: `graph dbpedia-import` (DBpedia's
label dumps: N-Triples with types, a TSV, .bz2 and .gz with several streams, escapes, CRLF, bad bytes, batches of
5,000 with their progress line, and the errors: no files, a missing file, a bad escape, a file that isn't gzip, a cut
.bz2, a folder) and `logs --zip` (the bundle: the same logs, masked, and the same settings with secrets hidden;
about.json says which engine wrote it, so its other keys differ by design).

    cd rust/app && CARGO_TARGET_DIR=target cargo build --release
    TMPDIR=<a scratch folder> python3.11 -I rust/tools/dbpedia_parity.py
"""

import bz2
import gzip
import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename). It's run as `pytts`
    (argv[0]), so its help and errors name the program as the original's do."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust" / "app" / "target" / "release")
FIXTURE = ROOT / "rust" / "fixture" / "home"
WORK = Path(tempfile.mkdtemp(prefix="dbpedia-parity-"))
HOME = WORK / "home"
DATA = WORK / "data"
FAILS = []


def env_for():
    e = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    e.update(PYTTS_HOME=str(HOME), PYTHONPATH=str(ROOT), PYTTS_PYTHON=sys.executable, LANG="C.UTF-8", TZ="UTC",
             COLUMNS="80", PYTTS_FRONT_DOOR="0", FUSION_BUILTIN_AI="0")
    return e


def norm(t):
    # the product's name: the original says pytts, Fusion says fusion (ADR-094); compared as one
    t = re.sub(r"\b(?:Fusion|fusion)\b(?![-_./])", "pytts", t)
    t = t.replace(str(WORK), "WORK")
    if t.startswith("Traceback (most recent call last):"):  # (an uncaught error: its last line)
        t = "Traceback ... " + t.rstrip("\n").splitlines()[-1]
    return t


def run(which, argv):
    cmd = [sys.executable, "-m", "pytts", *argv] if which == "python" else ["pytts", *argv]
    p = subprocess.run(cmd, executable=None if which == "python" else str(RUST), cwd=str(WORK), env=env_for(),
                       capture_output=True, text=True, timeout=600)
    return {"status": p.returncode, "stdout": norm(p.stdout), "stderr": norm(p.stderr)}


def fresh_home():
    if HOME.exists():
        shutil.rmtree(HOME)
    shutil.copytree(FIXTURE, HOME, ignore=shutil.ignore_patterns("logs"))


def labels_table():
    p = HOME / "pytts.dbpedia.db"
    if not p.exists():
        return None
    c = sqlite3.connect(p)
    rows = c.execute("SELECT key, label, uri, types FROM labels ORDER BY key, uri").fetchall()
    c.close()
    return rows


def case(what, argv):
    got = {}
    for which in ("python", "rust"):
        fresh_home()
        got[which] = run(which, argv)
        got[which]["labels"] = labels_table()
    a, b = got["python"], got["rust"]
    if a == b:
        n = len(a["labels"] or [])
        print(f"same   {what} ({n} labels)")
        return
    FAILS.append(what)
    print(f"DIFFER {what}")
    for k in ("status", "stdout", "stderr"):
        if a[k] != b[k]:
            print(f"  {k}:\n    python {json.dumps(a[k])[:800]}\n    rust   {json.dumps(b[k])[:800]}")
    if a["labels"] != b["labels"]:
        pa, pb = set(a["labels"] or []), set(b["labels"] or [])
        print(f"  labels: python {len(pa)} rust {len(pb)}; only python {sorted(pa - pb)[:5]}; "
              f"only rust {sorted(pb - pa)[:5]}")


LABEL = "<http://www.w3.org/2000/01/rdf-schema#label>"
TYPE = "<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>"


def write_data():
    DATA.mkdir(parents=True)
    r = "http://dbpedia.org/resource/"
    types = [
        f"<{r}Lahore> {TYPE} <http://dbpedia.org/ontology/City> .",
        f"<{r}Lahore> {TYPE} <http://dbpedia.org/ontology/PopulatedPlace> .",
        f"<{r}Lahore> {TYPE} <http://www.w3.org/2002/07/owl#Thing> .",
        f"<{r}Imran_Khan> {TYPE} <http://dbpedia.org/ontology/Person> .",
        f"<{r}Imran_Khan>\t{TYPE}\t<http://dbpedia.org/ontology/Athlete> .",
        "# a comment",
        f"<{r}Labour_Day> {TYPE} <http://dbpedia.org/ontology/Holiday> .",
    ]
    labels = [
        f'<{r}Lahore> {LABEL} "Lahore"@en .',
        f'<{r}Lahore> {LABEL} "\\u0644\\u0627\\u06C1\\u0648\\u0631"@ur .',
        f'<{r}Imran_Khan> {LABEL} "Imran Khan"@en .',
        f'<{r}Labour_Day> {LABEL} "Labour Day"@en .',
        f'<{r}Café> {LABEL} "Caf\\u00e9 \\"Lahori\\" \\\\ Tea"@en .',
        f'<{r}Multi> {LABEL} "line\\none\\ttab"@en .',
        f'<{r}Empty> {LABEL} ""@en .',
        f'<{r}Dots> {LABEL} "..."@en .',
        f'<http://dbpedia.org/ontology/City> {LABEL} "city"@en .',
        f'<{r}Lahore> {LABEL} "Lahore"@en .',
        f'<{r}Karachi> {LABEL}  "Karachi"@en .',
        "not a triple at all",
        f'<{r}Space Wide> {LABEL} "Wide Space"@en .',
        f'<{r}Sep>\x1c{LABEL}\x1c"Separator"@en .',
    ]
    (DATA / "types.ttl").write_text("\n".join(types) + "\n", encoding="utf-8")
    (DATA / "labels.ttl").write_text("\r\n".join(labels) + "\r\n", encoding="utf-8")
    raw = ("\n".join(labels[:5]) + "\n").encode() + f'<{r}Bad> {LABEL} "Bad \xff\xfe bytes"@en .\n'.encode("latin-1") + \
        f'<{r}Old_Mac> {LABEL} "Old Mac"@en .\rlast line without an end'.encode()
    (DATA / "odd.ttl").write_bytes(raw)
    tsv = [
        f"{r}Islamabad\tIslamabad\thttp://dbpedia.org/ontology/City,DBpedia:Place,Populated Place,x:y",
        f"{r}Sialkot\tSialkot",
        "just\tone",
        "lonely",
        f"{r}Gujranwala\tGujranwala\t",
        f"http://example.org/x\tNot a resource\tCity",
        f"{r}Jhelum\t  \tCity",
    ]
    (DATA / "places.tsv").write_text("\n".join(tsv) + "\n", encoding="utf-8")
    text = (DATA / "labels.ttl").read_bytes()
    half = len(text) // 2
    cut = text.rfind(b"\n", 0, half) + 1
    (DATA / "labels.ttl.bz2").write_bytes(bz2.compress(text[:cut]) + bz2.compress(text[cut:]))
    tt = (DATA / "types.ttl").read_bytes()
    (DATA / "types.ttl.gz").write_bytes(gzip.compress(tt[:40]) + gzip.compress(tt[40:]))
    big = [f'<{r}Place_{i}> {LABEL} "Place number {i}"@en .' for i in range(12345)]
    (DATA / "big.ttl").write_text("\n".join(big) + "\n", encoding="utf-8")
    (DATA / "bad-escape.ttl").write_text(f'<{r}A> {LABEL} "fine"@en .\n<{r}B> {LABEL} "it\\\'s"@en .\n',
                                         encoding="utf-8")
    (DATA / "control.ttl").write_text(f'<{r}C> {LABEL} "tab\there\\n"@en .\n', encoding="utf-8")
    (DATA / "plain.gz").write_text("not gzip at all\n", encoding="utf-8")
    whole = bz2.compress(text)
    (DATA / "cut.ttl.bz2").write_bytes(whole[: len(whole) - 20])
    (DATA / "empty.ttl.bz2").write_bytes(b"")
    (DATA / "empty.tsv.gz").write_bytes(b"")
    (DATA / "folder.ttl").mkdir()


def dbpedia_cases():
    d = str(DATA)
    case("no files", ["graph", "dbpedia-import"])
    case("labels with types", ["graph", "dbpedia-import", f"{d}/labels.ttl", f"{d}/types.ttl"])
    case("labels alone", ["graph", "dbpedia-import", f"{d}/labels.ttl"])
    case("bad bytes, a lone CR, no last newline", ["graph", "dbpedia-import", f"{d}/odd.ttl"])
    case("a TSV", ["graph", "dbpedia-import", f"{d}/places.tsv"])
    case(".bz2 in two streams, .gz in two members",
         ["graph", "dbpedia-import", f"{d}/labels.ttl.bz2", f"{d}/types.ttl.gz"])
    case("12,345 labels in batches", ["graph", "dbpedia-import", f"{d}/big.ttl"])
    case("--json", ["graph", "dbpedia-import", f"{d}/places.tsv", "--json"])
    case("empty types name", ["graph", "dbpedia-import", f"{d}/places.tsv", ""])
    case("a bad escape", ["graph", "dbpedia-import", f"{d}/bad-escape.ttl"])
    case("a control character beside an escape", ["graph", "dbpedia-import", f"{d}/control.ttl"])
    case("a missing file", ["graph", "dbpedia-import", f"{d}/nowhere.ttl"])
    case("a missing types file", ["graph", "dbpedia-import", f"{d}/labels.ttl", f"{d}/nowhere.ttl"])
    case("not gzip", ["graph", "dbpedia-import", f"{d}/plain.gz"])
    case("a cut .bz2", ["graph", "dbpedia-import", f"{d}/cut.ttl.bz2"])
    case("an empty .bz2", ["graph", "dbpedia-import", f"{d}/empty.ttl.bz2"])
    case("an empty .gz", ["graph", "dbpedia-import", f"{d}/empty.tsv.gz"])
    case("a folder", ["graph", "dbpedia-import", f"{d}/folder.ttl"])


def logs_zip_cases():
    """`logs --zip`: the same logs in it, masked as the original masks them, and the same settings."""
    got = {}
    for which in ("python", "rust"):
        fresh_home()
        logs = HOME / "logs"
        (logs / "runs").mkdir(parents=True, exist_ok=True)
        (logs / "api.log").write_text("2026-12-01 10:00:00,123 INFO GET /api/x?token=abc&y=1\n"
                                      "2026-12-01 10:00:01,000 ERROR boom\nTraceback: Bearer xyz\n", encoding="utf-8")
        (logs / "cli.log").write_text("x" * 3_000_000 + "\nlast line\n", encoding="utf-8")
        for i in range(12):
            (logs / "runs" / f"2026-12-01_10{i:02d}00.log").write_text(f"run {i} password=hunter2\n", encoding="utf-8")
        (HOME / "config.yml").write_text("ai_api_key: sk-secret\nrclone_password: ''\nlog_dir: ''\n", encoding="utf-8")
        out = WORK / f"bundle-{which}.zip"
        r = run(which, ["logs", "--zip", str(out)])
        r["stderr"] = re.sub(r"\(\d+ KB\)", "(N KB)", r["stderr"].replace(f"bundle-{which}", "bundle"))
        z = zipfile.ZipFile(out)
        names = sorted(z.namelist())
        about = json.loads(z.read("about.json"))
        r["names"] = names
        r["logs"] = {n: re.sub(r"--- .* pid \d+ ---", "--- TIME pid P ---", z.read(n).decode())
                     for n in names if n.startswith("logs/")}
        r["settings"] = about.get("settings")
        r["about keys"] = [k for k in about if k != "settings"]
        got[which] = r
    a, b = got["python"], got["rust"]
    for k in ("status", "stdout", "stderr", "names", "logs", "settings"):
        if a[k] == b[k]:
            print(f"same   logs --zip: {k}")
        else:
            FAILS.append(f"logs --zip: {k}")
            print(f"DIFFER logs --zip: {k}\n  python {json.dumps(a[k])[:600]}\n  rust   {json.dumps(b[k])[:600]}")
    print(f"by design: about.json's keys: python {a['about keys']}\n                             rust   {b['about keys']}")


def main():
    if not RUST.exists():
        sys.exit(f"build the binary first: {RUST}")
    write_data()
    try:
        dbpedia_cases()
        logs_zip_cases()
    finally:
        shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{'all the same' if not FAILS else f'{len(FAILS)} differ: ' + ', '.join(FAILS)}")
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
