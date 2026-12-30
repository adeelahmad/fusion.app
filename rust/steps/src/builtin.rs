//! The built-in flows (read-only, cloneable; their only trigger is `manual`).
//!
//! - `transcription`: today's pipeline as the engine shows it (research/fusion-plan-2026-12-02.md §8). The watcher and
//!   the batch keep running exactly as they do; the engine never runs this flow by itself and writes nothing for what
//!   the watcher does. `GET /api/flows` and `GET /api/flows/transcription` add the watcher's numbers ([`live`]). Run by
//!   hand over a scope, it hands each recording to the watcher's queue through `pipeline.transcribe`.
//! - `dataset-work-tech` (plan P8): the first dataset, work and tech questions and answers from the owner's own voice:
//!   your lines, kept to the topic "Work and tech", cut into passages, masked, made into pairs by a model, scored,
//!   filtered, split by recording, reviewed by you, frozen, exported as JSON Lines. Its rows go to the dataset
//!   `work-tech-qa`.
//! - `picture-facts` (plan P10): what can be read off a picture with no model: its EXIF, the place its GPS fix
//!   names (offline), viewable frames for RAW, HEIC, TIFF and GIF, dominant colours, barcodes and QR codes, and a
//!   perceptual hash. Run by hand over pictures; nothing runs by itself.
//! - `audio-restore`, `picture-restore` and `video-frames-upscale` (ADR-059): a recording's sound repaired as a FLAC;
//!   a picture upscaled twice and its faces restored; a video's keyframes upscaled. Run by hand.
//! - `video-faces` and `picture-faces`: the faces on each new video's keyframes, or in each new picture, found and
//!   named after the people the user named (`faces.match`), as they come in. They run by themselves only while face
//!   recognition is on (Faces page; the app's `Host::admits` keeps them off otherwise); run by hand over older ones.
//! - `transcription-steps` (ADR-061): transcription from its atomic nodes (decode, speech or music, denoise, pauses,
//!   lift, VAD, whisper, SenseVoice, speakers), with an if/else that stops at music. Run by hand; clone to change.
//! - `video-frames` (version 5): every new video looked at by itself, from its keyframes: text (OCR, by meaning too),
//!   CLIP, a lookalike hash, scenes, objects, a caption per keyframe, faces found (not named: that is `video-faces`),
//!   those faces restored, and small videos' keyframes upscaled.
//! - `pictures`: what every new picture holds, as it is catalogued (`resource.added`): `picture-facts`' steps (EXIF,
//!   place, frames, colours, codes, hash), its XMP or Takeout sidecar, and what local models read off it: CLIP's
//!   vector and tags (picture search), objects, a caption, sensitive content, its text. Run by hand over older
//!   pictures (the Search page's *Look at my pictures*). Faces are their own flow.
//! - `sounds` (ADR-088): every new recording's and video's sound, decoded and heard by CLAP every 10 seconds, as it
//!   comes in: sound search (`/api/sounds/search`), sounds like this, and sound tags at their times. Run by hand over
//!   older ones.
//! - `bodies-and-gaze` and `video-bodies-and-gaze` (ADR-088): body pose, where faces look (and at whom) and
//!   cut-outs of the objects found, on a picture or on a video's keyframes. Run by hand.
//! - `video-subtitles`, `video-blur`, `video-spotlight`, `split-recording`, `cut-by-words` (ADR-192), `video-convert`, `video-larger`, `video-script-subtitles`,
//!   `call-sides`, `loudness` and `video-quiet-parts`
//!   (ADR-166): what a
//!   recording's page makes from it: subtitles put on, faces and private text blurred for sharing, a long meeting
//!   cut into files, a copy that plays everywhere; and its black, frozen and silent parts with the subtitles it came
//!   with. Run by hand, with the choices made on the page for that run alone.
//! - `loop-body-example` and `loop-example`: the loop nodes shown working. The body adds 1 to what it's handed and
//!   says stop at 5; the example runs it with *Repeat* from 0 (ends at 5, five rounds) and with *For each* over
//!   [1, 2, 3] (gives [2, 3, 4]). Run by hand on any file; clone either to make your own loop.

use fusion_flow::{Flow, Problem};
use serde_json::{Value, json};

/// Its id (taken: no flow of the user's can have it).
pub const TRANSCRIPTION: &str = "transcription";

/// The first dataset's flow (P8).
pub const DATASET_WORK_TECH: &str = "dataset-work-tech";

/// The built-in flow that keeps a video's keyframes as each video comes in (meetings, screen recordings).
pub const VIDEO_FRAMES: &str = "video-frames";
/// `video-frames` upscales only keyframes whose longer side is under this (pixels): small, old or phone videos, where
/// it helps, not HD ones, which it would only make larger on disk.
pub const VIDEO_UPSCALE_BELOW: u32 = 720;
/// The pictures' flow (P10, first pass).
pub const PICTURE_FACTS: &str = "picture-facts";
/// The screen dataset (ADR-052): a video's frames and the text on them, for vision models.
pub const DATASET_SCREEN: &str = "dataset-screen-text";
/// What a person did on screen, inferred by a vision model between keyframes (SC.5, ADR-054); run by hand.
pub const VIDEO_ACTIONS: &str = "video-actions";
/// A dataset for computer-use models from reviewed steps on screen (SC.6, ADR-055); run by hand.
pub const DATASET_ACTIONS: &str = "dataset-screen-actions";
/// Its dataset.
pub const ACTIONS_DATASET: &str = "screen-actions";
/// Its dataset.
pub const SCREEN_DATASET: &str = "screen-text";

/// A recording's sound repaired and kept as a FLAC (ADR-059); run by hand.
pub const AUDIO_RESTORE: &str = "audio-restore";
/// A picture upscaled and its faces restored (ADR-059); run by hand.
pub const PICTURE_RESTORE: &str = "picture-restore";
/// A video's keyframes upscaled (ADR-059); run by hand.
pub const VIDEO_UPSCALE: &str = "video-frames-upscale";
/// What a recording's page makes from it (ADR-166); each run by hand.
pub const VIDEO_SUBTITLES: &str = "video-subtitles";
pub const VIDEO_BLUR: &str = "video-blur";
/// (ADR-179)
pub const VIDEO_SPOTLIGHT: &str = "video-spotlight";
pub const SPLIT_RECORDING: &str = "split-recording";
pub const CUT_BY_WORDS: &str = "cut-by-words";
pub const VIDEO_CONVERT: &str = "video-convert";
pub const VIDEO_QUIET_PARTS: &str = "video-quiet-parts";
pub const VIDEO_LARGER: &str = "video-larger";
pub const VIDEO_SCRIPT: &str = "video-script-subtitles";
pub const CALL_SIDES: &str = "call-sides";
pub const LOUDNESS: &str = "loudness";
/// The faces on each new video's keyframes, named after the people you named; by itself only while recognition is on.
pub const VIDEO_FACES: &str = "video-faces";
/// The faces in each new picture, named after the people you named; by itself only while recognition is on.
pub const PICTURE_FACES: &str = "picture-faces";
/// The flows that run by themselves only while face recognition is on.
pub const FACE_FLOWS: [&str; 2] = [VIDEO_FACES, PICTURE_FACES];
/// Whether `flow` may run by itself now: the face flows only while face recognition is on (`<home>/faces.json`);
/// every other flow, yes.
pub fn runs_by_itself(home: &std::path::Path, flow: &str) -> bool {
    !FACE_FLOWS.contains(&flow) || crate::faces::load(home).recognize
}

/// Transcription put together from its atomic nodes on the canvas (ADR-061); run by hand, cloned to change.
pub const TRANSCRIPTION_STEPS: &str = "transcription-steps";
/// The example of a fallback to a stronger model: entities found, judged, and the doubtful ones checked by an agent.
pub const ENTITIES_CHECK: &str = "entities-check";
/// Every new picture looked at by itself: facts, sidecar, CLIP search, objects, caption, sensitive content, text.
pub const PICTURES: &str = "pictures";
/// The fine-tuned model against its base on the dataset's held-out rows (`eval.set` then `eval.compare`); by hand.
pub const DATASET_EVAL: &str = "dataset-eval";
/// The small video nodes (ADR-087) together: shots and a summary reel, motion, slides as a PDF, objects tracked; by hand.
pub const VIDEO_ANALYSIS: &str = "video-analysis";
/// The small text nodes (ADR-087) together: tidy text, key phrases, links, tone, names; by hand.
pub const TEXT_ANALYSIS: &str = "text-analysis";
/// The frame-based video workflow (ADR-089): frames every 2 s, repeats dropped, each described, read and indexed;
/// the sound transcribed beside it; by hand.
pub const VIDEO_BY_FRAMES: &str = "video-by-frames";
/// The shot-based video workflow (ADR-089): shot cuts, each shot's frames, vector, caption, labels and clip; the
/// sound transcribed beside it; by hand.
pub const VIDEO_BY_SHOTS: &str = "video-by-shots";
/// The video-embedding workflow (ADR-089): each new video's shots in the scene index, so Scene search finds them by
/// words or by a picture; by itself, and by hand over older videos.
pub const VIDEO_SCENES: &str = "video-scenes";
/// A video training set from a video (ADR-089, after Hugging Face's video-dataset-scripts): shots, clips, scores,
/// filters, captions, exported; by hand.
pub const VIDEO_DATASET: &str = "video-dataset";

/// What people said they would do for each other, in every new conversation (ADR-144); by itself.
pub const CATCH_UP: &str = "catch-up";
/// What people are doing, the kind of place, and how faces look, in every new picture and video (ADR-222); by itself.
pub const HAPPENING: &str = "happening";
/// How the voices of every new conversation sound, and the dates it says (ADR-222); by itself.
pub const HEARD: &str = "heard";
/// Where every new recording and video was made, when its file says (ADR-222); by itself.
pub const RECORDING_PLACE: &str = "recording-place";
/// Every new recording's and video's sound heard by itself (ADR-088): CLAP vectors and sound tags every 10 seconds.
pub const SOUNDS: &str = "sounds";
/// Body pose, where faces look and cut-outs on pictures and keyframes (ADR-088); by hand.
pub const BODIES: &str = "bodies-and-gaze";
/// The same on a video's keyframes (ADR-088); by hand.
pub const VIDEO_BODIES: &str = "video-bodies-and-gaze";
/// Hands, faces, bodies, kinds and cut-outs in a picture (MediaPipe, ADR-135; by hand).
pub const PICTURE_DETAIL: &str = "picture-detail";
/// The objects of a video followed from frame to frame (ADR-135; by hand).
pub const VIDEO_FOLLOW: &str = "video-follow";
/// The sounds of a recording second by second (ADR-135; by hand).
pub const SOUND_CLASSES: &str = "sound-classes";
/// Pictures, videos and sounds read by EmbeddingGemma 2 for one search over everything (ADR-136), by hand.
pub const MEANING: &str = "meaning";

/// The benchmark loop (ADR-083): simulate, judge, improve, run.
pub const BENCH_LOOP: &str = "bench-loop";
/// A loop's body, as an example: adds 1 to what it is handed, and says stop at 5.
pub const LOOP_BODY_EXAMPLE: &str = "loop-body-example";
/// The loop nodes (Repeat and For each) shown working on that body; run by hand.
pub const LOOP_EXAMPLE: &str = "loop-example";

/// The dataset it fills.
pub const WORK_TECH_DATASET: &str = "work-tech-qa";

