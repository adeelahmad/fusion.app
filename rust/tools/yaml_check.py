"""Checks rust/pycompat's YAML against PyYAML on many documents and values: what safe_load reads (or which
error it raises, and its text) and what safe_dump writes, with the options pytts uses.

    cargo build --release --example yamlcheck --manifest-path rust/pycompat/Cargo.toml
    python3.11 rust/tools/yaml_check.py rust/pycompat/target/release/examples/yamlcheck
"""

import json
import random
import subprocess
import sys

import yaml

DOCS = [
    "", "a: 1", "a: no", "a: off\nb: On\nc: YES", "a: 1:30:00", "a: 0755", "a: 0o17", "a: 0b101", "a: 0x1F",
    "a: 1_000", "a: +12", "a: -0", "a: 7e-1", "a: 1.5e3", "a: 1.5e+3", "a: .5", "a: 5.", "a: .inf", "a: -.INF",
    "a: .nan", "a: 1:30.5", "a: ~", "a: null", "a: Null", "a:", "a: ''", "a: 2024-01-31", "a: 2024-1-3 4:05:06",
    "a: 2024-01-31T10:00:00Z", "a: 2024-01-31 10:00:00.5 +05:30", "a: 2024-01-31t10:00:00-08",
    "a: 2024-02-30", "a: 2024-13-01", "a: 0000-01-01", "a: 2024-01-31T25:00:00", "a: '2024-01-31'",
    "a: [1, 2", "a: [1, 2]\nb: {c: d}", "workers: [1, 2\n", "a: b: c", "a:\n  - x\n  - y\n", "- a\n- b",
    "- a\n-b", "key: value # comment", "key: 'it''s'", 'key: "tab\\tx \\u00e9"', "a: &x {b: 1}\nc: *x",
    "base: &b {x: 1, y: 2}\nc:\n  <<: *b\n  y: 3\n", "c:\n  <<: [{x: 1}, {x: 2, z: 3}]\n", "a: *nope",
    "? [1, 2]\n: x", "[1, 2]: x", "a: =", "=: a", "a: <<", "<<: 1", "--- a\n--- b", "---\na: 1\n...\n",
    "a: 1\na: 2", "a: |\n  line1\n  line2\n", "a: >\n  folded\n  text\n", "!!str 5", "a: !!int '7'",
    "a: !!float 1", "a: !!bool yes", "a: !custom x", "a: !!python/object:os.system x", "\t- a",
    "a:\tb", "a: b\t", "a: 'x", 'a: "x', "a: [b, c]]", "{a: 1}}", "a: 1\n b: 2", "  a: 1\nb: 2",
    "a: @x", "a: `x", "a: %x", "%YAML 1.1\n---\na: 1", "a: \x07", "\ufeffa: 1", "a: b\x00",
    "workers: 3  # three\nlanguage: ur\noutputs: [txt, srt]\nwatch_dirs:\n  - ~/A\n  - /b c\nweb_port: 8000\n",
    "batch:\n  workers: 5\n  model: turbo\n", "pytts:\n  workers: 2\nbatch:\n  workers: 9\n", "- just\n- a list\n",
    "a: [x: 1, y]", "a: {x, y: 2}", "a: !!set {x, y}", "a: -", "a: - b", "a: ? b", "a: :b", "a: b:", "a: 'b' c",
    "1: x", "1.5: x", "null: x", "yes: x", "2024-01-31: x", "a: 12345678901234567890", "a: 0.1", "a: 1e400",
    "a: 9:99", "a: 190:20:30", "a: -1:30", "a: 1__2", "a: 0_7", "a: 0b", "a: 0x", "a: +.5", "a: ._5",
    "a: |\n\tx\n", "a: |\n  x\n\ty\n", "a: |\n  x\ty\n", "a: |\t\n  x\n", "a: | #c\tx\n  y\n", "a: 'x\ty'",
    'a: "x\ty"', "a: [x,\ty]", "a:  \t", "a: x \t# c", "#c\ta", "a: 1 #c\tx", "- a\t", "a: >\n  x\n\t\n",
    "a: |\n  x\n  \t\n", "workers:\t3", "a: 1\n\tb: 2", "a: [1, 2,]", "a: {b: 1,}", "a: [1 2]", "a:\n- 1\n - 2",
    "a: b\n  c: d", "a:\n  b: 1\n c: 2", "- a\nb: 1", "a: 1\n- b", "a: 'unterminated\n", 'a: "bad \\q escape"',
    'a: "\\x4"', "&a [1]: x", "a: *", "a: &", "a: !<tag> x", "? a\n? b", "a: [", "a: {", "]", "}", ":", "- - a",
    "- a: 1\n  b: 2", "a: |2\n  x", "a: |-\n  x\n", "a: >+\n  x\n\n", "a: | # c\n  x", "a: 1\n... x",
    "a: b\n#c\n d", "a: -,", "[-, x]", "a: b # c\n  # d\n", "a: 'x' #c", "a: 'x'#c", "a:\n  - b\n  -c",
    "a: 'it''s'\nb: \"q\\\"q\"", "a: x\n---\nb: [1", "a: 2024-02-30\nb: [1", "a: *b\nb: &b 1",
    "key with spaces: v", "a: b c d", "a: 'x'\n  'y'", "a: x\n  y\n  z", "a: >-\n  x\n\n  y\n", "{a: [b, {c: d}]}",
    "a: [b, {c: d}, [e]]", "? |\n  x\n: y", "a: !!str", "a: !!null ''", "a: !!int x", "a: !!float x",
    "a: !!timestamp 2024-02-30", "a: !!bool maybe", "a: 0o7", "a: 1:2:3:4", "a: 08", "a: 0.5:1",
    "a: |\n  x", "a: >\n  x", "a: |+\n  x", "a: |-\n  x", "a: |\n  x\n\n", "a: |+\n  x\n\n", "a: >\n  x\n  y",
    "- |\n  x", "a: |\n  x\nb: 1", "a: |\n", "a: |",
    # mistakes, for the error's text: a value with no key, stray brackets, block scalar headers, escapes,
    # anchors and aliases, merges, two documents, unhashable keys, ints int() refuses
    ": x", "a: 1\n: 2", "? \n: x", "{: x}", "[: x]", "a:\n  : x", "- : x", "[1]]", "a:\n  b: [1]]", "- [1]]",
    "'b' c", "a: 1\n - b", "a:\n  b: 1\n - c", "- a\n  b: 1", "a:\n  - b\n c", "a: | \t\n x", "a: |+\t\n x",
    "a: |2-\t\n  x", "a: [b\n", "a: {b: c", "x: *y", 'a: "\\u12"', "&", "a: &\n", "*", "- *", "a: 0b_",
    "a: 0x_", "a: -0b_", "a: &x 1\nb:\n  <<: *x", "b:\n  <<: [1, {c: 2}]", "b:\n  <<: [{c: 2}, [1]]",
    "a: 1\na: 2\n---\nb: 1", "a: 1\n--- \nb", "[a, b]\n--- x", "a:\n  - b\n  c: d", "? [a]\n: 1",
    "{a: 1}: 2", "[a]: 1", "a: 1\n]", "- a\n- b\n]",
]

