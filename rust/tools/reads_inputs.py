"""Writes rust/reads-probe-rs/inputs.jsonl: real-world inputs for rust/tools/reads_probe.py (rules as people write
them, search-box queries, transcript lines as whisper.cpp writes them), beyond what rust-anything generates.

    python3.11 -I rust/tools/reads_inputs.py
"""

import json
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))
sys.path.insert(0, str(REPO / "rust" / "tools"))

import reads_probe as P  # noqa: E402

OUT = REPO / "rust" / "reads-probe-rs" / "inputs.jsonl"

RULES = [
    "transcript ~ /party|launch/ and (duration > 10m or voice = Ali) and not folder contains Archive "
    "and line(speaker = Ali and transcript has payment)",
    "transcript contains party", "transcript doesn't contain party", "transcript does not contain x",
    "transcript not contains x", "said has \"car payment\" lahore", "said has any karachi lahore",
    "translation not has any launch", "transcript has part*", "speaker is Ali", "speaker = 'Ali Khan'",
    "speaker is not S1", "speaker in [Ali, Sara, \"Bilal Khan\"]", "speaker not in (S1, S2)", "speaker in Ali, Sara",
    "line_language is roman-urdu", "time > 5m", "time between 1m and 5m", "time between 1:00, 2:30",
    "name starts with WA", "name ends with .m4a", "folder contains WhatsApp", "path matches /\\/2024\\//",
    "format is m4a", "format in [mp3, m4a, opus]", "date on 2024-03-01", "date after 2024-03", "date before 2025",
    "date until 2024-12-31", "date between 2024-01 and 2024-06", "date within 30d", "date not within 1y",
    "date since yesterday", "date on today", "added within 2w", "modified before 2024-03-01 14:30",
    "duration > 10m", "duration >= 1h30m", "duration < 90", "duration = 10m", "duration != 5m", "duration between 5m and 30m",
    "length is 1:30:00", "size > 20MB", "size < 1.5G", "size = 100", "size between 1MB, 1GB", "video", "not video",
    "video is true", "video is false", "edited", "translated and edited", "tags contains interview",
    "tags.title contains interview", "quality.snr_db > 15", "quality.snr_db between 10 and 20", "settings.model is large",
    "title is set", "title is empty", "description is not empty", "notes contains todo", "search has party",
    "search has any party launch", "search not has holiday", "anything contains Lahore", "status is ok",
    "status is 'in progress'", "status in [failed, skipped]", "language is en", "transcribed within 7d", "lines > 100",
    "words >= 500", "urdu_share > 50", "model is large-v3", "voice is Ali", "voice is not Ali", "voice in [Ali, Sara]",
    "voice is empty", "voice is set", "speakers >= 3", "ai_notes contains summary", "ai_notes is set",
    "collection is Clients", "collection in [Clients, Work]", "collection is not Clients", "in is Clients",
    "views > 5", "views = 0", "viewed within 30d", "codec is aac", "sample_rate >= 44100", "bit_rate > 128",
    "channels is stereo", "field.venue is Lahore", "field.budget > 1000", "fields.Guests contains Ali",
    "field.venue contains 'o''brien'", "line(speaker = Ali and transcript has payment) at least 3 lines",
    "line(transcript ~ /\\bpaise?\\b/c) at least 2 times", "transcript has payment at least 3 lines",
    "transcript ~ /Party/c", "transcript !~ /x/", "transcript =~ /a+/", "not (duration > 10m or size > 1G)",
    "not not video", "(transcript has a or transcript has b) and (speaker = x or speaker = y)",
    "transcript contains \"he said \\\"hi\\\"\"", "transcript contains 'it\\'s'", "transcript is \"\"",
    "speaker = Ālī", "transcript contains İstanbul", "transcript has naïve café", "transcript has شادی",
    "transcript contains 😀", "duration > 1h and", "duration >", "duration", "transcript", "foo contains x",
    "transcript blah x", "transcript contains", "transcript contains two words", "transcript ~ /unclosed",
    "transcript ~ /(/", "transcript ~ //", "transcript contains 'open", "line(line(transcript has x))",
    "line(transcript has x", "duration between 5m", "date on 2024-13-01", "date within forever", "size > lots",
    "duration > abc", "video is x", "video = 1", "and", "or x", "transcript has", "transcript has \"\"",
    "transcript has and", "transcript in []", "transcript in [a,", "date between 2024 and", "speaker = Ali)",
    "speaker = Ali extra", "transcript has x at least", "transcript has x at least two", "TRANSCRIPT CONTAINS X",
    "Transcript Has Party AND Speaker Is Ali", "duration is 10m", "date = 2024-03-01", "date > 2024",
    "date >= 2024-02", "date < 2024-02-29", "date <= 2023-12", "speaker != Ali", "speaker == Ali",
    "tags.title-x contains a", "tags.? contains a", "quality.a.b.c > 1", "field. contains x",
    "transcript contains x\tand speaker = y", "   ", "",
]