/// The starter words for the topic "Work and tech" (the ontology's own keywords win once it has the topic).
pub const WORK_TECH_WORDS: [&str; 74] = [
    "work",
    "job",
    "office",
    "meeting",
    "meetings",
    "project",
    "projects",
    "deadline",
    "client",
    "clients",
    "customer",
    "customers",
    "team",
    "manager",
    "budget",
    "budgets",
    "quote",
    "quotes",
    "invoice",
    "contract",
    "contractor",
    "proposal",
    "estimate",
    "cost",
    "costs",
    "price",
    "pricing",
    "payment",
    "payments",
    "schedule",
    "action items",
    "requirements",
    "design",
    "architecture",
    "code",
    "coding",
    "software",
    "hardware",
    "server",
    "servers",
    "cloud",
    "database",
    "data",
    "model",
    "models",
    "ai",
    "machine learning",
    "api",
    "deploy",
    "deployment",
    "release",
    "bug",
    "bugs",
    "feature",
    "features",
    "security",
    "network",
    "app",
    "platform",
    "pipeline",
    "testing",
    "review",
    "pull request",
    "github",
    "python",
    "rust",
    "kubernetes",
    "docker",
    "linux",
    "agent",
    "agents",
    "llm",
    "gpu",
    "computer",
];

/// Datasets from documents, topics and pictures (ADR-090), run by hand.
/// Questions and answers (with reasoning) from a document's chunks, tagged with the dataset's label tree.
pub const DATASET_DOC_QA: &str = "dataset-doc-qa";
/// Multi-turn conversations from a document's chunks.
pub const DATASET_DOC_DIALOGUE: &str = "dataset-doc-dialogue";
/// Eval questions (true/false, choices, short, open) from a document's chunks.
pub const DATASET_DOC_EVAL: &str = "dataset-doc-eval";
/// Questions and answers about a topic from a model's own knowledge, no documents.
pub const DATASET_DISTILL: &str = "dataset-distill";
/// Questions and answers about pictures (a PDF's pages: fusion-documents' `dataset-pdf-qa`).
pub const DATASET_IMAGE_QA: &str = "dataset-image-qa";
/// The AI agent ready to run: each recording or document it runs over read and summed up, with the archive as its
/// tools; by hand.
pub const ASK_AGENT: &str = "ask-agent";
/// Their datasets.
pub const DOC_QA_DATASET: &str = "doc-qa";
pub const DOC_DIALOGUE_DATASET: &str = "doc-dialogue";
pub const DOC_EVAL_DATASET: &str = "doc-eval";
pub const DISTILL_DATASET: &str = "distilled";
pub const IMAGE_QA_DATASET: &str = "image-qa";
/// Ids no user flow can have: the built-in flows', and the routes' own words under `/api/flows/`.
pub const RESERVED: [&str; 68] = [
    // (`make::FLOWS`)
    "make-text",
    "make-episode",
    "make-speech",
    "make-translation",
    "make-picture",
    "make-clip",
    "make-music",
    VIDEO_SCRIPT,
    CALL_SIDES,
    LOUDNESS,
    VIDEO_LARGER,
    VIDEO_SUBTITLES,
    VIDEO_BLUR,
    VIDEO_SPOTLIGHT,
    SPLIT_RECORDING,
    CUT_BY_WORDS,
    VIDEO_CONVERT,
    VIDEO_QUIET_PARTS,
    CATCH_UP,
    HAPPENING,
    HEARD,
    RECORDING_PLACE,
    TRANSCRIPTION,
    DATASET_WORK_TECH,
    VIDEO_FRAMES,
    PICTURE_FACTS,
    DATASET_SCREEN,
    VIDEO_ACTIONS,
    DATASET_ACTIONS,
    AUDIO_RESTORE,
    PICTURE_RESTORE,
    VIDEO_UPSCALE,
    TRANSCRIPTION_STEPS,
    ENTITIES_CHECK,
    PICTURES,
    VIDEO_FACES,
    PICTURE_FACES,
    DATASET_EVAL,
    BENCH_LOOP,
    LOOP_BODY_EXAMPLE,
    LOOP_EXAMPLE,
    VIDEO_ANALYSIS,
    TEXT_ANALYSIS,
    SOUNDS,
    BODIES,
    VIDEO_BODIES,
    PICTURE_DETAIL,
    VIDEO_FOLLOW,
    SOUND_CLASSES,
    MEANING,
    VIDEO_BY_FRAMES,
    VIDEO_BY_SHOTS,
    VIDEO_SCENES,
    VIDEO_DATASET,
    DATASET_DOC_QA,
    DATASET_DOC_DIALOGUE,
    DATASET_DOC_EVAL,
    DATASET_DISTILL,
    DATASET_IMAGE_QA,
    ASK_AGENT,
    "runs",
    "steps",
    "types",
    "settings",
    "validate",
    "comfyui",
    "engine",
    // the Workflows page's webhooks tab (/workflows/hooks)
    "hooks",
];

/// The definition (format 1).
pub fn transcription_json() -> Value {
    json!({
        "format": 1,
        "id": TRANSCRIPTION,
        "version": 1,
        "title": "Transcription (today's pipeline)",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "watched_folders", "step": "source.watched_folders", "title": "Watched folders"},
            {"id": "transcribe", "step": "pipeline.transcribe", "title": "Transcribe (the batch)"},
            {"id": "archive_store", "step": "out.archive_store", "title": "Archive store"},
            {"id": "index_extra", "step": "index.extra", "title": "Search index"},
            {"id": "spelling", "step": "index.spelling", "title": "Spelling index"},
            {"id": "graph", "step": "graph.build", "title": "Knowledge graph"},
            {"id": "notify", "step": "out.notify", "title": "Notifications"}
        ],
        "edges": [
            {"from": "watched_folders.resource", "to": "transcribe.audio"},
            {"from": "transcribe.transcript", "to": "archive_store.after"},
            {"from": "transcribe.transcript", "to": "index_extra.after"},
            {"from": "transcribe.transcript", "to": "spelling.transcript"},
            {"from": "transcribe.transcript", "to": "graph.transcript"},
            {"from": "transcribe.facts", "to": "notify.event"}
        ],
        "layout": {"nodes": {
            "watched_folders": {"x": 0, "y": 160},
            "transcribe": {"x": 280, "y": 160},
            "archive_store": {"x": 600, "y": 0},
            "index_extra": {"x": 600, "y": 80},
            "spelling": {"x": 600, "y": 160},
            "graph": {"x": 600, "y": 240},
            "notify": {"x": 600, "y": 320}
        }}
    })
}

/// The first dataset's flow (format 1): work and tech Q&A from the owner's own voice, into `work-tech-qa`.
pub fn dataset_work_tech_json() -> Value {
    json!({
        "format": 1,
        "id": DATASET_WORK_TECH,
        "version": 1,
        "title": "Dataset: work and tech Q&A from your voice",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "own_voice", "step": "data.select", "title": "Your voice", "params": {"min_lines": 3}},
            {"id": "work_tech", "step": "data.topics", "title": "Work and tech",
             "params": {"topics": ["Work and tech"], "keywords": WORK_TECH_WORDS.as_slice(), "min_hits": 3}},
            {"id": "window", "step": "data.window", "title": "Passages"},
            {"id": "mask", "step": "data.mask", "title": "Mask personal details",
             "params": {"dataset": WORK_TECH_DATASET}},
            {"id": "pairs", "step": "data.pairs.llm", "title": "Questions and answers"},
            {"id": "judge", "step": "data.judge", "title": "Score the pairs"},
            {"id": "filter", "step": "data.filter", "title": "Filter"},
            {"id": "split", "step": "data.split", "title": "Split by recording"},
            {"id": "review", "step": "data.review", "title": "Your review"},
            {"id": "freeze", "step": "data.version", "title": "Freeze the version"},
            {"id": "jsonl", "step": "data.export.jsonl", "title": "JSON Lines"}
        ],
        "edges": [
            {"from": "own_voice.selection", "to": "work_tech.selection"},
            {"from": "work_tech.selection", "to": "window.selection"},
            {"from": "window.passages", "to": "mask.passages"},
            {"from": "mask.passages", "to": "pairs.passages"},
            {"from": "pairs.examples", "to": "judge.examples"},
            {"from": "judge.examples", "to": "filter.examples"},
            {"from": "filter.examples", "to": "split.examples"},
            {"from": "split.examples", "to": "review.examples"},
            {"from": "review.examples", "to": "freeze.examples"},
            {"from": "freeze.version", "to": "jsonl.version"}
        ],
        "layout": {"nodes": {
            "own_voice": {"x": 0, "y": 0},
            "work_tech": {"x": 280, "y": 0},
            "window": {"x": 560, "y": 0},
            "mask": {"x": 840, "y": 0},
            "pairs": {"x": 0, "y": 200},
            "judge": {"x": 280, "y": 200},
            "filter": {"x": 560, "y": 200},
            "split": {"x": 840, "y": 200},
            "review": {"x": 0, "y": 400},
            "freeze": {"x": 280, "y": 400},
            "jsonl": {"x": 560, "y": 400}
        }}
    })
}

/// The pictures' flow (format 1, P10): EXIF, the place, frames, colours, codes and a hash, with no model.
pub fn picture_facts_json() -> Value {
    json!({
        "format": 1,
        "id": PICTURE_FACTS,
        "version": 1,
        "title": "Pictures: metadata, place, colours and codes",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["image"]},
        "nodes": [
            {"id": "meta", "step": "image.meta", "title": "EXIF"},
            {"id": "place", "step": "meta.place", "title": "Place"},
            {"id": "decode", "step": "image.decode", "title": "Frames"},
            {"id": "colors", "step": "image.colors", "title": "Colours"},
            {"id": "codes", "step": "image.codes", "title": "Codes"},
            {"id": "phash", "step": "image.phash", "title": "Hash"}
        ],
        "edges": [
            {"from": "meta.facts", "to": "place.facts"},
            {"from": "decode.image", "to": "colors.image"},
            {"from": "decode.image", "to": "codes.image"},
            {"from": "decode.image", "to": "phash.image"}
        ],
        "layout": {"nodes": {
            "meta": {"x": 0, "y": 0},
            "place": {"x": 280, "y": 0},
            "decode": {"x": 0, "y": 200},
            "colors": {"x": 280, "y": 120},
            "codes": {"x": 280, "y": 240},
            "phash": {"x": 280, "y": 360}
        }}
    })
}

