"""Words spelled otherwise (ADR-019): the original asking Sonic (tests/bin/sonic, the fake that answers as
sonic-server 1.10 does: exact words, then words they begin, then within Sonic's typos) against the Rust front door
alone with its built-in index (rust/reads/src/near.rs: fst over the catalogue's FTS words). Search's answers and the
search box's suggestions, for misspelt, cut-short and exact words.

    python3.11 rust/tools/spelling_parity.py      (same / DIFFER per check; exit 1 on a difference)"""
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lift_parity as L  # noqa: E402


def wait_ready(tokens, seconds=120):
    end = time.time() + seconds
    while time.time() < end:
        got = {w: L.as_json(L.call(w, "GET", "/api/sonic", token=tokens[w]))[1] for w in L.PORTS}
        if all(isinstance(g, dict) and g.get("ready") for g in got.values()):
            return True
        time.sleep(1)
    print("not ready:", {w: str(g)[:300] for w, g in got.items()})
    return False


def shown(answer):
    """A search's answer as the page uses it: which recordings, in which order, the words found and the lines."""
    status, body = answer
    if not isinstance(body, dict):
        return status, body
    return status, {
        "total": body.get("total"), "engine": body.get("engine"), "sonic": body.get("sonic"),
        "variants": sorted(body.get("variants") or []), "warning": body.get("warning"),
        "results": [{"id": r["id"], "hits": r.get("hits"),
                     "snippets": [re.sub(r"\s+", " ", s.get("html") or "") for s in r.get("snippets") or []]}
                    for r in body.get("results") or []],
    }


def main():
    homes = {w: L.make_home(w) for w in L.PORTS}
    for w in L.PORTS:
        cfg = homes[w] / "config.yml"
        cfg.write_text(cfg.read_text().replace("search_engine: sqlite", "search_engine: sonic"))
    procs, tokens = [], {}
    try:
        for w in L.PORTS:
            p, tokens[w] = L.start(w, homes[w])
            procs.append(p)
        if not wait_ready(tokens):
            L.FAILS.append("ready")
        for q in ("pary", "lahre", "Lahore", "budjet", "contrctor", "khana jaldi", "sh", "tickts", "renovaton",
                  "pary AND lahore", "\"party ka card\"", "rashd"):
            for exact in ("", "&exact=1"):
                got = {w: shown(L.as_json(L.call(w, "GET", f"/api/search?q={q}{exact}", token=tokens[w])))
                       for w in L.PORTS}
                L.compare(f"search {q!r}{exact}", got["python"], got["rust"])
        for q in ("sha", "lah", "ta", "x", "budget meet"):
            got = {w: L.as_json(L.call(w, "GET", f"/api/search/suggest?q={q}", token=tokens[w])) for w in L.PORTS}
            L.compare(f"suggest {q!r}", got["python"], got["rust"])
    finally:
        for p in procs:
            p.terminate()
        for p in procs:
            p.wait(10)
    print(f"\n{len(L.FAILS)} difference(s)" + (": " + ", ".join(L.FAILS) if L.FAILS else ""))
    if not L.FAILS and not os.environ.get("KEEP"):
        import shutil
        shutil.rmtree(L.WORK, ignore_errors=True)
    else:
        print("work:", L.WORK)
    sys.exit(1 if L.FAILS else 0)


if __name__ == "__main__":
    main()
