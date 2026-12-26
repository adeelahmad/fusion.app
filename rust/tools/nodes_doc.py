#!/usr/bin/env python3
"""Write docs/nodes/catalogue.md, every workflow step Fusion has, from a snapshot of GET /api/flows/steps.

The running app is the source of truth for its steps (their titles, groups and help text live in the Rust code that
registers them). Refresh the snapshot from a running Fusion, then rewrite the page:

    curl -s -H "Authorization: Bearer $(cat <home>/web.token)" -H 'X-Fusion: 1' \\
      http://127.0.0.1:<api port>/api/flows/steps | python3 -I rust/tools/nodes_doc.py --save
    curl -s ... http://127.0.0.1:<api port>/api/flows | python3 -I rust/tools/nodes_doc.py --save-flows
    python3 -I rust/tools/nodes_doc.py          # rewrite docs/nodes/catalogue.md from docs/nodes/steps.json
    python3 -I rust/tools/nodes_doc.py --check  # fail if the page is stale
"""

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SNAP = ROOT / "docs" / "nodes" / "steps.json"
OUT = ROOT / "docs" / "nodes" / "catalogue.md"
FLOWS = ROOT / "docs" / "nodes" / "flows.json"


def save() -> None:
    steps = json.load(sys.stdin)["steps"]
    keep = [{k: s.get(k) for k in ("kind", "version", "title", "group", "role", "doc")} for s in steps]
    keep.sort(key=lambda s: (s["group"] or "", s["kind"]))
    SNAP.write_text(json.dumps({"steps": keep}, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")


def save_flows() -> None:
    flows = [f for f in json.load(sys.stdin)["flows"] if f.get("builtin")]
    keep = [{k: f.get(k) for k in ("id", "title", "triggers", "nodes")} for f in flows]
    FLOWS.write_text(json.dumps({"flows": keep}, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")


def page() -> str:
    steps = json.loads(SNAP.read_text(encoding="utf-8"))["steps"]
    out = ["# Every workflow step", "",
           f"All {len(steps)} steps you can put on a workflow canvas, grouped as the canvas groups them. Written by "
           "`rust/tools/nodes_doc.py` from `docs/nodes/steps.json`, a snapshot of `GET /api/flows/steps`; "
           "the other pages in this folder explain the bigger ones with examples.", ""]
    flows = json.loads(FLOWS.read_text(encoding="utf-8"))["flows"]
    out += [f"## The {len(flows)} built-in workflows", "", "Ready-made workflows (Workflows page): copy one to change it.", "",
            "| Workflow | Id | Steps | Starts |", "|---|---|---|---|"]
    out += [f"| {f['title']} | `{f['id']}` | {f['nodes']} | {', '.join(f['triggers'] or [])} |" for f in flows]
    out.append("")
    group = None
    for s in steps:
        if s["group"] != group:
            group = s["group"]
            # a step with no group still gets a heading: an empty one is a link nobody can read out
            out += ["", f"## {group or 'general'}", "", "| Step | What it does |", "|---|---|"]
        doc = (s["doc"] or "").replace("|", "&#124;").replace("\n", " ")
        out.append(f"| **{s['title']}** `{s['kind']}` | {doc} |")
    return "\n".join(out) + "\n"


def main() -> int:
    if "--save-flows" in sys.argv[1:]:
        save_flows()
        return 0
    if "--save" in sys.argv[1:]:
        save()
        return 0
    text = page()
    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            print("docs/nodes/catalogue.md is stale: run python3 -I rust/tools/nodes_doc.py", file=sys.stderr)
            return 1
        return 0
    OUT.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