/// `pictures`: each new picture as it is catalogued (a watched folder that takes pictures, an upload, an email's
/// attachment), and by hand over older ones. The steps with no model first (EXIF and place, the sidecar, frames,
/// colours, codes, hash), then the local models on the viewable frame, so a RAW or HEIC file is read like a JPEG:
/// CLIP (search by words and lookalikes), objects (YOLOX), a caption (BLIP), sensitive content, and the text on it,
/// indexed by meaning (v2, so Ask and search_meaning find a photo's text whatever words it uses; the app's meaning
/// backfill covers pictures read before v2), whose document it is when it is a photo of one (v3, ADR-148), and the dates on it (v4, ADR-222). Where the words of a search are in a picture is the Search page's
/// *Show where* (`/api/pictures/search?boxes=1`), so `image.find` needs no flow. Each model downloads once, on first use. A watched folder's `flows: {"pictures": false}` keeps it off.
pub fn pictures_json() -> Value {
    json!({
        "format": 1,
        "id": PICTURES,
        "version": 4,
        "title": "Pictures: search, objects, captions and text",
        "enabled": true,
        "triggers": ["resource.added", "manual"],
        "takes": {"op": "kind", "any": ["image"]},
        "nodes": [
            {"id": "meta", "step": "image.meta", "title": "EXIF"},
            {"id": "place", "step": "meta.place", "title": "Place"},
            {"id": "sidecar", "step": "meta.sidecar", "title": "Sidecar (XMP, Takeout)"},
            {"id": "decode", "step": "image.decode", "title": "Frames"},
            {"id": "colors", "step": "image.colors", "title": "Colours"},
            {"id": "codes", "step": "image.codes", "title": "Codes"},
            {"id": "phash", "step": "image.phash", "title": "Hash"},
            {"id": "embed", "step": "image.embed", "title": "What it shows (search)"},
            {"id": "objects", "step": "image.detect", "title": "Objects"},
            {"id": "caption", "step": "image.describe", "title": "Describe picture"},
            {"id": "moderate", "step": "image.moderate", "title": "Sensitive content"},
            {"id": "ocr", "step": "image.ocr", "title": "Read text (OCR)"},
            {"id": "meaning", "step": "text.embed", "title": "Index text by meaning"},
            {"id": "papers", "step": "people.papers", "title": "Suggest whose document it is"},
            {"id": "dates", "step": "text.dates", "title": "Dates and times said"}
        ],
        "edges": [
            {"from": "meta.facts", "to": "place.facts"},
            {"from": "ocr.text", "to": "meaning.after"},
            {"from": "ocr.text", "to": "papers.after"},
            {"from": "ocr.text", "to": "dates.after"},
            {"from": "decode.image", "to": "colors.image"},
            {"from": "decode.image", "to": "codes.image"},
            {"from": "decode.image", "to": "phash.image"},
            {"from": "decode.image", "to": "embed.image"},
            {"from": "decode.image", "to": "objects.image"},
            {"from": "decode.image", "to": "caption.image"},
            {"from": "decode.image", "to": "moderate.image"}
        ],
        "layout": {"nodes": {
            "meta": {"x": 0, "y": 0},
            "place": {"x": 280, "y": 0},
            "sidecar": {"x": 560, "y": 0},
            "decode": {"x": 0, "y": 240},
            "colors": {"x": 280, "y": 120},
            "codes": {"x": 280, "y": 240},
            "phash": {"x": 280, "y": 360},
            "embed": {"x": 560, "y": 120},
            "objects": {"x": 560, "y": 240},
            "caption": {"x": 560, "y": 360},
            "moderate": {"x": 840, "y": 240},
            "ocr": {"x": 0, "y": 440},
            "meaning": {"x": 280, "y": 480},
            "papers": {"x": 560, "y": 480},
            "dates": {"x": 560, "y": 360}
        }}
    })
}

/// `video-frames`: each new video looked at, as it is catalogued: a recording the watcher takes in (`media.added`) or
/// a video resource of its own, such as a silent screen capture (`resource.added`); run by hand over older ones (the
/// Files page's *Look at my videos*). Only videos: recordings without a picture never enter it. From its keyframes:
/// the text on each (OCR, indexed by meaning), what each shows (CLIP, so picture search finds the moment), a
/// perceptual hash each (lookalikes and Find duplicates), the scenes, the objects, a caption, the faces (found only:
/// who they are is `video-faces`, opt-in), those faces restored, and the keyframes of small videos upscaled. Each
/// model downloads once, on first use; a watched folder's `flows: {"video-frames": false}` keeps it off.
pub fn video_frames_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_FRAMES,
        "version": 6,
        "title": "Videos: keyframes, scenes, text, objects, captions and faces",
        "enabled": true,
        "triggers": ["media.added", "resource.added", "manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "ocr", "step": "image.ocr", "title": "Read text (OCR)"},
            {"id": "meaning", "step": "text.embed", "title": "Index text by meaning"},
            {"id": "embed", "step": "image.embed", "title": "What it shows (search)"},
            {"id": "phash", "step": "image.phash", "title": "Lookalike hash"},
            {"id": "scenes", "step": "video.scenes", "title": "Scenes"},
            {"id": "objects", "step": "image.detect", "title": "Objects"},
            {"id": "caption", "step": "image.describe", "title": "Describe each keyframe"},
            {"id": "faces", "step": "image.faces", "title": "Faces"},
            {"id": "restore", "step": "image.restore_faces", "title": "Restore faces"},
            {"id": "upscale", "step": "image.upscale", "title": "Upscale small frames",
             "params": {"scale": 2, "only_below": VIDEO_UPSCALE_BELOW}},
            {"id": "dates", "step": "text.dates", "title": "Dates and times said"}
        ],
        "edges": [
            {"from": "keyframes.frames", "to": "ocr.frames"},
            {"from": "ocr.text", "to": "meaning.after"},
            {"from": "ocr.text", "to": "dates.after"},
            {"from": "keyframes.frames", "to": "embed.frames"},
            {"from": "keyframes.frames", "to": "phash.frames"},
            {"from": "keyframes.frames", "to": "scenes.frames"},
            {"from": "keyframes.frames", "to": "objects.frames"},
            {"from": "keyframes.frames", "to": "caption.frames"},
            {"from": "keyframes.frames", "to": "faces.frames"},
            {"from": "keyframes.frames", "to": "restore.frames"},
            {"from": "faces.detections", "to": "restore.detections"},
            {"from": "keyframes.frames", "to": "upscale.frames"}
        ],
        "layout": {"nodes": {"keyframes": {"x": 0, "y": 240}, "ocr": {"x": 280, "y": 0}, "meaning": {"x": 560, "y": 0},
                             "dates": {"x": 560, "y": 120},
                             "embed": {"x": 280, "y": 120}, "phash": {"x": 280, "y": 240},
                             "scenes": {"x": 280, "y": 360}, "objects": {"x": 280, "y": 480},
                             "caption": {"x": 280, "y": 600}, "faces": {"x": 560, "y": 240},
                             "restore": {"x": 840, "y": 240}, "upscale": {"x": 560, "y": 480}}}
    })
}

/// `video-faces`: each new video's keyframes (the same ones `video-frames` keeps: its Keyframes node has the same
/// settings, so they're made once), the faces on them, and who each one is. It runs by itself (a recording the
/// watcher takes in, or a video resource of its own) only while face recognition is on; run it by hand over older
/// videos. Faces nobody is named for go with their lookalikes on the Faces page.
pub fn video_faces_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_FACES,
        "version": 1,
        "title": "Faces in videos",
        "enabled": true,
        "triggers": ["media.added", "resource.added", "manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "faces", "step": "image.faces", "title": "Faces"},
            {"id": "who", "step": "faces.match", "title": "Who is in it"}
        ],
        "edges": [
            {"from": "keyframes.frames", "to": "faces.frames"},
            {"from": "faces.detections", "to": "who.detections"}
        ],
        "layout": {"nodes": {"keyframes": {"x": 0, "y": 0}, "faces": {"x": 260, "y": 0}, "who": {"x": 520, "y": 0}}}
    })
}

/// `picture-faces`: the faces in each new picture and who each one is; by itself only while face recognition is on.
pub fn picture_faces_json() -> Value {
    json!({
        "format": 1,
        "id": PICTURE_FACES,
        "version": 1,
        "title": "Faces in pictures",
        "enabled": true,
        "triggers": ["resource.added", "manual"],
        "takes": {"op": "kind", "any": ["image"]},
        "nodes": [
            {"id": "faces", "step": "image.faces", "title": "Faces"},
            {"id": "who", "step": "faces.match", "title": "Who is in it"}
        ],
        "edges": [
            {"from": "faces.detections", "to": "who.detections"}
        ],
        "layout": {"nodes": {"faces": {"x": 0, "y": 0}, "who": {"x": 260, "y": 0}}}
    })
}

/// `dataset-eval`: the work and tech dataset's newest frozen version, its test rows as an eval set, the newest model
/// fine-tuned from it asked them beside its base. Run by hand on any one item: the report is made once and shared.
pub fn dataset_eval_json() -> Value {
    json!({
        "format": 1,
        "id": DATASET_EVAL,
        "version": 1,
        "title": "Evaluate: fine-tuned vs base model",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "set", "step": "eval.set", "title": "Eval set (held-out rows)",
             "params": {"dataset": WORK_TECH_DATASET, "split": "test", "size": 100}},
            {"id": "compare", "step": "eval.compare", "title": "Base vs fine-tuned",
             "params": {"max_rows": 50}, "score": {"name": "f1", "from": "f1"}}
        ],
        "edges": [
            {"from": "set.set", "to": "compare.set"}
        ],
        "layout": {"nodes": {"set": {"x": 0, "y": 0}, "compare": {"x": 300, "y": 0}}}
    })
}

/// `bench-loop`: one turn of the benchmark loop on the newest benchmark (Benchmarks page): new simulated and targeted
/// conversations, the judge on what experts labelled, weak replies written again from their feedback, then the agent
/// run on the held-out references, scored as `good`. Run by hand on any one item: each node works once per run.
pub fn bench_loop_json() -> Value {
    json!({
        "format": 1,
        "id": BENCH_LOOP,
        "version": 1,
        "title": "Benchmark loop: simulate, judge, improve, run",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video", "document"]},
        "nodes": [
            {"id": "simulate", "step": "bench.simulate", "title": "Simulated customers",
             "params": {"kind": "simulated", "count": 5}},
            {"id": "targeted", "step": "bench.simulate", "title": "Risky cases",
             "params": {"kind": "targeted", "count": 5}},
            {"id": "judge", "step": "bench.judge", "title": "Judge (calibrate)", "params": {}},
            {"id": "improve", "step": "bench.improve", "title": "Write weak replies again", "params": {}},
            {"id": "run", "step": "bench.run", "title": "Agent vs references", "params": {"portion": "heldout"},
             "score": {"name": "good", "from": "good"}}
        ],
        "edges": [
            {"from": "simulate.summary", "to": "targeted.after"},
            {"from": "targeted.summary", "to": "judge.after"},
            {"from": "judge.summary", "to": "improve.after"},
            {"from": "improve.summary", "to": "run.after"}
        ],
        "layout": {"nodes": {"simulate": {"x": 0, "y": 0}, "targeted": {"x": 300, "y": 0},
                             "judge": {"x": 600, "y": 0}, "improve": {"x": 900, "y": 0}, "run": {"x": 1200, "y": 0}}}
    })
}

/// `video-actions`: keyframes, the text on them, then what the person did between each two (`video.actions`, a vision
/// model from Settings › AI). Run by hand: each pair is a model call.
pub fn video_actions_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_ACTIONS,
        "version": 1,
        "title": "Actions on screen (vision model)",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "ocr", "step": "image.ocr", "title": "Read text (OCR)"},
            {"id": "actions", "step": "video.actions", "title": "Infer actions"}
        ],
        "edges": [
            {"from": "keyframes.frames", "to": "ocr.frames"},
            {"from": "keyframes.frames", "to": "actions.frames"},
            {"from": "ocr.text", "to": "actions.ocr"}
        ],
        "layout": {"nodes": {"keyframes": {"x": 0, "y": 0}, "ocr": {"x": 260, "y": 0}, "actions": {"x": 520, "y": 0}}}
    })
}

/// `dataset-screen-actions`: rows for computer-use models from a recording's reviewed steps (the screen before, the
/// task, the actions), split by recording, your review, frozen, JSON Lines with the pictures (ADR-055).
pub fn dataset_actions_json() -> Value {
    json!({
        "format": 1,
        "id": DATASET_ACTIONS,
        "version": 1,
        "title": "Dataset: screen actions for computer-use models",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "steps", "step": "data.actions", "title": "Screen actions", "params": {"dataset": ACTIONS_DATASET}},
            {"id": "split", "step": "data.split", "title": "Split by recording"},
            {"id": "review", "step": "data.review", "title": "Your review"},
            {"id": "freeze", "step": "data.version", "title": "Freeze the version"},
            {"id": "jsonl", "step": "data.export.jsonl", "title": "JSON Lines and pictures"}
        ],
        "edges": [
            {"from": "steps.examples", "to": "split.examples"},
            {"from": "split.examples", "to": "review.examples"},
            {"from": "review.examples", "to": "freeze.examples"},
            {"from": "freeze.version", "to": "jsonl.version"}
        ],
        "layout": {"nodes": {
            "steps": {"x": 0, "y": 0}, "split": {"x": 280, "y": 0}, "review": {"x": 560, "y": 0},
            "freeze": {"x": 840, "y": 0}, "jsonl": {"x": 1120, "y": 0}
        }}
    })
}