TEXTS = ["", "x", "off", "yes", "No", "null", "~", "-", "- a", "-a", "a-", ":", "a:", ":a", "a: b", "a:b", "#x",
         "a #b", "a#b", "?", "? a", "?a", ",", "a,b", "a, b", "[x]", "{x}", "&a", "*a", "!a", "|", ">", "'", '"',
         "%", "@", "`", "---", "...", "--- x", "a---", " lead", "trail ", "two  spaces", "tab\tin", "nl\nin",
         "nl\n", "\nlead", "a\n\nb", "a \nb", "a\n b", "é", "ﷺ نام", "ключ", "😀", "\u2028", "\x85", "\xa0",
         "\ufeff", "\x07", "\x00", "\x1b", "\\", "back\\slash", "'quoted", "it's", 'say "hi"', "1", "1.5",
         "0x1F", "1:30", "2024-01-31", "1e5", ".inf", "=", "<<", "http://x/#frag", "a/b c", "~/A",
         "x" * 120, "word " * 30, ("ab " * 40).strip(), "é" * 90, "a" * 90 + " " + "b" * 10,
         "line one\nline two that is long " + "z" * 70, "Adeel's Mac", "naam: kuch", "O'Neil",
         "python i.py {in} {out}", " ", "  ", "a  ", "\t", "x\ty"]


