#!/usr/bin/env python3
"""Write the model table in docs/models.md from the model registry (rust/ml/src/models.rs).

The registry is the source of truth: every model Fusion runs on its own, with what it is for, its file,
where it comes from (inside the binary, a pinned download, or pinned by its own code) and its licence.
This tool reads it and rewrites the part of docs/models.md between the `models:start` and `models:end`
markers. The rest of the page (Whisper, AI models, the arena, training) is written by hand.

    python3 -I rust/tools/models_doc.py          # rewrite the table
    python3 -I rust/tools/models_doc.py --check  # fail if docs/models.md is stale

A new model in the registry needs a line in GROUP (which section it goes in) and WHEN (when it is
fetched); without one it lands under "Other" with "First time a step needs it".
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REGISTRY = ROOT / "rust" / "ml" / "src" / "models.rs"
DOC = ROOT / "docs" / "models.md"
START = "<!-- models:start (rust/tools/models_doc.py writes this part) -->"
END = "<!-- models:end -->"

SECTIONS = [
    ("speech", "🎙️ Speech, voices and sound"),
    ("faces", "🙂 Faces"),
    ("pictures", "🖼️ Pictures and video"),
    ("text", "🔎 Text and search"),
    ("other", "Other"),
]

GROUP = {
    "silero-vad": "speech",
    "whisper-large-v3": "speech",
    "whisper-turbo": "speech",
    "whisper-light": "speech",
    "whisper-light-others": "speech",
    "campplus-voxceleb": "speech",
    "gtcrn": "speech",
    "sensevoice": "speech",
    "sensevoice-tokens": "speech",
    "clap-audio": "speech",
    "clap-text": "speech",
    "clap-tokenizer": "speech",
    "inavamos": "speech",
    "yunet": "faces",
    "sface": "faces",
    "gfpgan-1.4": "faces",
    "codeformer": "faces",
    "gaze": "faces",
    "clip-vision": "pictures",
    "clip-text": "pictures",
    "siglip2-vision": "pictures",
    "clip-tokenizer": "pictures",
    "real-esrgan-x2": "pictures",
    "real-esrgan-x4": "pictures",
    "yolox": "pictures",
    "owlv2": "pictures",
    "owlv2-tokenizer": "pictures",
    "florence-vision": "pictures",
    "florence-embed": "pictures",
    "florence-encoder": "pictures",
    "florence-decoder": "pictures",
    "florence-tokenizer": "pictures",
    "nsfw-vit": "pictures",
    "vitpose": "pictures",
    "slimsam-encoder": "pictures",
    "slimsam-decoder": "pictures",
    "names-english": "text",
    "names-english-words": "text",
    "names-many": "text",
    "names-many-words": "text",
    "minilm-multilingual": "text",
    "embeddinggemma-2": "text",
    "mp-hands": "pictures",
    "mp-face": "faces",
    "mp-face-full": "faces",
    "mp-face-full-sparse": "faces",
    "mp-pose-lite": "pictures",
    "mp-pose-full": "pictures",
    "mp-pose-heavy": "pictures",
    "mp-classes-lite0": "pictures",
    "mp-classes-lite2": "pictures",
    "mp-embed-small": "pictures",
    "mp-embed-large": "pictures",
    "mp-people": "pictures",
    "mp-people-wide": "pictures",
    "mp-parts": "pictures",
    "mp-hair": "pictures",
    "mp-things": "pictures",
    "mp-touch": "pictures",
    "mp-tracker": "pictures",
    "mp-tracker-quick": "pictures",
    "mp-rfdetr": "pictures",
    "mp-efficientdet": "pictures",
    "mp-yamnet": "speech",
    "mp-sentiment": "text",
    "mp-laya": "text",
    "mp-gliner-decide": "text",
    "mp-sentiment-words": "text",
    "mp-gliner-decide": "First time a decision node is set to GLiNER2.5-Decide",
    "mp-sentiment-words": "First `text.sentiment` with *Average of the words*",
    "phonon-31m-en": "First use of one of its voices in `text.speak` or voice chat",
    "embeddinggemma-2-media": "text",
    "embeddinggemma-300m": "text",
    "kokoro-82m": "speech",
    "phonon-31m-en": "speech",
    "pocket-tts": "speech",
    "mecab-ipadic": "speech",
    "parakeet-tdt-0.6b-v3": "speech",
    "music-text": "speech",
    "music-mapper": "speech",
    "music-style": "speech",
    "music-pieces": "speech",
    "music-temporal": "speech",
    "music-depth": "speech",
    "music-decoder": "speech",
    "mp-proofread": "text",
    "mp-summarise": "text",
}

WHEN = {
    "whisper-large-v3": "First transcription, or the first use of the microphone, unless you set another `model`",
    "whisper-turbo": "The same, when `model` is `turbo`",
    "whisper-light": "The same, when `model` is `light` (new installs without a graphics card)",
    "whisper-light-others": "The first speech in a language Parakeet doesn't know, when `model` is `light`",
    "campplus-voxceleb": "`fusion setup models`, or the first transcription that names voices",
    "gtcrn": "`fusion setup models`, or the first noise removal",
    "sensevoice": "First transcription with line tags",
    "sensevoice-tokens": "With SenseVoice",
    "clap-audio": "First sound search or sound tags (`sound.embed`)",
    "clap-text": "First sound search",
    "clap-tokenizer": "With CLAP",
    "music-text": "First music made (`make.music`, or music under an episode or a video)",
    "music-mapper": "With the music model",
    "music-style": "With the music model",
    "music-pieces": "With the music model",
    "music-temporal": "With the music model",
    "music-depth": "With the music model",
    "music-decoder": "With the music model",
    "inavamos": "First speech-or-music check (`classify`)",
    "sface": "Only once face recognition is turned on",
    "gfpgan-1.4": "First `image.restore_faces`",
    "codeformer": "Only when picked in `image.restore_faces`",
    "gaze": "First `image.gaze`",
    "clip-vision": "First picture or video frame indexed (the `pictures` workflow)",
    "siglip2-vision": "First picture that seems to show people doing something, or a kind of place",
    "clip-text": "First picture search by words",
    "clip-tokenizer": "With CLIP",
    "real-esrgan-x2": "First `image.upscale` at 2×",
    "real-esrgan-x4": "First `image.upscale` at 4×",
    "yolox": "First `image.detect`",
    "owlv2": "First `image.find` (find what you name)",
    "owlv2-tokenizer": "With OWLv2",
    "florence-vision": "First detailed caption, text or find with Florence-2",
    "florence-embed": "With Florence-2",
    "florence-encoder": "With Florence-2",
    "florence-decoder": "With Florence-2",
    "florence-tokenizer": "With Florence-2",
    "nsfw-vit": "First `image.moderate`",
    "vitpose": "First `image.pose`",
    "slimsam-encoder": "First `image.masks` (cut-outs)",
    "slimsam-decoder": "With SlimSAM",
    "names-english": "First English text or recording in the graph",
    "names-english-words": "With it",
    "names-many": "First text or recording in another language in the graph",
    "names-many-words": "With it",
    "minilm-multilingual": "First search by meaning, when no AI embeddings are set",
    "mp-hands": "First `image.hands` or `image.whole_body`",
    "mp-face": "First `image.face_mesh`, or `image.face_boxes` set to Near",
    "mp-face-full": "First `image.face_boxes` or `image.face_mesh`",
    "mp-face-full-sparse": "First `image.face_boxes` set to the quicker model",
    "mp-pose-lite": "First `image.pose3d` with the Lite model",
    "mp-pose-full": "First `image.pose3d` or `image.whole_body`",
    "mp-pose-heavy": "First `image.pose3d` with the Heavy model",
    "mp-classes-lite0": "First `image.classify`",
    "mp-classes-lite2": "First `image.classify` with Lite2",
    "mp-embed-small": "First `image.look`",
    "mp-embed-large": "First `image.look` with the large model",
    "mp-people": "First `image.cutout`",
    "mp-people-wide": "First `image.cutout` of people in a wide picture",
    "mp-parts": "First `image.cutout` of hair, skin and clothes",
    "mp-hair": "First `image.cutout` of hair",
    "mp-things": "First `image.cutout` of everyday things",
    "mp-touch": "First `image.touch`, or Cut out on a picture's page",
    "mp-tracker": "First `objects.follow`, or Follow things on Capture › Live at its finer size",
    "mp-tracker-quick": "First Follow things on Capture › Live",
    "mp-rfdetr": "First `image.detect` with RF-DETR",
    "mp-efficientdet": "First `image.detect` with EfficientDet",
    "mp-yamnet": "First `sound.classify`",
    "mp-sentiment": "First `text.sentiment` with MobileBERT",
    "mp-laya": "First `decide.choice`, `decide.yes_no` or `decide.score` on a text",
    "embeddinggemma-2-media": "First `media.embed`, or the first search with a picture",
    "embeddinggemma-300m": "When you add an index with it",
    "kokoro-82m": "First `text.speak`, or voice chat with Fusion's own voices",
    "pocket-tts": "First use of one of its voices in `text.speak` or voice chat",
    "mecab-ipadic": "First use of a Japanese voice",
    "parakeet-tdt-0.6b-v3": "First `asr.parakeet`",
    "mp-proofread": "First `text.proofread`",
    "mp-summarise": "First `text.summarise`",
}


def unescape(text: str) -> str:
    """A Rust string literal's text: line continuations joined, escaped quotes kept."""
    text = re.sub(r"\\\n\s*", "", text)
    return text.replace('\\"', '"').replace("\\\\", "\\")


