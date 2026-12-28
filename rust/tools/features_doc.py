#!/usr/bin/env python3
"""Write docs/FEATURES.md, the full feature catalogue, from docs/features/features.json.

Edit the JSON (a status, a feature, a journey, whether it was verified), then run:

    python3 -I rust/tools/features_doc.py          # rewrite docs/FEATURES.md
    python3 -I rust/tools/features_doc.py --check  # fail if docs/FEATURES.md is stale

Statuses: d Done, m Needs a Mac test, w Built but never runs by itself,
p In progress, l Planned, i Idea. A built row (d, m, w) also says whether it was
`verified`: used for real by a person on a real device and with real accounts, not
only in tests and the cloud. `ran` is the day (2026-12-28) its main promise was run
on a Mac with invented files, by a script or by hand, and worked: it shows as
Tested on a Mac until a person has used it. Say in `gap` how it ran and what wasn't. A row's journeys come from the first `journeys` entry whose
`match` text is part of the feature, else its own `journey` line. Steps are
split on " › ". The project site (site/index.html) reads the same JSON.
"""

import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "docs" / "features" / "features.json"
OUT = ROOT / "docs" / "FEATURES.md"

STATUS = {
    "v": ("🟢", "Developed and tested"),
    "r": ("🔷", "Tested on a Mac"),
    "d": ("🟡", "Developed, not yet tested for real"),
    "m": ("🟠", "Needs a Mac test"),
    "w": ("🩷", "Built, never runs by itself"),
    "p": ("🔴", "Open: in progress"),
    "l": ("🔵", "Open: planned"),
    "i": ("🟣", "Open: idea"),
}
# What a journey's mark says: a journey stands where its feature stands.
JOURNEY = {"v": "developed and tested", "r": "tested on a Mac", "d": "developed, not yet tested for real"}
BUILT = {"d", "m", "w"}


def esc(text: str) -> str:
    return html.escape(text, quote=False).replace("|", "&#124;")


def slug(text: str) -> str:
    return re.sub(r"[^a-z0-9 -]", "", text.lower()).strip().replace(" ", "-")


def journeys(row: dict, jmap: list) -> list:
    for entry in jmap:
        if entry["match"] in row["feature"]:
            return [(j["title"], j["steps"]) for j in entry["journeys"]]
    return [("", row["journey"])] if row.get("journey") else []


def feature_cell(row: dict, jmap: list) -> str:
    out = esc(row["feature"])
    found = journeys(row, jmap)
    if found:
        label = f"User journeys ({len(found)})" if len(found) > 1 else "User journey"
        s = status(row)
        label += f" · {STATUS[s][0]} {JOURNEY.get(s, 'open')}"
        parts = []
        for title, steps in found:
            flow = " → ".join(esc(s) for s in steps.split(" › "))
            parts.append(f"<b>{esc(title)}:</b> {flow}" if title else flow)
        out += f"<details><summary>{label}</summary>{'<br><br>'.join(parts)}</details>"
    if row.get("gap"):
        out += f"<br><sub>{esc(row['gap'])}</sub>"
    return out


def status(row: dict) -> str:
    """The row's shown status: a built row someone used for real is Verified, one that ran on a Mac says so."""
    if row["status"] in BUILT and row.get("verified"):
        return "v"
    if row["status"] in BUILT and row.get("ran"):
        return "r"
    return "d" if row["status"] in BUILT else row["status"]