def rand_text(r):
    alphabet = "ab :#-'\"\n\t,[]{}é😀\\x\u2028?!&*" + "abcdefgh  "
    return "".join(r.choice(alphabet) for _ in range(r.randint(0, 12)))


def values():
    for t in TEXTS:
        yield {"node_name": t}
        yield {t or "k": 1}
        yield [t, t]
    for v in [4, 0, -3, 12345678901234567890, 0.75, 2.0, 1e16, 1e-05, 1e300, -0.5, 0.1 + 0.2, True, False, None,
              [], {}, [[]], [{}], {"a": []}, {"a": {}}, ["txt", "json"],
              [{"name": "q", "step": "restore", "command": "python i.py {in} {out}"}],
              [{"node": "abc", "remote": "r1"}], {"b": 1, "a": 2, "c": [1, {"d": None}]},
              {"outer": {"inner": {"deep": ["x", "y"]}}}, [["a", "b"], ["c"]], {"k": ["a", ["b", "c"]]}]:
        yield {"v": v}
        yield v
    r = random.Random(7)
    for _ in range(400):
        yield {"k": rand_text(r)}
        yield [rand_text(r), {"x": rand_text(r)}]


def encode(v):
    if isinstance(v, float):
        if v != v or v in (float("inf"), float("-inf")):
            return {"$num": "NaN" if v != v else ("Infinity" if v > 0 else "-Infinity")}
        return v
    if isinstance(v, int) and not isinstance(v, bool) and abs(v) >= 2 ** 63:
        return {"$int": str(v)}
    if isinstance(v, list):
        return [encode(x) for x in v]
    if isinstance(v, dict):
        return {k: encode(x) for k, x in v.items()}
    return v


def main():
    exe = sys.argv[1]
    cases, want, texts = [], [], []
    for doc in DOCS:
        cases.append({"op": "load", "text": doc})
        try:
            want.append({"repr": repr(yaml.safe_load(doc))})
            texts.append(None)
        except Exception as e:  # noqa: BLE001
            want.append({"error": type(e).__name__})
            texts.append(str(e))
    for v in values():
        for flow, uni, width in ((True, True, 10_000), (False, False, 80), (False, True, 80), (True, False, 80)):
            cases.append({"op": "dump", "value": encode(v), "flow": flow, "unicode": uni, "width": width})
            want.append({"text": yaml.safe_dump(v, default_flow_style=flow, allow_unicode=uni, width=width)})
    got = subprocess.run([exe], input="\n".join(json.dumps(c, ensure_ascii=False) for c in cases) + "\n",
                         capture_output=True, text=True, check=True).stdout.split("\n")
    bad = 0
    worded, other = 0, []
    for c, w, g, text in zip(cases, want, got, texts + [None] * (len(cases) - len(texts))):
        g = json.loads(g)
        message = g.pop("message", "")
        if text is not None and "error" in g:
            if message == text:
                worded += 1
            else:
                other.append((c, text, message))
        if g != w:
            bad += 1
            if bad <= 40:
                print("MISMATCH", json.dumps(c, ensure_ascii=False)[:160])
                print("   python:", json.dumps(w, ensure_ascii=False)[:200])
                print("   rust:  ", json.dumps(g, ensure_ascii=False)[:200], message.split("\n")[0][:120])
    print(f"{len(cases) - bad}/{len(cases)} match")
    for c, text, message in other[:20]:
        print("WORDED OTHERWISE", json.dumps(c, ensure_ascii=False)[:120])
        print("   python:", text.replace("\n", " | ")[:220])
        print("   rust:  ", message.replace("\n", " | ")[:220])
    print(f"errors worded as PyYAML words them: {worded}/{worded + len(other)}")
    sys.exit(1 if bad or other else 0)


if __name__ == "__main__":
    main()
