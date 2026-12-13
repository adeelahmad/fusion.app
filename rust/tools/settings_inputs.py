"""Writes rust/settings/inputs.jsonl: the real inputs the settings unit is recorded on (with the generated
ones), for `rust-anything record rust/settings --inputs rust/settings/inputs.jsonl` under settings_env.sh.

Reads come first, then the writes (config.yml, secrets.yml), then reads that see what was written.
"""

import json
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "rust" / "settings" / "inputs.jsonl"
WORK = "/tmp/pytts-rust-settings"
CONFIGS = f"{WORK}/configs"
sys.path.insert(0, str(REPO))

from pytts import settings as S  # noqa: E402

cases = []


def call(fn, *args):
    cases.append({"fn": fn, "args": list(args)})


def conversions() -> None:
    bools = [True, False, "yes", "No ", "1", "0", "y", "on", "off", "", 1, 0, 1.0, None, " TRUE ", [], "ＴＲＵＥ"]
    ints = ["4", " 4 ", "+4", "-4", "4_0", "٤٢", "4.0", 4.9, True, None, "", "abc", [1], "0x10", "1e3", "_4", "4__0",
            -0.5, " 4　"]
    floats = ["0.7", "7e-1", " .5 ", "1_000.5", "inf", "-Infinity", "nan", "abc", 1, True, None, "", "١.٥", [0.5],
              "1e400", "-0", "0x1p3", "1.5e-7", 2]
    lists = [["txt", " srt ", "", 5, None, 1.5], "txt, srt,,", "", "a,b", [], [[1, 2]], {"a": 1}, None, 7,
             "　x　,y"]
    items = ["[{name: q, step: restore, command: x}]", "", "not: [valid", "a string", None, [],
             [{"name": "x"}], "{a: 1}", 5, "- a\n- b", "   "]
    texts = [True, False, None, 5, 1.5, 1e16, 1e-05, 0.1 + 0.2, [1, "a", None, True, 2.0], {"k": "v", "n": [1]},
             "héllo", "", ["it's", 'say "hi"', "tab\there", "nl\nx", "\x07", "é", "​"], -0.0, 12345678901234567890]
    for v in bools:
        call("coerce", "prepare", v)
    for v in ints:
        call("coerce", "workers", v)
    for v in floats:
        call("coerce", "group_sim", v)
    for v in lists:
        call("coerce", "outputs", v)
    for v in items:
        call("coerce", "repair_tools", v)
    for name in ("enhance", "diarize", "language"):
        for v in texts:
            call("coerce", name, v)
    call("coerce", "nope", 1)


def reads() -> None:
    for name in S.FIELDS:
        call("default_of", name)
    call("default_of", "nope")
    call("editable")
    call("describe", None)
    call("describe", ["openai", "azure"])
    call("describe", [])
    call("detect_device")
    call("read_secrets")
    for p, root in (("", "/r"), ("a/b", "/r"), ("/abs", "/r"), ("~/x", "/r"), ("~", "/r"), ("~nouser/x", "/r"),
                    ("./a", "/r"), ("a", "rel/root"), ("a/../b", "/r"), ("a", "/"), ("~root/x", "/r")):
        call("resolve_path", p, root)
    for c in (f"{WORK}/checkout", f"{WORK}/checkout2", f"{WORK}/none", ""):
        call("built_whisper", c)
    for s, root in (("whisper.cpp/build/bin/whisper-cli", f"{WORK}/root"), ("checkout/build/bin/whisper-cli", WORK),
                    ("checkout2/build/bin/Release/whisper-cli", WORK), ("", WORK), ("/usr/bin/env", WORK),
                    (f"{WORK}/checkout", WORK)):
        call("find_whisper", s, root)
    for name in ("yaml11", "batch", "lists", "bad-int", "bad-choice", "not-a-mapping", "broken", "empty",
                 "pytts-section", "missing"):
        call("read_config", f"{CONFIGS}/{name}.yml")