def size_text(n: int) -> str:
    if n >= 1_000_000:
        return f"{n / 1_000_000:.0f} MB" if n >= 10_000_000 else f"{n / 1_000_000:.1f} MB"
    return f"{n / 1000:.0f} KB"


def models() -> list[dict]:
    src = REGISTRY.read_text(encoding="utf-8")
    consts = {m.group(1): m.group(2) for m in re.finditer(r'const (\w+): &str = "([^"]+)";', src)}
    body = src.split("pub const MODELS: &[Model] = &[", 1)[1].split("\n];", 1)[0]
    out = []
    for block in re.split(r"\n    Model \{", body)[1:]:
        def field(name: str) -> str:
            m = re.search(name + r': "((?:[^"\\]|\\.|\\\n)*)"', block, re.S)
            return unescape(m.group(1)) if m else ""

        model = {
            "id": field("id"),
            "what": field("what"),
            "licence": field("licence"),
            "licence_url": field("licence_url"),
        }
        if "Source::Inside" in block:
            model["from"], model["size"] = "inside", ""
        elif "Source::Elsewhere" in block:
            model["from"], model["size"] = "elsewhere", ""
        else:
            url = re.search(r"url: (?:\"([^\"]+)\"|(\w+))", block)
            model["url"] = url.group(1) or consts.get(url.group(2), "")
            size = re.search(r"size: ([\d_]+)", block)
            model["from"], model["size"] = "download", size_text(int(size.group(1).replace("_", "")))
        out.append(model)
    return out


