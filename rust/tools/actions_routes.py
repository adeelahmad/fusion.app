#!/usr/bin/env python3
"""Writes rust/actions/routes.json: every route of Fusion's API that the web app calls or the app declares, with
its method, its path (`{x}` for a part that changes) and the names the web app sends it (query and body keys).

The assistant (ADR-129) offers these to the AI through `fusion_api` and `fusion_routes`, so a new page's routes become
tools without a line of their own. Run it after adding routes; `--check` fails when the file is out of date (a gate).

Sources, merged by method and path:
- web/src (*.ts, *.tsx): get/post/put/patch/del/api/useApi/followAsk calls with a literal /api/... path, their
  `?a=..&b=..` query names and the keys of an object literal body;
- rust/app/src/*.rs `pub const ROUTES` lists ("GET /api/...");
- rust/app/rust-anything.json's routes (the recorded parity routes), plain paths only.

Run with `python3 -I rust/tools/actions_routes.py [--check]` from the repository's root.
"""
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "rust" / "actions" / "routes.json"

CALL = re.compile(r"\b(get|post|put|patch|del|useApi|api)(?:<[^>()]*>)?\(\s*([`'\"])(/api/[^`'\"]*)\2")
METHOD = {"get": "GET", "useApi": "GET", "post": "POST", "put": "PUT", "patch": "PATCH", "del": "DELETE"}
API_METHOD = re.compile(r"method:\s*'([A-Z]+)'")
PLAIN = re.compile(r"^/api/[a-z0-9_./{}-]+$")


def files(folder: pathlib.Path, pattern: str):
    """The files in one order everywhere: Windows' own path order ignores case, and the first file names a path's parts."""
    return sorted(folder.rglob(pattern), key=lambda f: f.relative_to(folder).parts)


def param_name(expr: str) -> str:
    """`${encodeURIComponent(a.name)}` -> name, `${c!.id}` -> id."""
    words = re.findall(r"[A-Za-z_][A-Za-z0-9_]*", expr)
    words = [w for w in words if w not in ("encodeURIComponent", "enc", "String", "Number", "encodeURI")]
    name = words[-1] if words else "id"
    return re.sub(r"(?<!^)([A-Z])", r"_\1", name).lower()


def normalise(path: str):
    """The path with `{x}` parts and the query's names."""
    path, _, query = path.partition("?")
    parts = []
    for seg in path.split("/"):
        if "${" in seg:
            if seg.startswith("${") and seg.endswith("}") and seg.count("${") == 1:
                parts.append("{" + param_name(seg[2:-1]) + "}")
            else:
                return None, []
        else:
            parts.append(seg)
    path = "/".join(parts).rstrip("/")
    if not PLAIN.match(path):
        return None, []
    keys = [k for k in re.findall(r"(?:^|&)([a-z_][a-z0-9_]*)=", query)]
    return path, keys


def body_keys(rest: str):
    """The top-level keys of an object literal starting the next argument."""
    rest = rest.lstrip()
    if not rest.startswith(","):
        return []
    rest = rest[1:].lstrip()
    if not rest.startswith("{"):
        return []
    depth, out, token, i = 0, [], "", 0
    while i < len(rest) and i < 600:
        ch = rest[i]
        if ch in "{[(":
            depth += 1
            if depth == 1:
                token = ""
                i += 1
                continue
        elif ch in "}])":
            depth -= 1
            if depth == 0:
                break
        if depth == 1:
            if ch == ",":
                token = ""
            elif ch == ":" and re.fullmatch(r"\s*[A-Za-z_][A-Za-z0-9_]*\s*", token):
                out.append(token.strip())
                token = "\0"
            elif token != "\0":
                token += ch
        i += 1
    # shorthand keys: `{into, names: others}`
    inner = rest[1:i]
    flat = re.sub(r"\{[^{}]*\}|\[[^\[\]]*\]|\([^()]*\)", "", inner)
    for piece in flat.split(","):
        piece = piece.strip()
        if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", piece):
            out.append(piece)
    seen = []
    for k in out:
        if k not in seen and not k.startswith("..."):
            seen.append(k)
    return seen


def from_web(routes):
    for f in files(ROOT / "web" / "src", "*.ts*"):
        if "vendor" in f.parts:
            continue
        text = f.read_text(encoding="utf-8", errors="replace")
        for m in CALL.finditer(text):
            fn, raw = m.group(1), m.group(3)
            path, query = normalise(raw)
            if not path:
                continue
            rest = text[m.end(): m.end() + 700]
            if fn == "api":
                mm = API_METHOD.search(rest[:300])
                method = mm.group(1) if mm else "GET"
            else:
                method = METHOD[fn]
            keys = body_keys(rest) if method != "GET" else []
            add(routes, method, path, query, keys, "web")


def from_rust(routes):
    # (and search over every kind of file, which has no page yet: ADR-141)
    for f in [*files(ROOT / "rust" / "app" / "src", "*.rs"), ROOT / "rust" / "steps" / "src" / "finder" / "mod.rs"]:
        text = f.read_text(encoding="utf-8", errors="replace")
        for block in re.findall(r"pub const ROUTES: \[&str; \d+\] = \[(.*?)\];", text, re.S):
            for r in re.findall(r'"([A-Z]+) (/api/[^"]+)"', block):
                if PLAIN.match(r[1]):
                    add(routes, r[0], r[1], [], [], "app")
    recorded = json.loads((ROOT / "rust" / "app" / "rust-anything.json").read_text(encoding="utf-8"))
    for r in recorded.get("routes", []):
        method, _, path = r.partition(" ")
        if PLAIN.match(path) and not re.search(r"/-?\d+(/|$)", path):
            add(routes, method, path, [], [], "app")


def shape(path):
    return re.sub(r"\{[^}]*\}", "{}", path)


def add(routes, method, path, query, keys, source):
    key = (method, shape(path))
    r = routes.setdefault(key, {"method": method, "path": path, "query": [], "body": []})
    for k in query:
        if k not in r["query"]:
            r["query"].append(k)
    for k in keys:
        if k not in r["body"]:
            r["body"].append(k)


def main():
    routes = {}
    from_web(routes)
    from_rust(routes)
    out = sorted(routes.values(), key=lambda r: (r["path"], r["method"]))
    for r in out:
        r["query"].sort()
        r["body"].sort()
    text = json.dumps({"about": "Generated by rust/tools/actions_routes.py: Fusion's API routes for the assistant (ADR-129). Don't edit by hand.", "routes": out}, indent=1) + "\n"
    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            print("rust/actions/routes.json is out of date: run python3 -I rust/tools/actions_routes.py")
            return 1
        print(f"routes.json is current ({len(out)} routes)")
        return 0
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT.relative_to(ROOT)}: {len(out)} routes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