/// `dataset-screen-text`: a dataset for vision models from a video's keyframes and the text read on them (ADR-052):
/// frames with enough text, masked (frames whose text had something masked left out), split by recording, your review,
/// frozen, JSON Lines with the pictures beside them. Run by hand over videos that went through `video-frames`.
pub fn dataset_screen_json() -> Value {
    json!({
        "format": 1,
        "id": DATASET_SCREEN,
        "version": 1,
        "title": "Dataset: screen text for vision models",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "frames", "step": "data.frames", "title": "Screen frames", "params": {"dataset": SCREEN_DATASET}},
            {"id": "split", "step": "data.split", "title": "Split by recording"},
            {"id": "review", "step": "data.review", "title": "Your review"},
            {"id": "freeze", "step": "data.version", "title": "Freeze the version"},
            {"id": "jsonl", "step": "data.export.jsonl", "title": "JSON Lines and pictures"}
        ],
        "edges": [
            {"from": "frames.examples", "to": "split.examples"},
            {"from": "split.examples", "to": "review.examples"},
            {"from": "review.examples", "to": "freeze.examples"},
            {"from": "freeze.version", "to": "jsonl.version"}
        ],
        "layout": {"nodes": {
            "frames": {"x": 0, "y": 0},
            "split": {"x": 280, "y": 0},
            "review": {"x": 560, "y": 0},
            "freeze": {"x": 840, "y": 0},
            "jsonl": {"x": 1120, "y": 0}
        }}
    })
}

/// `audio-restore`: a recording's sound repaired (what the measurements call for) and kept as a 48 kHz FLAC beside it.
pub fn audio_restore_json() -> Value {
    json!({
        "format": 1,
        "id": AUDIO_RESTORE,
        "version": 1,
        "title": "Restore the sound",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "restore", "step": "audio.restore_file", "title": "Restore the sound"}
        ],
        "edges": [],
        "layout": {"nodes": {"restore": {"x": 0, "y": 0}}}
    })
}

/// `picture-restore`: a picture made twice as large (Real-ESRGAN), then its faces restored (GFPGAN).
pub fn picture_restore_json() -> Value {
    json!({
        "format": 1,
        "id": PICTURE_RESTORE,
        "version": 1,
        "title": "Pictures: upscale and restore faces",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["image"]},
        "nodes": [
            {"id": "upscale", "step": "image.upscale", "title": "Upscale", "params": {"scale": 2}},
            {"id": "faces", "step": "image.restore_faces", "title": "Restore faces"}
        ],
        "edges": [
            {"from": "upscale.image", "to": "faces.image"}
        ],
        "layout": {"nodes": {"upscale": {"x": 0, "y": 0}, "faces": {"x": 280, "y": 0}}}
    })
}

/// `video-frames-upscale`: a video's keyframes, each made twice as large.
pub fn video_upscale_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_UPSCALE,
        "version": 1,
        "title": "Video frames: upscale",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "upscale", "step": "image.upscale", "title": "Upscale", "params": {"scale": 2}}
        ],
        "edges": [
            {"from": "keyframes.frames", "to": "upscale.frames"}
        ],
        "layout": {"nodes": {"keyframes": {"x": 0, "y": 0}, "upscale": {"x": 260, "y": 0}}}
    })
}

/// `transcription-steps` (ADR-061): transcription from its atomic nodes, the batch's stages one by one. Decode, then
/// speech or music; music stops there (an if/else). Speech: light denoise, pauses found and cut, quiet voices lifted,
/// Silero's speech; whisper over that speech, SenseVoice on whisper's lines (and the two checked against each other),
/// the speakers; the measures and the print
/// beside. Every node shows its own result in the run's trace. Run by hand; clone it to change it (the watcher's batch,
/// `transcription`, stays the daily pipeline).
pub fn transcription_steps_json() -> Value {
    let music = json!({"op": "output", "port": "value",
                       "test": {"path": "/category", "cmp": "ne", "value": "music_likely"}});
    json!({
        "format": 1,
        "id": TRANSCRIPTION_STEPS,
        "version": 1,
        "title": "Transcription, step by step",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "decode", "step": "audio.decode", "title": "Decode"},
            {"id": "measure", "step": "audio.measure", "title": "Measure"},
            {"id": "print", "step": "audio.print", "title": "Sound print"},
            {"id": "speech_check", "step": "audio.speech_check", "title": "Speech or music"},
            {"id": "is_speech", "step": "control.if", "title": "Not music?", "params": {"test": music}},
            {"id": "denoise", "step": "audio.denoise", "title": "Light denoise"},
            {"id": "pauses", "step": "audio.silence", "title": "Find pauses"},
            {"id": "cut", "step": "audio.cut", "title": "Cut the pauses"},
            {"id": "level", "step": "audio.level", "title": "Lift quiet voices"},
            {"id": "vad", "step": "audio.vad", "title": "Speech (VAD)"},
            {"id": "whisper", "step": "asr.whisper", "title": "Transcribe (whisper)"},
            {"id": "sensevoice", "step": "asr.sensevoice", "title": "SenseVoice"},
            {"id": "speakers", "step": "voice.prints", "title": "Speakers"},
            {"id": "check", "step": "asr.compare", "title": "Check the transcript"}
        ],
        "edges": [
            {"from": "decode.audio", "to": "measure.audio"},
            {"from": "decode.audio", "to": "print.audio"},
            {"from": "decode.audio", "to": "speech_check.audio"},
            {"from": "speech_check.facts", "to": "is_speech.value"},
            {"from": "is_speech.then", "to": "denoise.go"},
            {"from": "decode.audio", "to": "denoise.audio"},
            {"from": "denoise.audio", "to": "pauses.audio"},
            {"from": "denoise.audio", "to": "cut.audio"},
            {"from": "pauses.spans", "to": "cut.spans"},
            {"from": "cut.audio", "to": "level.audio"},
            {"from": "level.audio", "to": "vad.audio"},
            {"from": "level.audio", "to": "whisper.audio"},
            {"from": "vad.spans", "to": "whisper.spans"},
            {"from": "level.audio", "to": "sensevoice.audio"},
            {"from": "whisper.transcript", "to": "sensevoice.transcript"},
            {"from": "level.audio", "to": "speakers.audio"},
            {"from": "vad.spans", "to": "speakers.spans"},
            {"from": "whisper.transcript", "to": "check.transcript"},
            {"from": "sensevoice.lines", "to": "check.heard"}
        ],
        "layout": {"nodes": {
            "decode": {"x": 0, "y": 200},
            "measure": {"x": 280, "y": 0},
            "print": {"x": 280, "y": 100},
            "speech_check": {"x": 280, "y": 220},
            "is_speech": {"x": 560, "y": 220},
            "denoise": {"x": 840, "y": 220},
            "pauses": {"x": 1120, "y": 140},
            "cut": {"x": 1400, "y": 220},
            "level": {"x": 1680, "y": 220},
            "vad": {"x": 1960, "y": 120},
            "whisper": {"x": 2240, "y": 220},
            "sensevoice": {"x": 2520, "y": 160},
            "speakers": {"x": 2240, "y": 360},
            "check": {"x": 2800, "y": 220}
        }}
    })
}

/// `entities-check`: the fallback pattern. A model (Settings › AI's, local by default) lists the named things in the
/// text, a model as judge scores each against the text, and only when some score under the threshold does an AI agent
/// (pick a frontier model in its endpoint) check, correct and complete those, with the archive and the graph as tools.
/// The merge passes on the agent's items when it ran, else the judge's. Run by hand.
pub fn entities_check_json() -> Value {
    json!({
        "format": 1,
        "id": ENTITIES_CHECK,
        "version": 1,
        "title": "Entities, judged, doubtful ones to an agent",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video", "document", "email", "webpage"]},
        "nodes": [
            {"id": "entities", "step": "llm.prompt", "title": "Find entities",
             "params": {"prompt": "List the people, places, organisations, events and other named things in this text, each once, with its type (Person, Location, Organization, Event, Product, Concept).\n\n{text}",
                        "output": "json",
                        "schema": {"type": "object", "required": ["entities"], "properties": {"entities": {"type": "array", "items": {
                            "type": "object", "required": ["label", "type"],
                            "properties": {"label": {"type": "string"}, "type": {"type": "string"}}}}}}}},
            {"id": "judge", "step": "llm.judge", "title": "Judge them", "params": {"threshold": 0.7}},
            {"id": "doubtful", "step": "control.if", "title": "Any doubtful?",
             "params": {"test": {"op": "output", "port": "value", "test": {"path": "/low_count", "cmp": "gt", "value": 0}}}},
            {"id": "agent", "step": "agent.run", "title": "Check them (AI agent)",
             "params": {"objective": "An earlier model found the entities below in this resource, and a judge doubted them. Check each against the resource and, when it helps, the archive and the knowledge graph: correct its name, spelling and type, drop what isn't there, and add any it missed. Give each item a confidence.\n\nDoubtful entities: {data_low}",
                        "tools": ["recordings", "graph", "files"],
                        "max_turns": 12, "minutes": 10, "max_tokens": 200000}},
            {"id": "result", "step": "control.merge", "title": "Entities"}
        ],
        "edges": [
            {"from": "entities.json", "to": "judge.items"},
            {"from": "judge.verdict", "to": "doubtful.value"},
            {"from": "doubtful.then", "to": "agent.go"},
            {"from": "doubtful.then", "to": "agent.data"},
            {"from": "agent.items", "to": "result.a"},
            {"from": "judge.items", "to": "result.b"}
        ],
        "layout": {"nodes": {"entities": {"x": 0, "y": 0}, "judge": {"x": 260, "y": 0}, "doubtful": {"x": 520, "y": 0},
                             "agent": {"x": 780, "y": -80}, "result": {"x": 1040, "y": 0}}}
    })
}

/// `ask-agent` ("Ask an AI agent"): the AI agent node ready to run, with nothing to set. Over each recording, video,
/// document, email or web page it runs on, the agent (Settings › AI's model) reads it, checks names against the
/// archive and the knowledge graph, and answers with a summary, topic tags and the people and things in it, each with
/// a confidence; the items go into search and the resource's page. Its tools are the node's default (all five; the
/// shell drops out by itself where the sandbox can't start). Run by hand: copy it to change the objective.
pub fn ask_agent_json() -> Value {
    json!({
        "format": 1,
        "id": ASK_AGENT,
        "version": 1,
        "title": "Ask an AI agent",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video", "document", "email", "webpage"]},
        "nodes": [
            {"id": "agent", "step": "agent.run", "title": "AI agent",
             "params": {"objective": "Say what this is about: who takes part, the main topics, and any decisions or things to follow up. Check names against the archive and the knowledge graph when it helps. Give tags for its topics, and items for the people, places and things in it, each with a confidence.",
                        "max_turns": 8, "minutes": 5}}
        ],
        "edges": [],
        "layout": {"nodes": {"agent": {"x": 0, "y": 0}}}
    })
}

/// `loop-body-example`: a loop's body. Loop input's value plus 1 is the round's result, and at 5 or more an if's
/// `then` reaches Loop result's `stop` (a break). Its test value is 4, so run by itself it gives 5 and says stop.
pub fn loop_body_example_json() -> Value {
    json!({
        "format": 1,
        "id": LOOP_BODY_EXAMPLE,
        "version": 1,
        "title": "Loop body example: add 1, stop at 5",
        "enabled": true,
        "triggers": ["manual"],
        "nodes": [
            {"id": "in", "step": "flow.input", "title": "Loop input", "params": {"value": 4}},
            {"id": "add", "step": "math.expr", "title": "Add 1", "params": {"expr": "a + 1"}},
            {"id": "enough", "step": "math.expr", "title": "5 or more?", "params": {"expr": "a >= 5"}},
            {"id": "out", "step": "flow.output", "title": "Loop result"}
        ],
        "edges": [
            {"from": "in.value", "to": "add.a"},
            {"from": "add.result", "to": "enough.a"},
            {"from": "add.result", "to": "enough.value"},
            {"from": "add.result", "to": "out.value"},
            {"from": "enough.then", "to": "out.stop"}
        ],
        "layout": {"nodes": {"in": {"x": 0, "y": 0}, "add": {"x": 260, "y": 0}, "enough": {"x": 520, "y": 80},
                             "out": {"x": 780, "y": 0}}}
    })
}