NODES = [
    None, {}, {"all": []}, {"any": []}, {"not": {}}, {"all": "x"}, {"any": [1]}, {"line": {"field": "speaker", "op": "is",
                                                                                   "value": "Ali"}, "min": "2"},
    {"line": {"line": {"field": "transcript", "op": "has", "value": "x"}}}, {"field": "duration"},
    {"field": "video"}, {"field": "video", "op": "is"}, {"field": "nope", "op": "is", "value": "x"},
    {"field": "transcript", "op": "contains", "value": ""}, {"field": "transcript", "op": "contains", "value": []},
    {"field": "transcript", "op": "contains", "value": 0}, {"field": "transcript", "op": "contains", "value": 5},
    {"field": "transcript", "op": "contains", "value": ["a", "b"]}, {"field": "duration", "op": ">", "value": 10},
    {"field": "duration", "op": ">", "value": 2.5}, {"field": "duration", "op": ">", "value": True},
    {"field": "duration", "op": "between", "value": [1, "5m"]}, {"field": "duration", "op": "between", "value": [1]},
    {"field": "size", "op": "=", "value": 0}, {"field": "size", "op": ">", "value": "1.2.3"},
    {"field": "lines", "op": ">", "value": None}, {"field": "lines", "op": ">", "value": "x"},
    {"field": "lines", "op": ">", "value": [1]}, {"field": "speakers", "op": "between", "value": "1 .. 3"},
    {"field": "date", "op": "between", "value": ["2024-01-01", "2024-02"]}, {"field": "date", "op": "on", "value": 2024},
    {"field": "date", "op": "within", "value": 30}, {"field": "collection", "op": "is", "value": 7},
    {"field": "collection", "op": "in", "value": "A, B\nC"}, {"field": "collection", "op": "contains", "value": "x"},
    {"field": "voice", "op": "not in", "value": ["Ali"]}, {"field": "voice", "op": "is empty"},
    {"field": "search", "op": "has", "value": "party \"car payment\""}, {"field": "search", "op": "contains",
                                                                         "value": "x"},
    {"field": "search", "op": "not has any", "value": "a b"}, {"field": "transcript", "op": "has", "value": "x",
                                                               "min": 3},
    {"field": "transcript", "op": "has", "value": "x", "min": "abc"}, {"field": "speaker", "op": "is", "value": "x",
                                                                       "min": 2},
    {"field": "speaker", "op": "is", "value": "x", "min": "z"}, {"field": "transcript", "op": "matches",
                                                                  "value": "a(b", "case": True},
    {"field": "transcript", "op": "matches", "value": "", "case": False}, {"field": "notes", "op": "has any",
                                                                          "value": "a b"},
    {"field": "field.budget", "op": "between", "value": [1, 2]}, {"field": "field.tags", "op": "has", "value": "x"},
    {"field": "quality.snr", "op": "is", "value": 3}, {"field": " Transcript ", "op": " CONTAINS ", "value": "x"},
    {"field": "transcript", "op": None, "value": "x"}, {"field": "transcript", "op": 5, "value": "x"},
    {"field": None}, {"field": 5, "op": "is", "value": 1}, {"field": "time", "op": "=", "value": "1:00"},
    {"field": "status", "op": "older than", "value": "x"}, {"field": "date", "op": "older than", "value": "30d"},
    {"field": "date", "op": "since", "value": "2024"}, {"field": "name", "op": "one of", "value": "a,b"},
    {"field": "name", "op": "none of", "value": ["a"]}, {"field": "name", "op": "equals", "value": "a"},
    {"field": "name", "op": "includes", "value": "a"}, {"field": "name", "op": "has all", "value": "a b"},
    {"field": "name", "op": "any of", "value": "a b"}, {"field": "name", "op": "regex", "value": "a"},
    {"any": [{"field": "speaker", "op": "is", "value": "Ali"}, {"not": {"field": "transcript", "op": "has",
                                                                        "value": "x"}}]},
    {"all": [{"field": "search", "op": "has", "value": "lahore"}, {"line": {"all": [{"field": "speaker", "op": "is",
                                                                                     "value": "Ali"}]}}]},
    "transcript contains x", 5, [1, 2],
]

