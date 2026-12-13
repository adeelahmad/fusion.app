"""Generated parsers and command lines, and what CPython's argparse makes of each: the namespace, or what it
prints and the status it exits with (help and errors at three widths). For pycompat's argparse and textwrap:

    python3.11 -I rust/tools/argparse_cases.py /home/claude/scratch/argparse.json [N]
    ARGPARSE_CASES=/home/claude/scratch/argparse.json cargo test --release --lib argparse -- --ignored
"""

import argparse
import contextlib
import io
import json
import os
import random
import sys

WORDS = ("the run's files transcribe recordings voices named only-known catalogue whisper.cpp GPU (default 2) "
         "--workers re-run well-known e-mail x-ray a b c 100%% 15%% of RAM; long:value path/to/file "
         "supercalifragilisticexpialidocious-and-more hyphen-ated-words-that-go-on mid--dash -b option! "
         "ünïcode naïve café 名前 tab\there new\nline").split(" ")


def text(rng, n):
    return " ".join(rng.choice(WORDS) for _ in range(n)).replace("15%%", "15%%")


def spec(rng, k):
    s = {"prog": rng.choice(["pytts", "pytts search", "pytts node", "a-very-long-program-name-for-wrapping-tests"]),
         "description": text(rng, rng.randint(0, 40)) if rng.random() < 0.8 else None,
         "epilog": text(rng, rng.randint(1, 25)) if rng.random() < 0.4 else None,
         "raw": rng.random() < 0.3, "groups": [], "mutex": [], "args": []}
    for g in range(rng.randint(0, 2)):
        s["groups"].append({"title": rng.choice(["hardware", "files", "output", "the transcription"]) + str(g),
                            "description": text(rng, rng.randint(3, 15)) if rng.random() < 0.4 else None})
    if rng.random() < 0.4:
        s["mutex"].append({"required": rng.random() < 0.3, "group": None})
    used, letters = set(), list("abcdefgjklmnopqrstuvwxyzABCDEFG")
    rng.shuffle(letters)
    for i in range(rng.randint(1, 12)):
        kind = rng.choice(["store"] * 5 + ["store_true", "store_const", "append", "count", "boolean", "version"])
        if kind == "version" and any(a["kwargs"].get("action") == "version" for a in s["args"]):
            kind = "store_true"
        names = []
        if rng.random() < 0.18 and kind == "store" and not any(not a["names"] for a in s["args"] if a["names"] == []):
            positional = True
        else:
            positional = False
        long = rng.choice(["work", "workers", "worker-memory", "files", "file", "db", "no-db", "json", "limit",
                           "lang", "language", "speaker", "x", "y", "only-known", "only", "verbose", "dry-run"])
        while long in used:
            long += "s"
        used.add(long)
        kw = {}
        if positional:
            names = [long.replace("-", "_")]
        else:
            if rng.random() < 0.5 and letters:
                names.append("-" + letters.pop())
            if rng.random() < 0.9 or not names:
                names.append("--" + long)
        if kind != "store":
            kw["action"] = {"boolean": "boolean", "store_true": "store_true", "store_const": "store_const",
                            "append": "append", "count": "count", "version": "version"}[kind]
        if kind == "store_const":
            kw["const"] = rng.choice(["off", 7, None])
        if kind == "version":
            kw["version"] = "pytts " + rng.choice(["2.17.0", "1.0 (with a long description of the build)"])
        if kind in ("store", "append"):
            t = rng.choice([None, None, "int", "float"])
            if t:
                kw["type"] = t
            r = rng.random()
            if r < 0.15:
                kw["choices"] = rng.choice([["auto", "cuda", "cpu"], ["skip", "backup", "overwrite"]]) if not t else [1, 2, 3]
            if rng.random() < 0.3:
                kw["nargs"] = rng.choice(["?", "*", "+", 2] if not positional else ["?", "*", "+"])
            if rng.random() < 0.3:
                kw["metavar"] = rng.choice(["LIST", "SIZE", "N", "AGE"])
            if rng.random() < 0.4:
                if kind == "append":  # (a default to append to is a list)
                    kw["default"] = rng.choice([None, [], ["d"]])
                else:
                    kw["default"] = rng.choice([None, 30, "30", "x", 2.5, []]) if t != "int" else rng.choice([30, "30"])
            if kw.get("nargs") == "?" and rng.random() < 0.5 and not positional:
                kw["const"] = "C"
        if not positional and rng.random() < 0.1 and kind in ("store", "append"):
            kw["required"] = True
        if not positional and rng.random() < 0.1:
            kw["dest"] = "other_" + str(i)
        r = rng.random()
        if r < 0.1:
            kw["help"] = "==SUPPRESS=="
        elif r < 0.85:
            kw["help"] = text(rng, rng.randint(1, 30))
            if rng.random() < 0.15:
                kw["help"] += " (default %(default)s)"
        if positional and kw.get("nargs") == "*" and rng.random() < 0.5:
            kw["default"] = ["d"]
        where = None
        if not positional and s["mutex"] and rng.random() < 0.35 and not kw.get("required"):
            where = "mutex"
        elif s["groups"] and rng.random() < 0.4:
            where = rng.randrange(len(s["groups"]))
        s["args"].append({"names": names, "kwargs": kw, "where": where})
    return s


