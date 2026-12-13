"""Compares select.parse_media_date with its Rust port (fusion-config's examples/mediadate.rs) on
generated date tags: ISO forms, week dates, zones, Unicode digits, DST edges in the local zone.

    cd rust/config && cargo build --example mediadate && python3.11 ../tools/mediadate_check.py
"""

import itertools
import json
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))
from pytts.select import parse_media_date  # noqa: E402

BIN = REPO / "rust" / "config" / "target" / "debug" / "examples" / "mediadate"


def cases():
    dates = ["2023-05-02", "20230502", "2023-W18-2", "2023W182", "2023-W18", "2023W18", "2024-02-29", "2023-02-29",
             "0001-01-01", "9999-12-31", "0000-01-01", "2023-13-01", "2023-00-10", "2020-W53-7", "2021-W53-1",
             "2023-122", "1800-06-15", "2024-04-07", "2024-10-06", "2023-5-02", "２０２３-05-02", "٢٠٢٣-05-02"]
    times = ["", "T10", "T10:11", "T10:11:12", "T101112", "T1011", "T10:11:12.5", "T10:11:12,123456789",
             "T10:11:12.000000Z", "T10:11:12+05:30", "T10:11:12-02:30:15.25", "T10:11:12+24:00", "T10:11:12Z ",
             " 10:11:12", " 02:30:00", " 03:30:00", "T02:30", "T23:59:59.999999", "T24:00", "T10:61",
             "T10:11:12+0530", "T10:11:12-05", "é10:11", "T10:11:12.", "x10:11", "T10:11:12+05:30Z"]
    for d, t in itertools.product(dates, times):
        yield d + t
    for s in ["2023", "2023/05", "2023:05:02 10:11:12", "2023/5/01", "202305", "2023xyz", "2023-05-02xx", " 2023 ",
              "garbage", "", "0", "1999-12-31T23:59:60", "2023-05-02T10:11:12.000000Z", "2023-05-02 10:11:12",
              "Z2023", "2023-05-02T10:11:12ZZ", "2023-05-02 10:11:12Z", "２０２３", "１９９９/１２/３１"]:
        yield s
    yield from [2023, 2023.0, 0, 1.5, True, None, [], [2023], {"a": 1}, 20230502]


def main() -> None:
    values = list(cases())
    lines = "\n".join(json.dumps(v, ensure_ascii=False) for v in values) + "\n"
    out = subprocess.run([str(BIN)], input=lines, capture_output=True, text=True, check=True).stdout.splitlines()
    bad = 0
    for v, got in zip(values, out):
        want = parse_media_date(v)
        got = json.loads(got)
        if isinstance(got, dict):
            got = float(got["$float"]) if "$float" in got else got
        if want != got:
            bad += 1
            print(f"DIFF {v!r}: python {want!r}, rust {got!r}")
    print(f"{len(values) - bad}/{len(values)} the same")


if __name__ == "__main__":
    main()