SEARCHES = [
    "party", "party AND (lahore OR karachi) -holiday speaker:Ali duration>10m", "\"car payment\"", "\"unclosed",
    "a OR", "OR a", "a AND", "AND", "NOT", "NOT a", "!a", "a & b", "a | b", "a && b || c", "a -b +c", "-", "--x", "-5",
    "-1.5", "-1,000", "+x", "(a b", "a b)", ")", "((a)", "speaker:Ali", "speaker:\"Ali Khan\"", "speaker!=Ali",
    "said:party", "said:\"car payment\"", "title:hello", "notes:todo", "folder:WhatsApp", "lang:en", "status:completed",
    "status:\"in progress\"", "kind:failed", "status:music", "in:Clients", "collection:Work", "year:2024", "year>2023",
    "year>=2024", "year<2024", "year<=2024", "year:0000", "after:2024-03", "since:2024", "from:yesterday",
    "before:2025", "until:2024-12-31", "to:today", "date:2024-03-01", "recorded>2024", "added<=2024-01",
    "viewed>2026-01", "duration>10m", "duration<=1h", "length:5m", "size<50MB", "words>500", "speakers>=3",
    "views>5", "urdu>50", "lines=10", "is:edited", "has:notes", "is:video", "is:audio", "has:ai", "is:nothing",
    "venue:Lahore", "budget>1000", "field.venue:Lahore", "fields.x=1", "123:abc", "http://example.com",
    "https://x.y/z", "mailto:a@b", "ftp:x", "a:b:c", "x:", "x:\"\"", "x=\"a b\"", "*", "**x**", "shaad*", "??",
    "naïve café", "شادی", "İstanbul", "😀 party", "a\tb", "AND OR NOT", "and or not", "a and b", "a or b",
    "lahore OR karachi OR", "tags:interview", "ai:summary", "summary:x", "model:large", "codec:aac", "ext:m4a",
    "format:mp3", "path:/x/y", "file:WA0001", "name:x", "dir:x", "translation:x", "transcript:x", "who:Ali", "",
]

LINES = [
    "nahi nahi nahi nahi nahi", "haan haan haan", "yaar  ,  sun  .", "i think i'm right", "thank you.", "Thanks for watching!",
    "[Music]", "[BLANK_AUDIO]", "(soft music) hello", "*laughs* okay", "♪ la la ♪ words", "🎵", "सब्सक्राइब",
    "hello sab ko subscribe", "...", "  ", "Kya haal hai?? acha!!", "a a a b b b c c c", "one two one two one two",
    "ä ö ü", "ßtraße", "ǆemal", "ⓐbc", "١٢٣ abc", "x", "The THE the the", "music", "you", "bye bye bye bye",
]