def build(s):
    p = argparse.ArgumentParser(prog=s["prog"], description=s["description"], epilog=s["epilog"],
                                formatter_class=argparse.RawDescriptionHelpFormatter if s["raw"] else
                                argparse.HelpFormatter)
    groups = [p.add_argument_group(g["title"], g["description"]) for g in s["groups"]]
    mutex = [p.add_mutually_exclusive_group(required=m["required"]) for m in s["mutex"]]
    for a in s["args"]:
        kw = dict(a["kwargs"])
        if kw.get("help") == "==SUPPRESS==":
            kw["help"] = argparse.SUPPRESS
        if kw.get("action") == "boolean":
            kw["action"] = argparse.BooleanOptionalAction
        if "type" in kw:
            kw["type"] = {"int": int, "float": float}[kw["type"]]
        target = p if a["where"] is None else mutex[0] if a["where"] == "mutex" else groups[a["where"]]
        try:
            target.add_argument(*a["names"], **kw)
        except (ValueError, TypeError, argparse.ArgumentError) as e:
            a["skip"] = f"{type(e).__name__}: {e}"
    return p


def argvs(rng, s):
    opts = [n for a in s["args"] if "skip" not in a for n in a["names"] if n.startswith("-")]
    vals = ["5", "x", "2.5", "-3", "auto", "cuda", "", "a b", "--", "-", "café", "1_000", " 7 ", "nan"]
    out = [[], ["-h"], ["--help"], ["--hel"]]
    for _ in range(14):
        argv = []
        for _ in range(rng.randint(0, 6)):
            r = rng.random()
            if r < 0.45 and opts:
                o = rng.choice(opts)
                if rng.random() < 0.2 and o.startswith("--") and len(o) > 4:
                    o = o[:rng.randint(3, len(o) - 1)]  # an abbreviation
                if rng.random() < 0.2:
                    argv.append(o + "=" + rng.choice(vals))
                else:
                    argv.append(o)
            elif r < 0.55:
                argv.append(rng.choice(["--bogus", "-Z", "--", "-5", "-q", "-ab", "-a5", "--=x"]))
            else:
                argv.append(rng.choice(vals))
        out.append(argv)
    return out


def run(p, argv, width):
    os.environ["COLUMNS"] = str(width + 2)
    out, err = io.StringIO(), io.StringIO()
    status, ns = None, None
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        try:
            ns = vars(p.parse_args(argv))
        except SystemExit as e:
            status = e.code
        except Exception as e:  # (a parser argparse itself can't use: left out)
            return {"crash": f"{type(e).__name__}: {e}"}
    return {"ns": ns, "status": status, "stdout": out.getvalue(), "stderr": err.getvalue()}


def main():
    path, n = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 400
    rng = random.Random(int(os.environ.get("SEED") or 20261130))
    cases = []
    for k in range(n):
        s = spec(rng, k)
        p = build(s)
        for argv in argvs(rng, s):
            for width in ((78,) if argv not in ([], ["-h"]) else (38, 78, 118)):
                got = run(p, argv, width)
                if "crash" not in got:
                    cases.append({"spec": s, "argv": argv, "width": width, **got})
    with open(path, "w") as f:
        json.dump(cases, f, ensure_ascii=False, default=str)
    print(f"{len(cases)} cases from {n} parsers")


main()