/// `loop-example`: *Repeat* runs the body from 0 until it says stop (5, after five rounds), with a cap of 20 rounds;
/// *For each* runs it over [1, 2, 3] (giving [2, 3, 4]). The start value and the list are Loop inputs' test values,
/// so a loop or a caller can hand this flow its own.
pub fn loop_example_json() -> Value {
    json!({
        "format": 1,
        "id": LOOP_EXAMPLE,
        "version": 1,
        "title": "Loop example: repeat until, and for each",
        "enabled": true,
        "triggers": ["manual"],
        "nodes": [
            {"id": "start", "step": "flow.input", "title": "Start value", "params": {"value": 0}},
            {"id": "repeat", "step": "flow.repeat", "title": "Repeat until it says stop",
             "params": {"flow": LOOP_BODY_EXAMPLE, "max_rounds": 20}},
            {"id": "list", "step": "flow.input", "title": "The list", "params": {"value": [1, 2, 3]}},
            {"id": "each", "step": "flow.for_each", "title": "For each",
             "params": {"flow": LOOP_BODY_EXAMPLE}}
        ],
        "edges": [
            {"from": "start.value", "to": "repeat.value"},
            {"from": "list.value", "to": "each.list"}
        ],
        "layout": {"nodes": {"start": {"x": 0, "y": -80}, "repeat": {"x": 260, "y": -80},
                             "list": {"x": 0, "y": 80}, "each": {"x": 260, "y": 80}}}
    })
}

/// `video-analysis` (ADR-087): the small video nodes together, run by hand: shot cuts and a summary reel of them,
/// motion (events and still stretches), keyframes with repeats dropped as a PDF, objects on the keyframes tracked.
pub fn video_analysis_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_ANALYSIS,
        "version": 1,
        "title": "Video analysis, step by step",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "cuts", "step": "video.cuts", "title": "Shot cuts"},
            {"id": "summary", "step": "video.summary", "title": "Summary reel"},
            {"id": "motion", "step": "video.motion", "title": "Motion"},
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "dedupe", "step": "frames.dedupe", "title": "Drop repeats"},
            {"id": "pdf", "step": "frames.pdf", "title": "Frames to PDF"},
            {"id": "objects", "step": "image.detect", "title": "Objects"},
            {"id": "track", "step": "objects.track", "title": "Track objects"}
        ],
        "edges": [
            {"from": "cuts.scenes", "to": "summary.scenes"},
            {"from": "keyframes.frames", "to": "dedupe.frames"},
            {"from": "dedupe.frames", "to": "pdf.frames"},
            {"from": "keyframes.frames", "to": "objects.frames"},
            {"from": "objects.detections", "to": "track.detections"}
        ],
        "layout": {"nodes": {
            "cuts": {"x": 0, "y": 0}, "summary": {"x": 280, "y": 0},
            "motion": {"x": 0, "y": 140},
            "keyframes": {"x": 0, "y": 280}, "dedupe": {"x": 280, "y": 280}, "pdf": {"x": 560, "y": 280},
            "objects": {"x": 280, "y": 420}, "track": {"x": 560, "y": 420}
        }}
    })
}

/// `text-analysis` (ADR-087): the small text nodes over a document, email or web page's text, run by hand: tidied,
/// key phrases, links and addresses, its tone, the names in it (Settings › AI's model).
pub fn text_analysis_json() -> Value {
    json!({
        "format": 1,
        "id": TEXT_ANALYSIS,
        "version": 1,
        "title": "Text: key phrases, links, tone, names",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["document", "email", "webpage"]},
        "nodes": [
            {"id": "clean", "step": "text.clean", "title": "Tidy text"},
            {"id": "keywords", "step": "text.keywords", "title": "Key phrases"},
            {"id": "links", "step": "text.links", "title": "Links and addresses"},
            {"id": "tone", "step": "text.sentiment", "title": "Tone of the text"},
            {"id": "names", "step": "text.entities", "title": "Names in the text"}
        ],
        "edges": [
            {"from": "clean.text", "to": "keywords.text"},
            {"from": "clean.text", "to": "links.text"},
            {"from": "clean.text", "to": "tone.text"},
            {"from": "clean.text", "to": "names.text"}
        ],
        "layout": {"nodes": {
            "clean": {"x": 0, "y": 160}, "keywords": {"x": 280, "y": 0}, "links": {"x": 280, "y": 110},
            "tone": {"x": 280, "y": 220}, "names": {"x": 280, "y": 330}
        }}
    })
}

/// `sounds` (ADR-088): every new recording's and video's sound heard by itself as it comes in: decoded, then CLAP
/// every 10 seconds (sound search, sounds like this, sound tags at their times). Run by hand over older ones (the
/// Search page's *Listen to my recordings*).
pub fn sounds_json() -> Value {
    json!({
        "format": 1,
        "id": SOUNDS,
        "version": 2,
        "title": "Sounds: what each recording sounds like (search)",
        "enabled": true,
        "triggers": ["media.added", "resource.added", "manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "decode", "step": "audio.decode", "title": "Decode"},
            {"id": "embed", "step": "sound.embed", "title": "What it sounds like (search)"},
            {"id": "classes", "step": "sound.classify", "title": "Sounds, second by second"}
        ],
        "edges": [
            {"from": "decode.audio", "to": "embed.audio"},
            {"from": "decode.audio", "to": "classes.audio"}
        ],
        "layout": {"nodes": {"decode": {"x": 0, "y": 0}, "embed": {"x": 280, "y": 0}, "classes": {"x": 280, "y": 140}}}
    })
}

/// `bodies-and-gaze` (ADR-088): on a picture, each person's body pose, where each face looks (and at whom), and
/// cut-outs of the objects found. Run by hand: Segment Anything takes seconds a picture.
pub fn bodies_json() -> Value {
    json!({
        "format": 1,
        "id": BODIES,
        "version": 1,
        "title": "Bodies, gaze and cut-outs (pictures)",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["image"]},
        "nodes": [
            {"id": "pose", "step": "image.pose", "title": "Body pose"},
            {"id": "gaze", "step": "image.gaze", "title": "Where they look"},
            {"id": "objects", "step": "image.detect", "title": "Objects"},
            {"id": "masks", "step": "image.masks", "title": "Cut out (Segment Anything)"}
        ],
        "edges": [
            {"from": "objects.detections", "to": "masks.objects"}
        ],
        "layout": {"nodes": {
            "pose": {"x": 0, "y": 0}, "gaze": {"x": 0, "y": 110},
            "objects": {"x": 0, "y": 220}, "masks": {"x": 280, "y": 220}
        }}
    })
}

/// `video-bodies-and-gaze` (ADR-088): the same on a video's keyframes, each at its time. Run by hand.
pub fn video_bodies_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_BODIES,
        "version": 1,
        "title": "Bodies, gaze and cut-outs (videos)",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "pose", "step": "image.pose", "title": "Body pose"},
            {"id": "gaze", "step": "image.gaze", "title": "Where they look"},
            {"id": "objects", "step": "image.detect", "title": "Objects"},
            {"id": "masks", "step": "image.masks", "title": "Cut out (Segment Anything)"}
        ],
        "edges": [
            {"from": "keyframes.frames", "to": "pose.frames"},
            {"from": "keyframes.frames", "to": "gaze.frames"},
            {"from": "keyframes.frames", "to": "objects.frames"},
            {"from": "keyframes.frames", "to": "masks.frames"},
            {"from": "objects.detections", "to": "masks.objects"}
        ],
        "layout": {"nodes": {
            "keyframes": {"x": 0, "y": 160}, "pose": {"x": 280, "y": 0}, "gaze": {"x": 280, "y": 110},
            "objects": {"x": 280, "y": 220}, "masks": {"x": 560, "y": 220}
        }}
    })
}

/// `picture-detail` (ADR-135): on a picture, the hands and their gestures, each person whole, the mesh of each face,
/// what the picture is of, and everyone cut out with the background cleared. Run by hand.
pub fn picture_detail_json() -> Value {
    json!({
        "format": 1,
        "id": PICTURE_DETAIL,
        "version": 1,
        "title": "Pictures in detail: hands, faces, bodies, cut-outs",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["image"]},
        "nodes": [
            {"id": "decode", "step": "image.decode", "title": "Viewable picture"},
            {"id": "hands", "step": "image.hands", "title": "Hands and gestures"},
            {"id": "whole", "step": "image.whole_body", "title": "Whole body"},
            {"id": "mesh", "step": "image.face_mesh", "title": "Face mesh"},
            {"id": "kind", "step": "image.classify", "title": "What kind of thing"},
            {"id": "cutout", "step": "image.cutout", "title": "Cut out people"},
            {"id": "background", "step": "image.background", "title": "Clear the background"}
        ],
        "edges": [
            {"from": "decode.image", "to": "hands.image"},
            {"from": "decode.image", "to": "whole.image"},
            {"from": "decode.image", "to": "mesh.image"},
            {"from": "decode.image", "to": "kind.image"},
            {"from": "decode.image", "to": "cutout.image"},
            {"from": "decode.image", "to": "background.image"},
            {"from": "cutout.detections", "to": "background.cutouts"}
        ],
        "layout": {"nodes": {
            "decode": {"x": 0, "y": 220}, "hands": {"x": 280, "y": 0}, "whole": {"x": 280, "y": 110},
            "mesh": {"x": 280, "y": 220}, "kind": {"x": 280, "y": 330}, "cutout": {"x": 280, "y": 440},
            "background": {"x": 560, "y": 440}
        }}
    })
}

/// `video-follow` (ADR-135): a frame every second, the objects on each, and each object cut out and followed from
/// frame to frame. Run by hand.
pub fn video_follow_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_FOLLOW,
        "version": 1,
        "title": "Follow things through a video",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "frames", "step": "video.frames", "title": "A frame every second"},
            {"id": "objects", "step": "image.detect", "title": "Objects", "params": {"model": "rf-detr", "min_confidence": 0.5}},
            {"id": "follow", "step": "objects.follow", "title": "Follow them"}
        ],
        "edges": [
            {"from": "frames.frames", "to": "objects.frames"},
            {"from": "frames.frames", "to": "follow.frames"},
            {"from": "objects.detections", "to": "follow.objects"}
        ],
        "layout": {"nodes": {
            "frames": {"x": 0, "y": 0}, "objects": {"x": 280, "y": 110}, "follow": {"x": 560, "y": 0}
        }}
    })
}

/// `sound-classes` (ADR-135): the sounds of a recording or a video, second by second. Run by hand.
pub fn sound_classes_json() -> Value {
    json!({
        "format": 1,
        "id": SOUND_CLASSES,
        "version": 1,
        "title": "Which sounds, second by second",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "decode", "step": "audio.decode", "title": "Decode"},
            {"id": "sounds", "step": "sound.classify", "title": "Which sounds"}
        ],
        "edges": [
            {"from": "decode.audio", "to": "sounds.audio"}
        ],
        "layout": {"nodes": {"decode": {"x": 0, "y": 0}, "sounds": {"x": 280, "y": 0}}}
    })
}