def loads() -> None:
    flags = [{}, {"workers": "4"}, {"workers": None, "language": "ur"}, {"unknown": 1}, {"workers": "x"},
             {"existing": "nope"}, {"existing": "Backup"}, {"outputs": "txt,json,json,dialog"}, {"outputs": "pdf"},
             {"model": "turbo"}, {"model": "hf:repo/file.bin"}, {"model": "~/m.bin"}, {"db": "off"},
             {"db": "~/x.db"}, {"report": "~/r.jsonl"}, {"overwrite": True}, {"extensions": ".MP3, wav"},
             {"device": "CUDA"}, {"device": "tpu"}, {"diarize": "PYANNOTE"}, {"diarize": "maybe"},
             {"search_engine": "Sonic"}, {"search_engine": "grep"}, {"same_recording": "Skip"},
             {"same_recording": "x"}, {"denoiser": "inworld"}, {"denoiser": "x"}, {"date_field": "recorded"},
             {"date_field": "x"}, {"within": "7d"}, {"within": "soon"}, {"min_size": "1.5G"}, {"min_size": "lots"},
             {"max_duration": "1:30:00"}, {"max_duration": "forever"}, {"after": "2024-01-31"}, {"before": "x"},
             {"watch_ignore_presets": "system, NAS"}, {"watch_ignore_presets": ["bogus"]},
             {"threads": 0, "workers": 1}, {"workers": 0}, {"cpu_workers": 3}, {"translate_workers": 0},
             {"root": "/opt/x"}, {"whisper_bin": "/usr/bin/env"}, {"translator_dir": "../tr"},
             {"voice_model": "models/cam.onnx"}, {"whisper_args": "  -sns  "}, {"enhance": "  auto  "},
             {"enhance": None}, {"repair_tools": "[{name: q, step: s, command: c}]"}, {"repair_tools": "{a: 1}"},
             {"group_sim": "high"}, {"prepare": "nah"}, {"graph_owner_names": "Sam, Ali"}]
    for f in flags:
        call("load", f, None)
    for name in ("yaml11", "batch", "lists", "bad-int", "bad-choice", "not-a-mapping", "broken", "empty",
                 "pytts-section"):
        call("load", {}, f"{CONFIGS}/{name}.yml")
    call("load", {}, "/nonexistent/config.yml")
    call("load", {"workers": 7}, f"{CONFIGS}/batch.yml")
    envs = [({"PYTTS_WORKERS": "6"}, {}), ({"PYTTS_WORKERS": "6"}, {"workers": 2}),
            ({"WFT__BATCH__MODEL": "turbo"}, {}), ({"PYTTS_CONFIG": f"{CONFIGS}/batch.yml"}, {}),
            ({"WFT_CONFIG": f"{CONFIGS}/lists.yml"}, {}), ({"PYTTS_AI_API_KEY": "sk-env"}, {}),
            ({"PYTTS_UNKNOWN_THING": "1"}, {}), ({"PYTTS_GROUP_SIM": "high"}, {}),
            ({"PYTTS_WORKERS": "6", "WFT__BATCH__WORKERS": "9"}, {}), ({"PYTTS_CONFIG": "/nonexistent.yml"}, {})]
    for env, f in envs:
        call("load_with_env", env, f, None)
    finals = [{}, {"workers": 0}, {"existing": "Backup"}, {"outputs": ["json", "TXT", "srt", "json"]},
              {"outputs": ["pdf"]}, {"model": "large-v3"}, {"model": "/abs/model.bin"},
              {"model": "relative.bin", "root": "/opt/r"}, {"extensions": [" .MP3", "", "Wav"]}, {"db": "  OFF "},
              {"db": "none"}, {"watch_ignore_presets": ["System", " "]}, {"date_field": " Modified "},
              {"denoiser": "voice-isolator"}, {"enhance": None}, {"threads": 3}, {"translate_workers": 5},
              {"nope": 1}, {"workers": 3, "cpu_workers": 0}, {"overwrite": True, "existing": "skip"},
              {"existing": ""}, {"same_recording": ""}, {"search_engine": ""}, {"diarize": ""}, {"device": ""}]
    for f in finals:
        call("finalize", f)
    for f in ({}, {"ai_api_key": "sk-1"}, {"ai_api_key": ""}):
        call("as_dict", f)
    for c in (None, f"{CONFIGS}/yaml11.yml", f"{CONFIGS}/broken.yml", f"{CONFIGS}/not-a-mapping.yml",
              "/nonexistent.yml", f"{CONFIGS}/batch.yml"):
        call("raw_values", c)
    for env in ({"PYTTS_WORKERS": "6"}, {"PYTTS_CONFIG": f"{CONFIGS}/batch.yml"}, {"PYTTS_GROUP_SIM": "high"}):
        call("raw_values_with_env", env, None)
    for v, c in (({"workers": 4}, None), ({"workers": "x"}, None), ({"nope": 1}, None), ({"existing": "maybe"}, None),
                 ({"outputs": "pdf"}, None), ({"within": "soon"}, None), ({"workers": 4}, f"{CONFIGS}/bad-int.yml"),
                 ({}, f"{CONFIGS}/broken.yml"), ({"group_sim": "0.9"}, None)):
        call("check", v, c)