def cell(text: str) -> str:
    return text.replace("|", "&#124;").replace("\n", " ")


def table() -> str:
    ms = models()
    lines = [START, ""]
    total = 0.0
    for m in ms:
        if m["size"].endswith("MB"):
            total += float(m["size"].split()[0])
    lines.append(
        f"{len(ms)} models in the registry. Downloaded ones add up to about {total / 1000:.1f} GB if every "
        "step is used; most people only ever fetch a few of them."
    )
    for key, title in SECTIONS:
        rows = [m for m in ms if GROUP.get(m["id"], "other") == key]
        if not rows:
            continue
        lines += ["", f"### {title}", "", "| Model | What Fusion uses it for | Size | When it is fetched | Licence |", "|---|---|---|---|---|"]
        for m in rows:
            if m["from"] == "inside":
                size, when = "in the binary", "Built in, never downloaded"
            elif m["from"] == "elsewhere":
                size, when = "pinned in its code", WHEN.get(m["id"], "First time a step needs it")
            else:
                size, when = m["size"], WHEN.get(m["id"], "First time a step needs it")
            name = f"[`{m['id']}`]({m['url']})" if m.get("url") else f"`{m['id']}`"
            licence = f"[{cell(m['licence'])}]({m['licence_url']})"
            lines.append(f"| {name} | {cell(m['what'])} | {size} | {cell(when)} | {licence} |")
    lines += ["", END]
    return "\n".join(lines)


def main() -> int:
    doc = DOC.read_text(encoding="utf-8")
    if START not in doc or END not in doc:
        print(f"{DOC}: the models:start / models:end markers are missing", file=sys.stderr)
        return 1
    head, rest = doc.split(START, 1)
    tail = rest.split(END, 1)[1]
    new = head + table() + tail
    if "--check" in sys.argv[1:]:
        if new != doc:
            print("docs/models.md is stale: run python3 -I rust/tools/models_doc.py", file=sys.stderr)
            return 1
        return 0
    DOC.write_text(new, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