/// `meaning` (ADR-136): each picture, each video (what it shows and what it sounds like) and each recording read by
/// EmbeddingGemma 2, for one search over everything. Run by hand: a long video takes a while.
pub fn meaning_json() -> Value {
    json!({
        "format": 1,
        "id": MEANING,
        "version": 1,
        "title": "Search everything by meaning",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["image", "video", "audio"]},
        "nodes": [
            {"id": "picture", "step": "image.decode", "title": "Viewable picture"},
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "sound", "step": "audio.decode", "title": "Its sound"},
            {"id": "pictures", "step": "media.embed", "title": "Index pictures"},
            {"id": "videos", "step": "media.embed", "title": "Index what videos show"},
            {"id": "sounds", "step": "media.embed", "title": "Index sounds"}
        ],
        "edges": [
            {"from": "picture.image", "to": "pictures.image"},
            {"from": "keyframes.frames", "to": "videos.frames"},
            {"from": "sound.audio", "to": "sounds.audio"}
        ],
        "layout": {"nodes": {
            "picture": {"x": 0, "y": 0}, "keyframes": {"x": 0, "y": 110}, "sound": {"x": 0, "y": 220},
            "pictures": {"x": 280, "y": 0}, "videos": {"x": 280, "y": 110}, "sounds": {"x": 280, "y": 220}
        }}
    })
}

/// The sound of a video, transcribed: decode, speech found, whisper. Shared by the frame and shot workflows.
fn sound_nodes() -> (Vec<Value>, Vec<Value>) {
    (
        vec![
            json!({"id": "sound", "step": "audio.decode", "title": "Its sound"}),
            json!({"id": "speech", "step": "audio.vad", "title": "Speech (VAD)"}),
            json!({"id": "words", "step": "asr.whisper", "title": "Transcribe (whisper)"}),
        ],
        vec![
            json!({"from": "sound.audio", "to": "speech.audio"}),
            json!({"from": "sound.audio", "to": "words.audio"}),
            json!({"from": "speech.spans", "to": "words.spans"}),
        ],
    )
}

fn with_sound(mut flow: Value, y: i64) -> Value {
    let (nodes, edges) = sound_nodes();
    if let Some(n) = flow["nodes"].as_array_mut() {
        n.extend(nodes);
    }
    if let Some(e) = flow["edges"].as_array_mut() {
        e.extend(edges);
    }
    if let Some(l) = flow["layout"]["nodes"].as_object_mut() {
        l.insert("sound".into(), json!({"x": 0, "y": y}));
        l.insert("speech".into(), json!({"x": 280, "y": y}));
        l.insert("words".into(), json!({"x": 560, "y": y}));
    }
    flow
}

/// `video-by-frames` (ADR-089): the frame-based workflow. A frame every 2 seconds, near repeats dropped, then each
/// frame described (Florence-2), its objects found, its text read and indexed by meaning, and its CLIP vector kept
/// for picture search; the sound transcribed beside it. Run by hand.
pub fn video_by_frames_json() -> Value {
    with_sound(
        json!({
            "format": 1,
            "id": VIDEO_BY_FRAMES,
            "version": 1,
            "title": "Videos by frames: sample, drop repeats, describe, transcribe",
            "enabled": true,
            "triggers": ["manual"],
            "takes": {"op": "kind", "any": ["video"]},
            "nodes": [
                {"id": "frames", "step": "video.frames", "title": "A frame every 2 s", "params": {"every_s": 2}},
                {"id": "dedupe", "step": "frames.dedupe", "title": "Drop repeats"},
                {"id": "describe", "step": "image.describe", "title": "Describe each frame",
                 "params": {"model": "florence-2", "detail": "detailed"}},
                {"id": "objects", "step": "image.detect", "title": "Objects"},
                {"id": "ocr", "step": "image.ocr", "title": "Read text (OCR)"},
                {"id": "meaning", "step": "text.embed", "title": "Index text by meaning"},
                {"id": "embed", "step": "image.embed", "title": "What it shows (search)"}
            ],
            "edges": [
                {"from": "frames.frames", "to": "dedupe.frames"},
                {"from": "dedupe.frames", "to": "describe.frames"},
                {"from": "dedupe.frames", "to": "objects.frames"},
                {"from": "dedupe.frames", "to": "ocr.frames"},
                {"from": "ocr.text", "to": "meaning.after"},
                {"from": "dedupe.frames", "to": "embed.frames"}
            ],
            "layout": {"nodes": {
                "frames": {"x": 0, "y": 160}, "dedupe": {"x": 280, "y": 160},
                "describe": {"x": 560, "y": 0}, "objects": {"x": 560, "y": 110}, "ocr": {"x": 560, "y": 220},
                "meaning": {"x": 840, "y": 220}, "embed": {"x": 560, "y": 330}
            }}
        }),
        480,
    )
}

/// `video-by-shots` (ADR-089): the shot-based workflow. The video cut at its shots, a frame a second, the frames of
/// each shot, then for each shot its vector (scene search), a caption, labels (how it's filmed) and a clip of its
/// own; the sound transcribed beside it. Run by hand; switch Shot cuts for Even stretches for long-shot videos.
pub fn video_by_shots_json() -> Value {
    with_sound(
        json!({
            "format": 1,
            "id": VIDEO_BY_SHOTS,
            "version": 1,
            "title": "Videos by shots: cut, describe, label, index, clip, transcribe",
            "enabled": true,
            "triggers": ["manual"],
            "takes": {"op": "kind", "any": ["video"]},
            "nodes": [
                {"id": "cuts", "step": "video.cuts", "title": "Shot cuts"},
                {"id": "frames", "step": "video.frames", "title": "A frame a second", "params": {"every_s": 1, "max_px": 768}},
                {"id": "pick", "step": "shots.frames", "title": "Frames of each shot", "params": {"pick": "first-middle-last"}},
                {"id": "embed", "step": "shots.embed", "title": "Shot vectors (scene search)"},
                {"id": "describe", "step": "shots.describe", "title": "Describe each shot"},
                {"id": "labels", "step": "shots.classify", "title": "Label each shot"},
                {"id": "clips", "step": "shots.clips", "title": "Clip each shot"}
            ],
            "edges": [
                {"from": "cuts.scenes", "to": "pick.scenes"},
                {"from": "frames.frames", "to": "pick.frames"},
                {"from": "pick.scenes", "to": "embed.scenes"},
                {"from": "pick.scenes", "to": "describe.scenes"},
                {"from": "pick.scenes", "to": "labels.scenes"},
                {"from": "cuts.scenes", "to": "clips.scenes"}
            ],
            "layout": {"nodes": {
                "cuts": {"x": 0, "y": 0}, "frames": {"x": 0, "y": 200}, "pick": {"x": 280, "y": 100},
                "embed": {"x": 560, "y": 0}, "describe": {"x": 560, "y": 110}, "labels": {"x": 560, "y": 220},
                "clips": {"x": 280, "y": -100}
            }}
        }),
        420,
    )
}

/// `video-scenes` (ADR-089): the video-embedding workflow. Each new video cut at its shots, a small frame a second,
/// the middle frame of each shot, and each shot's vector in the scene index, so Scene search finds it by words or by
/// a picture. Light: CLIP on one small frame a shot. By itself as videos come in; Scene search's *Index my videos*
/// runs it over older ones; a watched folder's `flows: {"video-scenes": false}` keeps it off.
pub fn video_scenes_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_SCENES,
        "version": 1,
        "title": "Videos: scenes for scene search",
        "enabled": true,
        "triggers": ["media.added", "resource.added", "manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "cuts", "step": "video.cuts", "title": "Shot cuts"},
            {"id": "frames", "step": "video.frames", "title": "A small frame a second",
             "params": {"every_s": 1, "max_px": 384}},
            {"id": "pick", "step": "shots.frames", "title": "Middle of each shot", "params": {"pick": "middle"}},
            {"id": "embed", "step": "shots.embed", "title": "Shot vectors (scene search)"}
        ],
        "edges": [
            {"from": "cuts.scenes", "to": "pick.scenes"},
            {"from": "frames.frames", "to": "pick.frames"},
            {"from": "pick.scenes", "to": "embed.scenes"}
        ],
        "layout": {"nodes": {"cuts": {"x": 0, "y": 0}, "frames": {"x": 0, "y": 140},
                             "pick": {"x": 280, "y": 70}, "embed": {"x": 560, "y": 70}}}
    })
}

/// `video-dataset` (ADR-089, the steps of Hugging Face's video-dataset-scripts as nodes): shots cut and clipped
/// exactly, each shot's first, middle and last frames scored for looks, watermark and motion, the poor ones dropped,
/// the rest described in detail and exported as a video training set. Run by hand.
pub fn video_dataset_json() -> Value {
    json!({
        "format": 1,
        "id": VIDEO_DATASET,
        "version": 1,
        "title": "Video training set: shots, scores, filter, captions, export",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["video"]},
        "nodes": [
            {"id": "cuts", "step": "video.cuts", "title": "Shot cuts", "params": {"min_s": 2}},
            {"id": "frames", "step": "video.frames", "title": "A frame a second", "params": {"every_s": 1, "max_px": 768}},
            {"id": "pick", "step": "shots.frames", "title": "First, middle, last", "params": {"pick": "first-middle-last"}},
            {"id": "looks", "step": "image.aesthetic", "title": "How good it looks"},
            {"id": "watermark", "step": "image.watermark", "title": "Watermark or logo"},
            {"id": "motion", "step": "shots.motion", "title": "Motion"},
            {"id": "keep", "step": "shots.filter", "title": "Keep good shots",
             "params": {"min_s": 2, "max_s": 20, "at_least": {"aesthetic": 4.5, "motion": 0.01}, "at_most": {"watermark": 0.6}}},
            {"id": "clips", "step": "shots.clips", "title": "Clip each shot", "params": {"exact": true}},
            {"id": "describe", "step": "shots.describe", "title": "Describe each shot",
             "params": {"model": "florence-2", "detail": "detailed"}},
            {"id": "export", "step": "export.video_dataset", "title": "Export the training set"}
        ],
        "edges": [
            {"from": "cuts.scenes", "to": "pick.scenes"},
            {"from": "frames.frames", "to": "pick.frames"},
            {"from": "pick.scenes", "to": "looks.scenes"},
            {"from": "looks.scenes", "to": "watermark.scenes"},
            {"from": "watermark.scenes", "to": "motion.scenes"},
            {"from": "frames.frames", "to": "motion.frames"},
            {"from": "motion.scenes", "to": "keep.scenes"},
            {"from": "keep.scenes", "to": "clips.scenes"},
            {"from": "clips.scenes", "to": "describe.scenes"},
            {"from": "describe.scenes", "to": "export.scenes"}
        ],
        "layout": {"nodes": {
            "cuts": {"x": 0, "y": 0}, "frames": {"x": 0, "y": 160}, "pick": {"x": 280, "y": 80},
            "looks": {"x": 560, "y": 80}, "watermark": {"x": 840, "y": 80}, "motion": {"x": 1120, "y": 80},
            "keep": {"x": 1400, "y": 80}, "clips": {"x": 1680, "y": 80}, "describe": {"x": 1960, "y": 80},
            "export": {"x": 2240, "y": 80}
        }}
    })
}

/// The tail every dataset flow ends with: split by file, your review, frozen, JSON Lines.
fn dataset_tail(from: &str, x0: i64, y: i64) -> (Vec<Value>, Vec<Value>, Vec<(String, Value)>) {
    let nodes = vec![
        json!({"id": "split", "step": "data.split", "title": "Split by file"}),
        json!({"id": "review", "step": "data.review", "title": "Your review"}),
        json!({"id": "freeze", "step": "data.version", "title": "Freeze the version"}),
        json!({"id": "jsonl", "step": "data.export.jsonl", "title": "JSON Lines"}),
    ];
    let edges = vec![
        json!({"from": from, "to": "split.examples"}),
        json!({"from": "split.examples", "to": "review.examples"}),
        json!({"from": "review.examples", "to": "freeze.examples"}),
        json!({"from": "freeze.version", "to": "jsonl.version"}),
    ];
    let layout = ["split", "review", "freeze", "jsonl"]
        .iter()
        .enumerate()
        .map(|(i, id)| (id.to_string(), json!({"x": x0 + 280 * i as i64, "y": y})))
        .collect();
    (nodes, edges, layout)
}

