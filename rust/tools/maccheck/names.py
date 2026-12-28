"""File names that a Mac or Windows disk takes for one: the same but for upper and lower case. Two scripts count even
with different endings (`Papers.tsx`, `papers.ts`), because an import leaves the ending out.

    python3 -I rust/tools/maccheck/names.py"""
import collections
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
SCRIPTS = {".ts", ".tsx", ".js", ".jsx", ".mjs"}
files = subprocess.run(["git", "-C", str(ROOT), "ls-files", "-z"], capture_output=True, text=True, check=True).stdout.split("\0")
seen = collections.defaultdict(set)
for f in filter(None, files):
    p = Path(f)
    name = str(p.with_suffix("")) if p.suffix in SCRIPTS else f
    seen[name.lower()].add(name)
same = [sorted(names) for names in seen.values() if len(names) > 1]
for names in same:
    print("one file on a Mac or Windows disk, so rename one: " + " and ".join(names))
sys.exit(1 if same else 0)
