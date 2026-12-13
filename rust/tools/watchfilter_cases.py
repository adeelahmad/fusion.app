"""What watched folders take (pytts/watchfilter.py, select.Ignore) for a spread of settings, folder options, paths
and sizes, as the Python says: written to rust/reads/tests/watchfilter_cases.jsonl, which the Rust's ignored test
`watchfilter_against_python` reads (cargo test --release --test watchfilter -- --ignored).

    python3.11 -I rust/tools/watchfilter_cases.py
"""
import json
import os
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "rust" / "reads" / "tests" / "watchfilter_cases.jsonl"


def main() -> None:
    home = tempfile.mkdtemp(prefix="wf-home-")
    os.environ["PYTTS_HOME"] = home
    for v in ("PYTTS_CONFIG", "WFT_CONFIG"):
        os.environ.pop(v, None)
    sys.path.insert(0, str(ROOT))
    import pytts.settings as S
    from pytts import watchfilter as WF
    from pytts.select import Ignore

    configs = [
        {},
        {"extensions": ["wav", ".MP3", "m4a"], "ignore": ["*.tmp", "Backups/", "!keep.tmp", "2019/**"],
         "min_size": "10k", "max_size": "2G", "include_hidden": True},
        {"watch_ignore_presets": ["partial"], "ignore": ["**/WhatsApp Audio/*.opus", "/abs/junk", "[!a]x.wav"]},
        {"watch_ignore_presets": [], "extensions": ["opus", "ogg"], "include_hidden": False, "min_size": "1M"},
    ]
    options = [{}, {"only": "Calls/**\n# a note\n*.m4a"}, {"ignore": ["old/", "*.bak.wav"], "min_size": "500"},
               {"global_ignore": False, "ignore": "x/", "max_size": "1k"}, {"only": ["*.wav"], "global_ignore": True}]
    paths = ["a.wav", "Calls/b.m4a", "Calls/2019/c.wav", "2019/d.wav", ".hidden/e.wav", "f.WAV", "g.txt", "._h.wav",
             "noext", "x/y.wav", "old/z.wav", "keep.tmp", "Backups/q.mp3", "w.part", "@eaDir/t.wav",
             "#recycle/u.wav", "a/WhatsApp Audio/v.opus", "deep/.git/x.wav", "ax.wav", "bx.wav", "/abs/junk/k.wav",
             "\\win\\p.wav", "Thumbs.db", "node_modules/m.mp3", "x.bak.wav", "Icon\r", "song.ogg", "talk.opus"]
    sizes = [None, 0, 100, 600, 20_000, 3_000_000_000]
    n = 0
    with OUT.open("w") as f:
        for flags in configs:
            cfg, _ = S.load({k: v for k, v in flags.items()}, None)
            for opts in options:
                filt = WF.FolderFilter.of(cfg, opts)
                f.write(json.dumps({"flags": flags, "options": opts, "excludes": filt.rclone_excludes(),
                                    "dirs": {d: filt.dir_skipped(d) for d in ("x", ".git", "Backups", "old", "a/b")}})
                        + "\n")
                for rel in paths:
                    for size in sizes:
                        out = WF.explain(cfg, rel, size, opts)
                        f.write(json.dumps({"flags": flags, "options": opts, "rel": rel, "size": size, "out": out},
                                           ensure_ascii=False) + "\n")
                        n += 1
        pats = ["*.tmp", "cache/", "2019/**", "!keep.tmp", "/Volumes/X/junk", "\\#recycle/", "**/a/*.opus", "[a-c]?.wav",
                "~/Music/", "a*b/**/c", "K.WAV"]
        for rel, is_dir, absolute in [("x/a.tmp", False, ""), ("keep.tmp", False, ""), ("cache", True, ""),
                                      ("cache", False, ""), ("2019", True, ""), ("2019/x/y", False, ""),
                                      ("junk/a", False, "/Volumes/X/junk/a"), ("#recycle", True, ""),
                                      ("z/a/s.opus", False, ""), ("b1.wav", False, ""), ("d1.wav", False, ""),
                                      ("axb/q/r/c", False, ""), ("k.wav", False, ""), ("\u212a.wav", False, "")]:
            f.write(json.dumps({"patterns": pats, "rel": rel, "is_dir": is_dir, "absolute": absolute,
                                "match": Ignore(pats).match(rel, is_dir, absolute)}, ensure_ascii=False) + "\n")
    print(f"{n} explain cases -> {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