/// A dataset flow from its head (nodes, edges, layout) and the port its examples leave from.
#[expect(
    clippy::too_many_arguments,
    reason = "one flat call per built-in flow reads better than a builder"
)]
fn dataset_flow(
    id: &str,
    title: &str,
    takes: Value,
    mut nodes: Vec<Value>,
    mut edges: Vec<Value>,
    mut layout: Vec<(String, Value)>,
    from: &str,
    tail_y: i64,
) -> Value {
    let (n, e, l) = dataset_tail(from, 0, tail_y);
    nodes.extend(n);
    edges.extend(e);
    layout.extend(l);
    let layout: serde_json::Map<String, Value> = layout.into_iter().collect();
    let mut flow = json!({
        "format": 1, "id": id, "version": 1, "title": title, "enabled": true, "triggers": ["manual"],
        "takes": takes, "nodes": nodes, "edges": edges, "layout": {"nodes": layout},
    });
    if flow["takes"].is_null()
        && let Some(o) = flow.as_object_mut()
    {
        o.remove("takes");
    }
    flow
}

fn at(x: i64, y: i64) -> Value {
    json!({"x": x, "y": y})
}

fn documents() -> Value {
    json!({"op": "kind", "any": ["document", "email", "webpage"]})
}

/// `dataset-doc-qa` (ADR-090): a document tidied, cut into chunks, masked, the dataset's label tree grown and the
/// chunks tagged with it, questions written and answered with their reasoning, scored and filtered, then the usual
/// tail. Its rows go to `doc-qa`.
pub fn doc_qa_json() -> Value {
    dataset_flow(
        DATASET_DOC_QA,
        "Dataset: questions and answers from documents",
        documents(),
        vec![
            json!({"id": "clean", "step": "text.clean", "title": "Tidy text"}),
            json!({"id": "chunk", "step": "text.chunk", "title": "Chunks"}),
            json!({"id": "mask", "step": "data.mask", "title": "Mask personal details", "params": {"dataset": DOC_QA_DATASET}}),
            json!({"id": "labels", "step": "data.labels", "title": "Label tree"}),
            json!({"id": "tag", "step": "data.tag", "title": "Tag chunks"}),
            json!({"id": "questions", "step": "data.questions", "title": "Questions"}),
            json!({"id": "answers", "step": "data.answers", "title": "Answers with reasoning"}),
            json!({"id": "judge", "step": "data.judge", "title": "Score the pairs"}),
            json!({"id": "filter", "step": "data.filter", "title": "Filter"}),
        ],
        vec![
            json!({"from": "clean.text", "to": "chunk.text"}),
            json!({"from": "chunk.passages", "to": "mask.passages"}),
            json!({"from": "mask.passages", "to": "labels.passages"}),
            json!({"from": "labels.passages", "to": "tag.passages"}),
            json!({"from": "labels.labels", "to": "tag.labels"}),
            json!({"from": "tag.passages", "to": "questions.passages"}),
            json!({"from": "questions.examples", "to": "answers.examples"}),
            json!({"from": "answers.examples", "to": "judge.examples"}),
            json!({"from": "judge.examples", "to": "filter.examples"}),
        ],
        vec![
            ("clean".into(), at(0, 0)),
            ("chunk".into(), at(280, 0)),
            ("mask".into(), at(560, 0)),
            ("labels".into(), at(840, 0)),
            ("tag".into(), at(0, 200)),
            ("questions".into(), at(280, 200)),
            ("answers".into(), at(560, 200)),
            ("judge".into(), at(840, 200)),
            ("filter".into(), at(1120, 200)),
        ],
        "filter.examples",
        400,
    )
}

/// `dataset-doc-dialogue` (ADR-090): conversations from a document's chunks, into `doc-dialogue`.
pub fn doc_dialogue_json() -> Value {
    dataset_flow(
        DATASET_DOC_DIALOGUE,
        "Dataset: conversations from documents",
        documents(),
        vec![
            json!({"id": "clean", "step": "text.clean", "title": "Tidy text"}),
            json!({"id": "chunk", "step": "text.chunk", "title": "Chunks"}),
            json!({"id": "mask", "step": "data.mask", "title": "Mask personal details", "params": {"dataset": DOC_DIALOGUE_DATASET}}),
            json!({"id": "dialogue", "step": "data.dialogue", "title": "Conversations"}),
        ],
        vec![
            json!({"from": "clean.text", "to": "chunk.text"}),
            json!({"from": "chunk.passages", "to": "mask.passages"}),
            json!({"from": "mask.passages", "to": "dialogue.passages"}),
        ],
        vec![
            ("clean".into(), at(0, 0)),
            ("chunk".into(), at(280, 0)),
            ("mask".into(), at(560, 0)),
            ("dialogue".into(), at(840, 0)),
        ],
        "dialogue.examples",
        200,
    )
}

/// `dataset-doc-eval` (ADR-090): eval questions with known answers from a document's chunks, into `doc-eval`.
pub fn doc_eval_json() -> Value {
    dataset_flow(
        DATASET_DOC_EVAL,
        "Eval set: questions with known answers from documents",
        documents(),
        vec![
            json!({"id": "clean", "step": "text.clean", "title": "Tidy text"}),
            json!({"id": "chunk", "step": "text.chunk", "title": "Chunks"}),
            json!({"id": "mask", "step": "data.mask", "title": "Mask personal details", "params": {"dataset": DOC_EVAL_DATASET}}),
            json!({"id": "questions", "step": "eval.questions", "title": "Eval questions"}),
        ],
        vec![
            json!({"from": "clean.text", "to": "chunk.text"}),
            json!({"from": "chunk.passages", "to": "mask.passages"}),
            json!({"from": "mask.passages", "to": "questions.passages"}),
        ],
        vec![
            ("clean".into(), at(0, 0)),
            ("chunk".into(), at(280, 0)),
            ("mask".into(), at(560, 0)),
            ("questions".into(), at(840, 0)),
        ],
        "questions.examples",
        200,
    )
}

/// `dataset-distill` (ADR-090): a topic laid out by a model as a label tree with questions, answered with their
/// reasoning, into `distilled`; run it once, on any one file. Set the topic on the Distil node first (a clone).
pub fn distill_json() -> Value {
    dataset_flow(
        DATASET_DISTILL,
        "Dataset: distil a topic (no documents)",
        Value::Null,
        vec![
            json!({"id": "distill", "step": "data.distill", "title": "Distil a topic",
                   "params": {"topic": "Personal knowledge management", "dataset": DISTILL_DATASET}}),
            json!({"id": "answers", "step": "data.answers", "title": "Answers with reasoning"}),
        ],
        vec![json!({"from": "distill.examples", "to": "answers.examples"})],
        vec![("distill".into(), at(0, 0)), ("answers".into(), at(280, 0))],
        "answers.examples",
        200,
    )
}

/// `dataset-image-qa` (ADR-090): questions and answers about pictures by a vision model, into `image-qa` (a PDF's
/// pages: `dataset-pdf-qa`, which the documents crate brings, since Draw pages is its node).
pub fn image_qa_json() -> Value {
    dataset_flow(
        DATASET_IMAGE_QA,
        "Dataset: questions and answers about pictures",
        json!({"op": "kind", "any": ["image"]}),
        vec![
            json!({"id": "qa", "step": "data.image_qa", "title": "Questions about the picture",
                    "params": {"dataset": IMAGE_QA_DATASET}}),
        ],
        vec![],
        vec![("qa".into(), at(0, 0))],
        "qa.examples",
        200,
    )
}

/// `catch-up` (ADR-144): each recording read for promises and news as it's transcribed, by rules on this computer.
pub fn catch_up_json() -> Value {
    json!({
        "format": 1,
        "id": CATCH_UP,
        "version": 1,
        "title": "Catch up",
        "enabled": true,
        "triggers": ["media.transcribed", "manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [{"id": "catch_up", "step": "people.catch_up", "title": "Catch up"}],
        "edges": [],
        "layout": {"nodes": {"catch_up": {"x": 0, "y": 0}}}
    })
}

/// `happening` (ADR-222): each new picture and video looked at for what people are doing, what kind of place it is, and
/// how the faces look (a man's or a woman's, happy, sad...). Guesses, asked about on Review. Its keyframes are the ones
/// `video-frames` takes, so they're taken once.
pub fn happening_json() -> Value {
    json!({
        "format": 1,
        "id": HAPPENING,
        "version": 1,
        "title": "What's happening, where, and how people look",
        "enabled": true,
        "triggers": ["media.added", "resource.added", "manual"],
        "takes": {"op": "kind", "any": ["image", "video"]},
        "nodes": [
            {"id": "decode", "step": "image.decode", "title": "Frames"},
            {"id": "keyframes", "step": "video.keyframes", "title": "Keyframes"},
            {"id": "happening", "step": "see.happening", "title": "What's happening"},
            {"id": "look", "step": "people.look", "title": "How people look"}
        ],
        "edges": [
            {"from": "decode.image", "to": "happening.image"},
            {"from": "decode.image", "to": "look.image"},
            {"from": "keyframes.frames", "to": "happening.frames"},
            {"from": "keyframes.frames", "to": "look.frames"}
        ],
        "layout": {"nodes": {"decode": {"x": 0, "y": 0}, "keyframes": {"x": 0, "y": 140},
                             "happening": {"x": 280, "y": 0}, "look": {"x": 280, "y": 140}}}
    })
}

/// `heard` (ADR-222): each conversation, once it's transcribed: how each voice sounds, and the dates and times said.
pub fn heard_json() -> Value {
    json!({
        "format": 1,
        "id": HEARD,
        "version": 1,
        "title": "How people sound, and the dates they say",
        "enabled": true,
        "triggers": ["media.transcribed", "manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "sound", "step": "people.sound", "title": "How people sound"},
            {"id": "dates", "step": "text.dates", "title": "Dates and times said"}
        ],
        "edges": [],
        "layout": {"nodes": {"sound": {"x": 0, "y": 0}, "dates": {"x": 0, "y": 140}}}
    })
}

/// `recording-place` (ADR-222): where a video or a recording was made, from what the camera or phone wrote in it.
pub fn recording_place_json() -> Value {
    json!({
        "format": 1,
        "id": RECORDING_PLACE,
        "version": 1,
        "title": "Where recordings and videos were made",
        "enabled": true,
        "triggers": ["media.added", "resource.added", "manual"],
        "takes": {"op": "kind", "any": ["audio", "video"]},
        "nodes": [
            {"id": "probe", "step": "meta.probe", "title": "File facts"},
            {"id": "place", "step": "meta.place", "title": "Place"}
        ],
        "edges": [{"from": "probe.facts", "to": "place.facts"}],
        "layout": {"nodes": {"probe": {"x": 0, "y": 0}, "place": {"x": 280, "y": 0}}}
    })
}

/// A flow run by hand over recordings of these kinds.
fn by_hand(id: &str, title: &str, kinds: &[&str], nodes: Value, edges: Value) -> Value {
    let layout: serde_json::Map<String, Value> = nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["id"].as_str())
        .enumerate()
        .map(|(i, id)| (id.to_string(), json!({"x": 260 * i, "y": 0})))
        .collect();
    json!({
        "format": 1,
        "id": id,
        "version": 1,
        "title": title,
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": kinds},
        "nodes": nodes,
        "edges": edges,
        "layout": {"nodes": layout}
    })
}