def render(data: dict) -> str:
    areas, jmap = data["areas"], data["journeys"]
    rows = [r for a in areas for r in a["rows"]]
    counts = {k: sum(status(r) == k for r in rows) for k in STATUS}
    bar = "".join(
        STATUS[k][0] * round(counts[k] / len(rows) * 40) for k in STATUS if counts[k]
    )
    legend = " · ".join(
        f"{STATUS[k][0]} {STATUS[k][1]} **{counts[k]}**" for k in STATUS if counts[k]
    )
    lines = [
        "<!-- Written by rust/tools/features_doc.py from docs/features/features.json; edit the JSON, not this file. -->",
        "",
        "# Every feature, and where it stands",
        "",
        "Fusion is a public alpha. This is the whole catalogue: what is built, what is planned, and how honest each",
        "claim is. Back to the [README](../README.md).",
        "",
        f"{bar}",
        "",
        f"{legend}",
        "",
        "- **🟢 Developed and tested**: built, and used for real by a person on a real device (the maintainer's Mac in",
        "  daily use), with real accounts where it needs one.",
        "- **🔷 Tested on a Mac**: built, and run on the maintainer's Mac with invented files, by a test script or by hand,",
        "  and it worked. Nobody has used it for their own things yet. The small print says how it ran.",
        "- **🟡 Developed, not yet tested for real**: built and covered by automated tests (often end to end, with real",
        "  models, in CI or a Linux container), but not yet used for real on a device or with a real account. The small",
        "  print says what is missing. Expect rough edges here.",
        "- **🔴 Open: in progress**, **🔵 Open: planned** and **🟣 Open: idea**: not built, or not merged yet.",
        "",
        "Every user journey carries its feature's mark. [Open items](#open-items) lists what is left: every feature",
        "not built yet, then every built one that hasn't run on a Mac yet.",
        "",
        "Each feature shows where it landed (pull request and decision record), every way to use it as named user",
        "journeys (open *User journeys*), and in small print what is missing or not yet checked. \"pre-PR\" means built",
        "before pull request numbering began. The same list with search and filters is on the",
        "[project site](https://fusion.app.adeelahmad.net/catalogue.html#features).",
        "",
        " · ".join(f"[{a['area']}](#{slug(a['area'])})" for a in areas) + " · [Where everything went](#where-everything-went)",
        "",
    ]
    for area in areas:
        built = sum(r["status"] in BUILT for r in area["rows"])
        verified = sum(status(r) == "v" for r in area["rows"])
        ran = sum(status(r) == "r" for r in area["rows"])
        lines += [
            f"## {area['area']}",
            "",
            f"{built} of {len(area['rows'])} developed, {verified} of them tested for real, {ran} tested on a Mac",
            "",
            "| Status | Feature | Where |",
            "|---|---|---|",
        ]
        for r in area["rows"]:
            icon, name = STATUS[status(r)]
            lines.append(
                f"| {icon}&nbsp;{name.replace(' ', '&nbsp;')} | {feature_cell(r, jmap)} | {esc(r['where'])} |"
            )
        lines.append("")
    lines += places(data["places"])
    lines += open_items(areas)
    return "\n".join(lines)


PLACE = {
    "same": "Same place",
    "moved": "Moved",
    "found": "Was hard to find, now easy",
    "back": "Was lost, now back",
}


def places(menus: list) -> list:
    """Every entry of the old menus, where it is in the new design, and what the move lost."""
    rows = [r for m in menus for r in m["rows"]]
    n = {k: sum(r["state"] == k for r in rows) for k in PLACE}
    out = [
        "## Where everything went",
        "",
        "The new design (December 2026) replaced the menus across the top. This is every entry of the old menus, where",
        "it is now, and what the move lost, from opening the app before and after it side by side: "
        f"{len(rows)} entries,",
        f"{n['same']} in the same place, {n['moved']} moved, {n['found']} hard to find and {n['back']} lost in whole or in part. The last two are put right.",
        "In the app, *All* lists every page with its old place, and the search box finds pages by their old names.",
        "",
    ]
    for m in menus:
        out += [f"### {m['menu']}, before", "", "| Before | Now | | What was wrong, or to know |", "|---|---|---|---|"]
        out += [f"| {esc(r['was'])} | {esc(r['now'])} | {PLACE[r['state']]} | {esc(r['note'])} |" for r in m["rows"]]
        out.append("")
    return out


def open_items(areas: list) -> list:
    """What is left: features not built, then built ones still waiting for a real test."""
    todo = [(a["area"], r) for a in areas for r in a["rows"] if r["status"] not in BUILT]
    untested = [(a["area"], r) for a in areas for r in a["rows"] if status(r) == "d"]
    out = [
        "## Open items",
        "",
        f"**{len(todo)} not built yet** and **{len(untested)} built but not yet tested for real.**",
        "",
        "### Not built yet",
        "",
    ]
    for area, r in todo:
        icon, name = STATUS[r["status"]]
        gap = f" <sub>{esc(r['gap'])}</sub>" if r.get("gap") else ""
        out.append(f"- {icon} {esc(r['feature'])} ({esc(area)}; {name}){gap}")
    out += ["", "### Built, waiting for a real test", ""]
    for area, r in untested:
        gap = esc(r["gap"]) if r.get("gap") else "Not yet used for real on a device."
        out.append(f"- 🟡 {esc(r['feature'][:140])}{'…' if len(r['feature']) > 140 else ''} ({esc(area)}): {gap}")
    out.append("")
    return out


def main() -> int:
    data = json.loads(DATA.read_text(encoding="utf-8"))
    new = render(data)
    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != new:
            print("docs/FEATURES.md is stale: run python3 -I rust/tools/features_doc.py", file=sys.stderr)
            return 1
        return 0
    OUT.write_text(new, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