def writes() -> None:
    for name, value in (("ai_api_key", "sk-test-123"), ("ai_api_key", "has: colon # hash"), ("ai_api_key", "ключ"),
                        ("ai_api_key", "'quoted"), ("ai_api_key", ""), ("other", "x"), ("ai_api_key", "sk-again")):
        call("write_secret", name, value)
    call("read_secrets")
    edits = [{"workers": 4}, {"language": "off"}, {"outputs": ["txt", "json"]}, {"watch_dirs": ["~/A", "/b c"]},
             {"new_key": 1}, {"ai_api_key": "x"}, {"workers": "x"}, {"model": "turbo", "max_duration": "1:30:00"},
             {"repair_tools": [{"name": "q", "step": "restore", "command": "python i.py {in} {out}"}]},
             {"iiif_base": "http://x/#frag"}, {"group_sim": 0.75}, {"ai_temperature": 1e-05}, {"enhance": ""},
             {"node_name": "Adeel's Mac"}, {"node_name": "'quoted"}, {"web_host": "0.0.0.0"},
             {"stopwords_add": "acha, theek"}, {"node_name": "naam: kuch"}, {"node_name": "#hash"},
             {"node_name": "ok #not"}, {"node_name": "- dash"}, {"node_name": "yes"}, {"node_name": "2024-01-31"},
             {"node_name": "1:30"}, {"node_name": "ﷺ نام"}, {"node_name": "tab\tin"}, {"node_name": "line\nbreak"},
             {"node_name": " lead"}, {"node_name": "trail "}, {"node_name": "null"}, {"node_name": "~"},
             {"node_name": "@at"}, {"node_name": "x" * 120}, {"watch_dirs": []}, {"node_weight": 1e16},
             {"node_weight": 2.0}, {"prepare": False}, {"peer_remotes": [{"node": "abc", "remote": "r1"}]},
             {"graph_owner_names": ["Sam", "O'Neil", "a, b"]}, {"workers": 5}]
    for values in edits:
        call("set_config_values", values)
    call("raw_values", None)
    call("load", {}, None)
    call("describe", None)


def main() -> None:
    conversions()
    reads()
    loads()
    writes()
    OUT.parent.mkdir(parents=True, exist_ok=True)
    with OUT.open("w", encoding="utf-8") as f:
        for c in cases:
            f.write(json.dumps(c, ensure_ascii=False) + "\n")
    print(f"{len(cases)} inputs -> {OUT.relative_to(REPO)}")


if __name__ == "__main__":
    main()