/// `video-subtitles` (ADR-166): the transcript put on the video as subtitles.
pub fn video_subtitles_json() -> Value {
    let nodes = json!([{"id": "subtitles", "step": "video.add_subtitles", "title": "Subtitles on the video"}]);
    by_hand(
        VIDEO_SUBTITLES,
        "Video: add subtitles",
        &["video"],
        nodes,
        json!([]),
    )
}

/// `video-blur` (ADR-166): a copy to share, with faces and private text blurred and private words silenced.
pub fn video_blur_json() -> Value {
    let nodes =
        json!([{"id": "blur", "step": "video.redact", "title": "Blur faces and private text"}]);
    by_hand(
        VIDEO_BLUR,
        "Video: blur faces and private text",
        &["video"],
        nodes,
        json!([]),
    )
}

/// `video-spotlight` (ADR-179): a copy with the things pressed on blurred, or kept while the rest goes.
pub fn video_spotlight_json() -> Value {
    let nodes = json!([{"id": "spotlight", "step": "video.spotlight", "title": "Blur or keep what you press on"}]);
    by_hand(
        VIDEO_SPOTLIGHT,
        "Video: blur or keep what you press on",
        &["video"],
        nodes,
        json!([]),
    )
}

/// `split-recording` (ADR-166): a long meeting cut into files at its breaks and pauses.
pub fn split_recording_json() -> Value {
    let nodes = json!([
        {"id": "where", "step": "media.parts", "title": "Where to split"},
        {"id": "split", "step": "media.split", "title": "Split into files"}
    ]);
    let edges = json!([{"from": "where.scenes", "to": "split.scenes"}]);
    by_hand(
        SPLIT_RECORDING,
        "Split a long recording",
        &["audio", "video"],
        nodes,
        edges,
    )
}

/// `cut-by-words` (ADR-192): a copy without the lines left out of its transcript.
pub fn cut_by_words_json() -> Value {
    let nodes = json!([{"id": "cut", "step": "media.cut", "title": "Cut by its words"}]);
    by_hand(
        CUT_BY_WORDS,
        "Cut a recording by its words",
        &["audio", "video"],
        nodes,
        json!([]),
    )
}

/// `video-convert` (ADR-166): a copy that plays everywhere, a smaller one, or only the sound.
pub fn video_convert_json() -> Value {
    let nodes = json!([{"id": "convert", "step": "video.transcode", "title": "Convert"}]);
    by_hand(
        VIDEO_CONVERT,
        "Video: convert or make smaller",
        &["video"],
        nodes,
        json!([]),
    )
}

/// `video-larger` (ADR-166): a small or old video enlarged.
pub fn video_larger_json() -> Value {
    let nodes = json!([{"id": "larger", "step": "video.upscale", "title": "Enlarge the video"}]);
    by_hand(
        VIDEO_LARGER,
        "Video: make larger",
        &["video"],
        nodes,
        json!([]),
    )
}

/// `video-script-subtitles` (ADR-166): a text you have already, timed by what is heard, as subtitles.
pub fn video_script_json() -> Value {
    let nodes = json!([
        {"id": "match", "step": "audio.align", "title": "Line up the text"},
        {"id": "subtitles", "step": "video.add_subtitles", "title": "Subtitles on the video"}
    ]);
    let edges = json!([{"from": "match.transcript", "to": "subtitles.transcript"}]);
    by_hand(
        VIDEO_SCRIPT,
        "Video: subtitles from your own text",
        &["video"],
        nodes,
        edges,
    )
}

/// `call-sides` (ADR-166): who said what in a call with each side on its own channel.
pub fn call_sides_json() -> Value {
    let nodes =
        json!([{"id": "sides", "step": "audio.channels", "title": "The two sides of a call"}]);
    by_hand(
        CALL_SIDES,
        "Call: who said what, by its two sides",
        &["audio", "video"],
        nodes,
        json!([]),
    )
}

/// `loudness` (ADR-166): how loud a recording is, and where it's much louder.
pub fn loudness_json() -> Value {
    let nodes = json!([{"id": "loud", "step": "audio.loudness", "title": "How loud it is"}]);
    by_hand(
        LOUDNESS,
        "Recording: how loud it is",
        &["audio", "video"],
        nodes,
        json!([]),
    )
}

/// `video-quiet-parts` (ADR-166): black, frozen and silent parts, and the subtitles a video came with.
pub fn video_quiet_parts_json() -> Value {
    let nodes = json!([
        {"id": "cues", "step": "video.cues", "title": "Black, frozen and silent parts"},
        {"id": "came_with", "step": "video.subtitles", "title": "Subtitles it came with"}
    ]);
    by_hand(
        VIDEO_QUIET_PARTS,
        "Video: quiet parts and its own subtitles",
        &["video"],
        nodes,
        json!([]),
    )
}

pub fn flows() -> Result<Vec<Flow>, Vec<Problem>> {
    let mut all = vec![
        Flow::from_json(&transcription_json().to_string())?,
        Flow::from_json(&dataset_work_tech_json().to_string())?,
        Flow::from_json(&video_frames_json().to_string())?,
        Flow::from_json(&picture_facts_json().to_string())?,
        Flow::from_json(&dataset_screen_json().to_string())?,
        Flow::from_json(&video_actions_json().to_string())?,
        Flow::from_json(&dataset_actions_json().to_string())?,
        Flow::from_json(&audio_restore_json().to_string())?,
        Flow::from_json(&picture_restore_json().to_string())?,
        Flow::from_json(&video_upscale_json().to_string())?,
        Flow::from_json(&transcription_steps_json().to_string())?,
        Flow::from_json(&entities_check_json().to_string())?,
        Flow::from_json(&pictures_json().to_string())?,
        Flow::from_json(&video_faces_json().to_string())?,
        Flow::from_json(&picture_faces_json().to_string())?,
        Flow::from_json(&dataset_eval_json().to_string())?,
        Flow::from_json(&bench_loop_json().to_string())?,
        Flow::from_json(&loop_body_example_json().to_string())?,
        Flow::from_json(&loop_example_json().to_string())?,
        Flow::from_json(&video_analysis_json().to_string())?,
        Flow::from_json(&text_analysis_json().to_string())?,
        Flow::from_json(&sounds_json().to_string())?,
        Flow::from_json(&bodies_json().to_string())?,
        Flow::from_json(&video_bodies_json().to_string())?,
        Flow::from_json(&video_by_frames_json().to_string())?,
        Flow::from_json(&video_by_shots_json().to_string())?,
        Flow::from_json(&video_scenes_json().to_string())?,
        Flow::from_json(&video_dataset_json().to_string())?,
        Flow::from_json(&doc_qa_json().to_string())?,
        Flow::from_json(&doc_dialogue_json().to_string())?,
        Flow::from_json(&doc_eval_json().to_string())?,
        Flow::from_json(&distill_json().to_string())?,
        Flow::from_json(&image_qa_json().to_string())?,
        Flow::from_json(&ask_agent_json().to_string())?,
        Flow::from_json(&picture_detail_json().to_string())?,
        Flow::from_json(&video_follow_json().to_string())?,
        Flow::from_json(&sound_classes_json().to_string())?,
        Flow::from_json(&meaning_json().to_string())?,
        Flow::from_json(&catch_up_json().to_string())?,
        Flow::from_json(&happening_json().to_string())?,
        Flow::from_json(&heard_json().to_string())?,
        Flow::from_json(&recording_place_json().to_string())?,
        Flow::from_json(&video_subtitles_json().to_string())?,
        Flow::from_json(&video_blur_json().to_string())?,
        Flow::from_json(&split_recording_json().to_string())?,
        Flow::from_json(&video_convert_json().to_string())?,
        Flow::from_json(&video_quiet_parts_json().to_string())?,
        Flow::from_json(&video_larger_json().to_string())?,
        Flow::from_json(&video_script_json().to_string())?,
        Flow::from_json(&call_sides_json().to_string())?,
        Flow::from_json(&loudness_json().to_string())?,
    ];
    for f in crate::make::flows() {
        all.push(Flow::from_json(&f.to_string())?);
    }
    all.push(Flow::from_json(&video_spotlight_json().to_string())?);
    all.push(Flow::from_json(&cut_by_words_json().to_string())?);
    Ok(all)
}

pub fn is_builtin(id: &str) -> bool {
    id == TRANSCRIPTION
        || crate::make::FLOWS.contains(&id)
        || id == DATASET_WORK_TECH
        || id == VIDEO_FRAMES
        || id == PICTURE_FACTS
        || id == DATASET_SCREEN
        || id == VIDEO_ACTIONS
        || id == DATASET_ACTIONS
        || id == AUDIO_RESTORE
        || id == PICTURE_RESTORE
        || id == VIDEO_UPSCALE
        || id == TRANSCRIPTION_STEPS
        || id == ENTITIES_CHECK
        || id == PICTURES
        || id == VIDEO_FACES
        || id == PICTURE_FACES
        || id == DATASET_EVAL
        || id == BENCH_LOOP
        || id == LOOP_BODY_EXAMPLE
        || id == LOOP_EXAMPLE
        || id == VIDEO_ANALYSIS
        || id == TEXT_ANALYSIS
        || id == SOUNDS
        || id == BODIES
        || id == VIDEO_BODIES
        || id == PICTURE_DETAIL
        || id == VIDEO_FOLLOW
        || id == SOUND_CLASSES
        || id == MEANING
        || id == VIDEO_BY_FRAMES
        || id == VIDEO_BY_SHOTS
        || id == VIDEO_SCENES
        || id == VIDEO_DATASET
        || id == DATASET_DOC_QA
        || id == DATASET_DOC_DIALOGUE
        || id == DATASET_DOC_EVAL
        || id == DATASET_DISTILL
        || id == DATASET_IMAGE_QA
        || id == ASK_AGENT
        || id == CATCH_UP
        || id == HAPPENING
        || id == HEARD
        || id == RECORDING_PLACE
        || id == VIDEO_SUBTITLES
        || id == VIDEO_BLUR
        || id == VIDEO_SPOTLIGHT
        || id == SPLIT_RECORDING
        || id == CUT_BY_WORDS
        || id == VIDEO_CONVERT
        || id == VIDEO_QUIET_PARTS
        || id == VIDEO_LARGER
        || id == VIDEO_SCRIPT
        || id == CALL_SIDES
        || id == LOUDNESS
}

/// Who runs a built-in flow by itself (`watcher`), for the API; None: it runs when it's started.
pub fn runs_by(id: &str) -> Option<&'static str> {
    (id == TRANSCRIPTION).then_some("watcher")
}

fn number(v: &Value, k: &str) -> Value {
    v.get(k)
        .cloned()
        .filter(|x| !x.is_null())
        .unwrap_or(json!(0))
}

/// The watcher's numbers for the built-in flow, per node, from what `GET /api/watch` says (`watching`: None when the
/// watcher isn't running).
pub fn live(watching: Option<&Value>) -> Value {
    let Some(w) = watching else {
        return json!({"watching": false, "nodes": {}});
    };
    let folders = w
        .get("folders")
        .and_then(Value::as_object)
        .map_or(0, |f| f.len());
    let running = w.get("running").filter(|r| !r.is_null()).cloned();
    let by_itself = json!({"runs_by_itself": true});
    json!({
        "watching": true,
        "paused": w.get("paused").cloned().unwrap_or(json!(false)),
        "nodes": {
            "watched_folders": {"folders": folders, "settling": number(w, "settling"), "waiting": number(w, "waiting"),
                                "last_scan": w.get("last_scan").cloned().unwrap_or(Value::Null)},
            "transcribe": {"queued": number(w, "queued"), "running": running, "runs": number(w, "runs"),
                           "recent": w.get("recent").cloned().unwrap_or(json!([]))},
            "archive_store": by_itself,
            "index_extra": by_itself,
            "spelling": by_itself,
            "graph": by_itself,
            "notify": by_itself
        }
    })
}