def main() -> None:
    lines = []

    def add(fn: str, *args) -> None:
        lines.append(json.dumps({"fn": fn, "args": list(args)}, ensure_ascii=False))

    for r in RULES:
        add("rule_parse", r)
        node = P.rule_parse(r)
        if isinstance(node, dict) and "error" not in node:
            NODES.append(node)
        add("rule_check", r)
    for n in NODES:
        for fts in (True, False):
            add("rule_compile", n, fts, None)
            add("rule_hint", n, fts)
        add("rule_check", n)
        add("rule_text", n)
        add("rule_normalize", n)
        add("rule_custom", n)
        add("rule_positive", n)
        add("rule_unknown", n, ["venue", "Guests"])
    add("rule_compile", {"field": "search", "op": "has", "value": "parti \"x y\" launch"}, True,
        {"parti": [3, 1], "Launch": [2]})
    add("rule_compile", {"field": "search", "op": "has any", "value": "parti launch"}, True, {"parti": []})
    for q in SEARCHES:
        for fn in ("search_parse", "search_plain", "search_operators", "search_boolean"):
            add(fn, q)
        add("search_rule", q, None, "", "", None, None)
        node, pos = P.search_parse(q)
        add("search_fts", pos)
        if node is not None:
            add("rule_compile", node, True, None)
            add("rule_text", node)
    for f in [None, {}, {"kind": ["ok"]}, {"kind": ["ok", "failed", ""]}, {"language": ["en"]}, {"folder": [None, "x"]},
              {"voice": ["Ali", "Sara"]}, {"collection": ["Clients"]}, {"year": ["2024"]}, {"month": ["2024-03", "2024-04"]},
              {"length": ["< 1 min", "> 1 h", "1-5 min", "?"]}, {"views": ["viewed once", "more than 20 views", "x"]},
              {"media": ["video"]}, {"media": ["audio"]}, {"edited": ["1"]}, {"ai": ["1"]}, {"other": ["x"]},
              {"format": ["m4a", "mp3"]}]:
        add("search_rule", "", f, "", "", None, None)
    add("search_rule", "party", {"kind": ["ok"]}, "2024-01-01", "2024-12-31", 1.5, 90)
    add("search_rule", "", None, "", "", 0, 0.25)
    for name in ["transcript", "TEXT", " Who ", "field.venue", "fields.x'y", "tags.title", "quality.snr_db",
                 "settings.a-b.c", "quality.", "x.y", None, "", 7, ["a"], {"a": 1}, "ai", "in", "kind", "lang"]:
        add("rule_field", name)
    for v in ["a b", "\"a  b\" c", "'x'", "*", "\"\"", "", None, 5, ["a", "b"], "x \"unclosed"]:
        add("rule_terms", v)
    for w in ["2024-03-01", "2024-03-01 14:30", "2024-03-01T14:30:00", "2024-03-01t14:30", "2024-03", "2024", "today",
              "yesterday", "now", "30d", "6mo", "1y", "2h30m", "x", "2024-02-30", "2024-03-01 9:30", "0000", "٢٠٢٤",
              " Today ", "1:30:00", ""]:
        add("when", w)
    for l in LINES:
        add("collapse", l, 2)
        add("punctuate", l, "english")
        add("punctuate", l, "roman-urdu")
        add("annotations", l)
        add("hallucination", l)
        add("key", l)
        add("line_language", l)
        add("tokens", l, 3)
        add("tokens", l, 1)
        add("chunks", l)
        add("norm", l)
    segs = [[i * 2.0, i * 2.0 + 1.5, l] for i, l in enumerate(LINES)] + [[None, None, "untimed"], [5.0, 4.0, "back"]]
    add("clean", segs, "english")
    add("clean", segs, "roman-urdu")
    add("clean", [[0, 1, "one two three four"], [1, 2, "five six seven eight"], [2, 3, "one two three four"]], "")
    add("srt", segs)
    add("srt", [])
    add("parse_srt", P.srt(segs))
    add("parse_srt", "1\r\n00:00:01,000 --> 00:00:02,500\r\nhello\r\n\r\n2\n00:00:03.000-->00:00:04,000\nx\ny\n")
    add("srt_seconds", "00:00:01,500 --> 00:00:02,250")
    add("srt_seconds", " 1:2:3.4 --> 5:6:7,8")
    add("dialog", segs[:5], ["S1", None, "S2", "S1", "Ali"], {"S1": "Bilal"})
    add("dialog", segs[:3], ["S1"], None)
    add("transcript_doc", "/x/./y//z.m4a", segs[:4], ["S1", None, "S2"], ["a", "b"], {"language": "en", "file": "f"})
    add("transcript_doc", "", [], [], None, None)
    add("probe_language", LINES)
    add("probe_language", ["the and are was were of that it for with on this be have has not you we"])
    add("probe_language", ["hai hain hun hoon tha thi thay rahe raha rahi ka ki ke ko se mein me"])
    add("probe_language", ["hai hain hun hoon tha thi thay the and are was were of that it for with"])
    for t in [0, 59.9995, 3599.9996, 3723.5, -5, 1e9, 0.0625, None, 86399.99]:
        add("hms", t, True)
        add("hms", t, False)
    for s in ["party, launch; Ali", "", "  ,;  ", "Café"]:
        add("extra_stopwords", s)
    words = [{"word": w, "count": c, "weight": wt} for w, c, wt in
             [("party", 40, 1.0), ("lahore", 20, 0.5), ("<b>&", 3, 0.1), ("karachi", 10, 0.25), ("x", 1, 0)]]
    add("svg", words, 900, 440, "Words")
    add("svg", words * 8, 300, 200, "")
    add("svg", [], 900, 440, "a \"title\" & <x>")
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{len(lines)} inputs -> {OUT}")


if __name__ == "__main__":
    main()
