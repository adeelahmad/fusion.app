#!/usr/bin/env python3
"""Write the feature list in README.md from docs/features/features.json.

The list sits between the `<!-- features:start -->` and `<!-- features:end -->`
markers. Edit the JSON (a status, a feature, a journey), then run:

    python3 -I rust/tools/readme_features.py          # rewrite README.md
    python3 -I rust/tools/readme_features.py --check  # fail if README.md is stale

Statuses: d Done, m Needs a Mac test, w Built but never runs by itself,
p In progress, l Planned, i Idea. A row's journeys come from the first
`journeys` entry whose `match` text is part of the feature, else its own
`journey` line. Steps are split on " › ".
"""

import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "docs" / "features" / "features.json"
README = ROOT / "README.md"
START, END = "<!-- features:start -->", "<!-- features:end -->"

STATUS = {
    "d": ("🟢", "Done"),
    "m": ("🟠", "Needs a Mac test"),
    "w": ("🩷", "Built, never runs by itself"),
    "p": ("🔴", "In progress"),
    "l": ("🔵", "Planned"),
    "i": ("🟣", "Idea"),
}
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
        parts = []
        for title, steps in found:
            flow = " → ".join(esc(s) for s in steps.split(" › "))
            parts.append(f"<b>{esc(title)}:</b> {flow}" if title else flow)
        out += f"<details><summary>{label}</summary>{'<br><br>'.join(parts)}</details>"
    if row.get("gap"):
        out += f"<br><sub>{esc(row['gap'])}</sub>"
    return out


def render(data: dict) -> str:
    areas, jmap = data["areas"], data["journeys"]
    rows = [r for a in areas for r in a["rows"]]
    counts = {k: sum(r["status"] == k for r in rows) for k in STATUS}
    bar = "".join(
        STATUS[k][0] * round(counts[k] / len(rows) * 40) for k in STATUS if counts[k]
    )
    legend = " · ".join(
        f"{STATUS[k][0]} {STATUS[k][1]} **{counts[k]}**" for k in STATUS if counts[k]
    )
    lines = [
        START,
        "<!-- Written by rust/tools/readme_features.py from docs/features/features.json; edit the JSON, not this list. -->",
        "",
        "## Every feature, and where it stands",
        "",
        f"{bar}",
        "",
        f"{legend}",
        "",
        "Each feature shows its status, where it landed (PR and ADR), every way to use it as named user journeys "
        "(open *User journeys*), and in small print what is missing or not yet checked. "
        "\"pre-PR\" means merged before PR numbering began on 4 December 2026. "
        "The same list with filters and search: [the interactive feature list](https://claude.ai/artifact/TVNdo2gr3P7Fi4xBuFwnzC).",
        "",
        " · ".join(f"[{a['area']}](#{slug(a['area'])})" for a in areas),
        "",
    ]
    for area in areas:
        built = sum(r["status"] in BUILT for r in area["rows"])
        lines += [
            f"### {area['area']}",
            "",
            f"{built} of {len(area['rows'])} built",
            "",
            "| Status | Feature | Where |",
            "|---|---|---|",
        ]
        for r in area["rows"]:
            icon, name = STATUS[r["status"]]
            lines.append(
                f"| {icon}&nbsp;{name.replace(' ', '&nbsp;')} | {feature_cell(r, jmap)} | {esc(r['where'])} |"
            )
        lines.append("")
    lines.append(END)
    return "\n".join(lines)


def main() -> int:
    data = json.loads(DATA.read_text(encoding="utf-8"))
    readme = README.read_text(encoding="utf-8")
    if START not in readme or END not in readme:
        print(f"README.md has no {START} … {END} markers", file=sys.stderr)
        return 1
    head, rest = readme.split(START, 1)
    _, tail = rest.split(END, 1)
    new = head + render(data) + tail
    if "--check" in sys.argv:
        if new != readme:
            print("README.md's feature list is stale: run python3 -I rust/tools/readme_features.py", file=sys.stderr)
            return 1
        return 0
    README.write_text(new, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
