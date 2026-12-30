//! The pieces on their own: the built-in steps and flow, the flow files and their history, flows.json, ffprobe's facts.

use fusion_config::Result;
use fusion_flow::{Flow, Lanes};
use serde_json::{Map, Value, json};

use super::{dir, fail, os};
use crate::builtin;
use crate::files::FlowFiles;
use crate::settings;

#[test]
fn the_built_in_steps_and_the_pipeline_flow() -> Result<()> {
    let cat = crate::catalog().map_err(|p| fail(format!("{p:?}")))?;
    let kinds = cat.kinds();
    let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
    assert_eq!(
        kinds,
        [
            "agent.run",
            "asr.compare",
            "asr.parakeet",
            "asr.sensevoice",
            "asr.whisper",
            "audio.align",
            "audio.channels",
            "audio.cut",
            "audio.decode",
            "audio.denoise",
            "audio.features",
            "audio.level",
            "audio.loudness",
            "audio.measure",
            "audio.print",
            "audio.restore",
            "audio.restore_file",
            "audio.silence",
            "audio.speech_check",
            "audio.vad",
            "bench.improve",
            "bench.judge",
            "bench.run",
            "bench.simulate",
            "budget.check",
            "budget.estimate",
            "budget.state",
            "control.by_kind",
            "control.if",
            "control.merge",
            "control.pick",
            "control.switch",
            "data.actions",
            "data.answers",
            "data.dialogue",
            "data.distill",
            "data.export.jsonl",
            "data.filter",
            "data.frames",
            "data.ga",
            "data.image_qa",
            "data.judge",
            "data.labels",
            "data.mask",
            "data.pairs.llm",
            "data.questions",
            "data.review",
            "data.select",
            "data.split",
            "data.tag",
            "data.topics",
            "data.version",
            "data.window",
            "decide.choice",
            "decide.score",
            "decide.yes_no",
            "eval.compare",
            "eval.questions",
            "eval.set",
            "exec.cli",
            "export.boxes",
            "export.file",
            "export.video_dataset",
            "face.index",
            "face.search",
            "face.tag",
            "faces.match",
            "files.inspect",
            "flow.approve",
            "flow.call",
            "flow.for_each",
            "flow.input",
            "flow.output",
            "flow.repeat",
            "flow.sleep",
            "flow.states",
            "flow.wait_event",
            "frames.dedupe",
            "frames.like",
            "frames.pdf",
            "frames.video",
            "function.invoke",
            "graph.build",
            "hook.wait",
            "http.request",
            "image.aesthetic",
            "image.background",
            "image.boxes",
            "image.caption",
            "image.classify",
            "image.codes",
            "image.colors",
            "image.corners",
            "image.cutout",
            "image.decode",
            "image.describe",
            "image.detect",
            "image.embed",
            "image.face_boxes",
            "image.face_mesh",
            "image.faces",
            "image.find",
            "image.flatten",
            "image.gaze",
            "image.hands",
            "image.look",
            "image.masks",
            "image.meta",
            "image.moderate",
            "image.ocr",
            "image.phash",
            "image.pose",
            "image.pose3d",
            "image.resize",
            "image.restore_faces",
            "image.segments",
            "image.touch",
            "image.upscale",
            "image.watermark",
            "image.whole_body",
            "index.extra",
            "index.spelling",
            "lang.detect",
            "llm.ask",
            "llm.judge",
            "llm.map",
            "llm.prompt",
            "llm.reduce",
            "make.clip",
            "make.image",
            "make.music",
            "make.speech",
            "make.text",
            "make.translate",
            "math.expr",
            "media.ask",
            "media.cut",
            "media.embed",
            "media.parts",
            "media.split",
            "meta.fs",
            "meta.get",
            "meta.place",
            "meta.probe",
            "meta.put",
            "meta.sidecar",
            "meta.update",
            "objects.follow",
            "objects.track",
            "out.archive_store",
            "out.notify",
            "people.catch_up",
            "people.look",
            "people.papers",
            "people.sound",
            "pipeline.transcribe",
            "search.content",
            "search.everything",
            "search.face",
            "search.graph",
            "search.images",
            "search.scenes",
            "search.sounds",
            "search.tags",
            "see.happening",
            "shots.classify",
            "shots.clips",
            "shots.describe",
            "shots.embed",
            "shots.filter",
            "shots.frames",
            "shots.motion",
            "sound.classify",
            "sound.embed",
            "source.watched_folders",
            "tag.add",
            "tag.remove",
            "text.chunk",
            "text.clean",
            "text.clean.llm",
            "text.dates",
            "text.embed",
            "text.entities",
            "text.facts",
            "text.keywords",
            "text.links",
            "text.names",
            "text.pii",
            "text.proofread",
            "text.redact",
            "text.secrets",
            "text.sentiment",
            "text.speak",
            "text.summarise",
            "transcript.speakers",
            "video.actions",
            "video.add_subtitles",
            "video.clip",
            "video.cues",
            "video.cuts",
            "video.frames",
            "video.keyframes",
            "video.motion",
            "video.redact",
            "video.scenes",
            "video.segments",
            "video.spotlight",
            "video.subtitles",
            "video.summary",
            "video.transcode",
            "video.upscale",
            "voice.index",
            "voice.prints",
            "voice.search",
        ]
    );
    let flows = builtin::flows().map_err(|p| fail(format!("{p:?}")))?;
    assert_eq!(flows.len(), 60);
    // what's happening, what's heard and where (ADR-222): by themselves on new files
    for id in [builtin::HAPPENING, builtin::HEARD, builtin::RECORDING_PLACE] {
        let f = flows.iter().find(|f| f.id == id);
        let f = f.ok_or_else(|| fail(format!("no {id} flow")))?;
        assert!(builtin::is_builtin(id) && builtin::RESERVED.contains(&id));
        assert!(
            f.triggers.iter().any(|t| t.is_live()),
            "{id} runs by itself"
        );
        f.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    }
    // sounds (ADR-088): by itself on each new recording and video, decode then CLAP
    let snd = &flows[21];
    assert_eq!(snd.id.as_str(), builtin::SOUNDS);
    assert!(builtin::is_builtin(&snd.id) && builtin::RESERVED.contains(&builtin::SOUNDS));
    assert!(snd.triggers.iter().any(|t| t.is_live()));
    let plan = snd.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    assert_eq!(
        plan.entries().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        ["decode"]
    );
    // bodies, gaze and cut-outs (ADR-088): by hand, on pictures and on a video's keyframes
    for (i, id, entries, nodes) in [
        (22, builtin::BODIES, vec!["gaze", "objects", "pose"], 4),
        (23, builtin::VIDEO_BODIES, vec!["keyframes"], 5),
        // MediaPipe's models (ADR-135)
        (34, builtin::PICTURE_DETAIL, vec!["decode"], 7),
        (35, builtin::VIDEO_FOLLOW, vec!["frames"], 3),
        (36, builtin::SOUND_CLASSES, vec!["decode"], 2),
        // one search over everything (ADR-136)
        (
            37,
            builtin::MEANING,
            vec!["keyframes", "picture", "sound"],
            6,
        ),
        // what a recording's page makes from it (ADR-166)
        (42, builtin::VIDEO_SUBTITLES, vec!["subtitles"], 1),
        (43, builtin::VIDEO_BLUR, vec!["blur"], 1),
        (44, builtin::SPLIT_RECORDING, vec!["where"], 2),
        (45, builtin::VIDEO_CONVERT, vec!["convert"], 1),
        (46, builtin::VIDEO_QUIET_PARTS, vec!["came_with", "cues"], 2),
        (47, builtin::VIDEO_LARGER, vec!["larger"], 1),
        (48, builtin::VIDEO_SCRIPT, vec!["match"], 2),
        (49, builtin::CALL_SIDES, vec!["sides"], 1),
        (50, builtin::LOUDNESS, vec!["loud"], 1),
        // the Make page's (ADR-167)
        (51, "make-text", vec!["asked"], 2),
        (52, "make-episode", vec!["asked"], 3),
        (53, "make-speech", vec!["asked"], 2),
        (54, "make-translation", vec!["asked"], 2),
        (55, "make-picture", vec!["asked"], 2),
        (56, "make-clip", vec!["asked"], 2),
        (57, "make-music", vec!["asked"], 2),
        // the thing pressed on (ADR-179)
        (58, builtin::VIDEO_SPOTLIGHT, vec!["spotlight"], 1),
        // a recording cut by its words (ADR-192)
        (59, builtin::CUT_BY_WORDS, vec!["cut"], 1),
    ] {
        let f = &flows[i];
        assert_eq!(f.id, id);
        assert!(builtin::is_builtin(id) && builtin::RESERVED.contains(&id));
        assert!(f.triggers.iter().all(|t| !t.is_live()), "{id} runs by hand");
        let plan = f.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
        let mut got: Vec<&str> = plan.entries().map(|n| n.id.as_str()).collect();
        got.sort();
        assert_eq!(got, entries, "{id}");
        assert_eq!(plan.nodes.len(), nodes, "{id}");
    }
    // the benchmark loop (ADR-083): by hand, four bench nodes in a chain, the run scored as `good`
    let bl = &flows[16];
    assert_eq!(bl.id.as_str(), builtin::BENCH_LOOP);
    assert!(builtin::is_builtin(&bl.id) && builtin::RESERVED.contains(&builtin::BENCH_LOOP));
    assert_eq!(bl.nodes.len(), 5);
    // the small nodes together (ADR-087): by hand only, every node compiles, video from its three starts and text
    // from the tidy step
    for (i, id, entries, nodes) in [
        (
            19,
            builtin::VIDEO_ANALYSIS,
            vec!["cuts", "keyframes", "motion"],
            8,
        ),
        (20, builtin::TEXT_ANALYSIS, vec!["clean"], 5),
        // datasets from documents, topics and pictures (ADR-090): by hand, every node compiles
        (28, builtin::DATASET_DOC_QA, vec!["clean"], 13),
        (29, builtin::DATASET_DOC_DIALOGUE, vec!["clean"], 8),
        (30, builtin::DATASET_DOC_EVAL, vec!["clean"], 8),
        (31, builtin::DATASET_DISTILL, vec!["distill"], 6),
        (32, builtin::DATASET_IMAGE_QA, vec!["qa"], 5),
    ] {
        let f = &flows[i];
        assert_eq!(f.id, id);
        assert!(builtin::is_builtin(id) && builtin::RESERVED.contains(&id));
        assert!(f.triggers.iter().all(|t| !t.is_live()), "{id} runs by hand");
        let plan = f.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
        let mut got: Vec<&str> = plan.entries().map(|n| n.id.as_str()).collect();
        got.sort();
        assert_eq!(got, entries, "{id}");
        assert_eq!(plan.nodes.len(), nodes, "{id}");
    }
    // every new picture looked at by itself: a live trigger, only pictures; the steps with no model and the sidecar
    // and OCR start it, the models read the viewable frame
    let pics = &flows[12];
    assert_eq!(
        (pics.id.as_str(), pics.version, pics.enabled),
        (builtin::PICTURES, 4, true)
    );
    // v2: the text read off a picture is indexed by meaning once OCR is done; v3: and looked at as a document;
    // v4: the dates in it (ADR-222)
    assert!(
        pics.nodes
            .iter()
            .any(|n| n.id == "meaning" && n.step == "text.embed")
    );
    assert!(
        pics.edges
            .iter()
            .any(|e| e.from.node == "ocr" && e.to.node == "meaning" && e.to.port == "after"),
        "meaning waits for OCR"
    );
    assert!(
        pics.nodes.iter().any(|n| n.step == "people.papers"),
        "a photo of a passport is offered as a document"
    );
    assert!(builtin::is_builtin(&pics.id) && builtin::RESERVED.contains(&builtin::PICTURES));
    assert!(builtin::runs_by(&pics.id).is_none());
    assert!(pics.triggers.iter().any(|t| t.is_live()));
    assert!(
        pics.triggers.iter().any(|t| !t.is_live()),
        "runs by hand too"
    );
    let picplan = pics.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let mut picentries: Vec<&str> = picplan.entries().map(|n| n.id.as_str()).collect();
    picentries.sort();
    assert_eq!(picentries, ["decode", "meta", "ocr", "sidecar"]);
    for (node, step) in [
        ("embed", "image.embed"),
        ("objects", "image.detect"),
        ("caption", "image.describe"),
        ("moderate", "image.moderate"),
    ] {
        assert!(
            pics.edges
                .iter()
                .any(|e| e.to.node == node && e.from.node == "decode"),
            "{node} reads the frame"
        );
        assert!(
            pics.nodes.iter().any(|n| n.id == node && n.step == step),
            "{node}"
        );
    }
    assert!(
        !pics
            .nodes
            .iter()
            .any(|n| n.step.starts_with("image.faces") || n.step.starts_with("face")),
        "faces are their own flow"
    );
    // faces in videos and pictures: run by themselves (and by hand), faces fed by the keyframes for a video; the
    // engine lets the picture node take a video (its picture input is optional) only through the keyframes
    for (i, id, entry, live) in [
        (
            13,
            builtin::VIDEO_FACES,
            "keyframes",
            ["media.added", "resource.added"].as_slice(),
        ),
        (
            14,
            builtin::PICTURE_FACES,
            "faces",
            ["resource.added"].as_slice(),
        ),
    ] {
        let f = &flows[i];
        assert_eq!(f.id, id);
        assert!(builtin::is_builtin(id) && builtin::RESERVED.contains(&id));
        assert!(builtin::FACE_FLOWS.contains(&id));
        let named: Vec<String> = f
            .triggers
            .iter()
            .filter(|t| t.is_live())
            .map(|t| t.to_string())
            .collect();
        assert_eq!(named, live, "{id}");
        let plan = f.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
        let entries: Vec<&str> = plan.entries().map(|n| n.id.as_str()).collect();
        assert_eq!(entries, [entry], "{id}");
        assert!(plan.node("who").is_some(), "{id}");
    }
    // off until recognition is on: the face flows don't run by themselves; the others always may
    let home = dir("faces-gate")?;
    assert!(!builtin::runs_by_itself(&home.0, builtin::VIDEO_FACES));
    assert!(builtin::runs_by_itself(&home.0, builtin::VIDEO_FRAMES));
    crate::faces::save(&home.0, &serde_json::json!({"recognize": true})).map_err(fail)?;
    assert!(builtin::runs_by_itself(&home.0, builtin::VIDEO_FACES));
    assert!(builtin::runs_by_itself(&home.0, builtin::PICTURE_FACES));
    // restoring and upscaling (ADR-059): by hand only, each compiles; faces follow the upscaled picture, the
    // upscaler takes a video's keyframes
    for (i, id, entry) in [
        (7, builtin::AUDIO_RESTORE, "restore"),
        (8, builtin::PICTURE_RESTORE, "upscale"),
        (9, builtin::VIDEO_UPSCALE, "keyframes"),
    ] {
        let f = &flows[i];
        assert_eq!(f.id, id);
        assert!(builtin::is_builtin(id) && builtin::RESERVED.contains(&id));
        assert!(f.triggers.iter().all(|t| !t.is_live()));
        let plan = f.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
        let entries: Vec<&str> = plan.entries().map(|n| n.id.as_str()).collect();
        assert_eq!(entries, [entry], "{id}");
    }
    // transcription step by step (ADR-061): by hand, from decode, whisper on the GPU lane after the VAD, the speech
    // branch gated by the if/else on music
    let ts = &flows[10];
    assert_eq!(ts.id, builtin::TRANSCRIPTION_STEPS);
    assert!(
        builtin::is_builtin(&ts.id) && builtin::RESERVED.contains(&builtin::TRANSCRIPTION_STEPS)
    );
    assert!(ts.triggers.iter().all(|t| !t.is_live()));
    let tplan = ts.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let tentries: Vec<&str> = tplan.entries().map(|n| n.id.as_str()).collect();
    assert_eq!(tentries, ["decode"]);
    assert_eq!(
        tplan.node("whisper").map(|n| n.lane.clone()),
        Some("gpu".to_string())
    );
    // whisper sent elsewhere (ADR-134) waits for that machine, not for this one's GPU; a node that says nothing of
    // where it runs keeps the memo key it had
    let mut away = ts.clone();
    for n in away.nodes.iter_mut().filter(|n| n.id == "whisper") {
        n.params = json!({"run_on": "pool:gpu"});
    }
    let aplan = away.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let w = aplan.node("whisper");
    assert_eq!(w.map(|n| n.lane.as_str()), Some("remote:pool:gpu"));
    assert_eq!(w.and_then(|n| n.step.memory_mb(&n.params)), None);
    for (at, pool) in [
        ("spread", None),
        ("spread:pool:gpu", Some("gpu".to_string())),
    ] {
        let params = json!({"run_on": at});
        assert_eq!(
            crate::away::whereabouts(&params),
            crate::away::Where::Spread(pool)
        );
        assert_eq!(crate::away::lane(&params).as_deref(), Some("remote:spread"));
    }
    let here = tplan.node("whisper");
    assert_eq!(here.map(|n| n.params["run_on"].clone()), Some(json!("")));
    assert!(here.is_some_and(|n| n.memo_params.get("run_on").is_none()));
    assert_eq!(tplan.node("denoise").map(|n| n.go.len()), Some(1));
    assert_eq!(tplan.nodes.len(), 14);
    // entities judged, the doubtful ones to an agent: by hand, from the entities' prompt, the agent gated by the if
    let ec = &flows[11];
    assert_eq!(ec.id, builtin::ENTITIES_CHECK);
    assert!(builtin::is_builtin(&ec.id) && builtin::RESERVED.contains(&builtin::ENTITIES_CHECK));
    assert!(ec.triggers.iter().all(|t| !t.is_live()));
    let eplan = ec.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let eentries: Vec<&str> = eplan.entries().map(|n| n.id.as_str()).collect();
    assert_eq!(eentries, ["entities"]);
    assert_eq!(
        eplan.node("agent").map(|n| n.lane.clone()),
        Some("remote:llm:main".to_string())
    );
    assert_eq!(eplan.nodes.len(), 5);
    // Ask an AI agent: by hand, one agent node with an objective and the default tools, on the model's lane
    let aa = &flows[33];
    assert_eq!(aa.id, builtin::ASK_AGENT);
    assert!(builtin::is_builtin(&aa.id) && builtin::RESERVED.contains(&builtin::ASK_AGENT));
    assert!(aa.triggers.iter().all(|t| !t.is_live()));
    let aplan = aa.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    assert_eq!(aplan.nodes.len(), 1);
    assert_eq!(
        aplan.node("agent").map(|n| n.lane.clone()),
        Some("remote:llm:main".to_string())
    );
    let an = &aa.nodes[0];
    assert!(an.params["tools"].is_null(), "the node's default tools");
    assert!(
        an.params["objective"]
            .as_str()
            .is_some_and(|o| !o.is_empty())
    );
    // the loop examples: by hand only; the body ends in a Loop result, and the example's loops both run it
    let (lb, le) = (&flows[17], &flows[18]);
    assert_eq!(
        (lb.id.as_str(), le.id.as_str()),
        (builtin::LOOP_BODY_EXAMPLE, builtin::LOOP_EXAMPLE)
    );
    for f in [lb, le] {
        assert!(builtin::is_builtin(&f.id) && builtin::RESERVED.contains(&f.id.as_str()));
        assert!(f.triggers.iter().all(|t| !t.is_live()));
        f.compile(&cat)
            .map_err(|p| fail(format!("{}: {p:?}", f.id)))?;
    }
    assert!(
        le.nodes
            .iter()
            .filter(|n| n.step == "flow.repeat" || n.step == "flow.for_each")
            .all(|n| n.params["flow"] == json!(builtin::LOOP_BODY_EXAMPLE))
    );
    // actions on screen: by hand only (a model call a pair), on the model's lane, after the frames' text is read
    let va = &flows[5];
    assert_eq!((va.id.as_str(), va.version), (builtin::VIDEO_ACTIONS, 1));
    assert!(builtin::is_builtin(&va.id) && builtin::RESERVED.contains(&builtin::VIDEO_ACTIONS));
    assert!(va.triggers.iter().all(|t| !t.is_live()));
    let da = &flows[6];
    assert_eq!(da.id, builtin::DATASET_ACTIONS);
    assert!(builtin::is_builtin(&da.id) && da.triggers.iter().all(|t| !t.is_live()));
    let daplan = da.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    assert!(daplan.node("review").is_some_and(|n| n.gate()));
    let aplan = va.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    assert_eq!(
        aplan.node("actions").map(|n| n.lane.clone()),
        Some("remote:llm:main".to_string())
    );
    // video frames: each new video's keyframes as it is catalogued (a live trigger), only videos, on the cpu lane; then
    // the text on them (v2: image.ocr after the keyframes) and what each shows, for picture search (v4: image.embed)
    let vf = &flows[2];
    assert_eq!(
        (vf.id.as_str(), vf.version, vf.enabled),
        (builtin::VIDEO_FRAMES, 6, true)
    );
    assert!(
        vf.edges
            .iter()
            .any(|e| e.from.node == "keyframes" && e.to.node == "embed" && e.to.port == "frames"),
        "CLIP reads the keyframes"
    );
    // v5: every picture node reads the keyframes by itself; the faces found are restored; only small frames upscaled
    for node in [
        "ocr", "embed", "phash", "scenes", "objects", "caption", "faces", "restore", "upscale",
    ] {
        assert!(
            vf.edges
                .iter()
                .any(|e| e.from.node == "keyframes" && e.to.node == node && e.to.port == "frames"),
            "{node} reads the keyframes"
        );
    }
    assert!(
        vf.edges.iter().any(|e| e.from.node == "faces"
            && e.from.port == "detections"
            && e.to.node == "restore")
    );
    let up = vf
        .nodes
        .iter()
        .find(|n| n.id == "upscale")
        .map(|n| n.params.clone());
    assert_eq!(
        up.as_ref().and_then(|p| p["only_below"].as_u64()),
        Some(u64::from(builtin::VIDEO_UPSCALE_BELOW))
    );
    // finding faces runs always; naming them (faces.match) stays in video-faces, opt-in
    assert!(!vf.nodes.iter().any(|n| n.step == "faces.match"));
    assert!(builtin::is_builtin(&vf.id) && builtin::runs_by(&vf.id).is_none());
    assert!(builtin::RESERVED.contains(&builtin::VIDEO_FRAMES));
    assert!(vf.triggers.iter().any(|t| t.is_live()));
    let vplan = vf.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let ventries: Vec<&str> = vplan.entries().map(|n| n.id.as_str()).collect();
    assert_eq!(ventries, ["keyframes"]);
    // (v3: then the text read kept for search by meaning, ADR-075)
    assert_eq!(
        vplan.node("meaning").map(|n| n.spec().kind.clone()),
        Some("text.embed".to_string())
    );
    assert_eq!(
        vplan.node("keyframes").map(|n| n.lane.clone()),
        Some("cpu".to_string())
    );
    // the pictures' flow: run by hand, over pictures; the place follows EXIF, the rest the frames
    let pf = &flows[3];
    assert_eq!(pf.id, builtin::PICTURE_FACTS);
    assert!(builtin::is_builtin(&pf.id) && builtin::runs_by(&pf.id).is_none());
    assert!(pf.triggers.iter().all(|t| !t.is_live()));
    let pplan = pf.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let mut pentries: Vec<&str> = pplan.entries().map(|n| n.id.as_str()).collect();
    pentries.sort();
    assert_eq!(pentries, ["decode", "meta"]);
    assert!(pplan.node("place").is_some_and(|n| !n.memo()));
    // the first dataset's flow: read only, run by hand, every node's lane as its step says
    let ds = &flows[1];
    assert_eq!(
        (ds.id.as_str(), ds.version),
        (builtin::DATASET_WORK_TECH, 1)
    );
    assert!(builtin::is_builtin(&ds.id) && builtin::runs_by(&ds.id).is_none());
    assert!(ds.triggers.iter().all(|t| !t.is_live()));
    let dplan = ds.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let dentries: Vec<&str> = dplan.entries().map(|n| n.id.as_str()).collect();
    assert_eq!(dentries, ["own_voice"]);
    let lane = |id: &str| dplan.node(id).map(|n| n.lane.clone()).unwrap_or_default();
    assert_eq!(
        (
            lane("own_voice"),
            lane("pairs"),
            lane("judge"),
            lane("jsonl")
        ),
        (
            "cpu".to_string(),
            "remote:llm:main".to_string(),
            "remote:llm:main".to_string(),
            "io".to_string()
        )
    );
    let memo = |id: &str| dplan.node(id).is_some_and(|n| n.memo());
    assert!(memo("pairs") && memo("judge") && memo("work_tech") && memo("filter"));
    assert!(
        !memo("own_voice")
            && !memo("mask")
            && !memo("split")
            && !memo("review")
            && !memo("freeze")
            && !memo("jsonl")
    );
    assert!(dplan.node("review").is_some_and(|n| n.gate()));
    let f = &flows[0];
    assert_eq!(
        (f.id.as_str(), f.version, f.enabled),
        ("transcription", 1, true)
    );
    // shown, never run by the engine by itself: its one trigger is by hand
    assert!(f.triggers.iter().all(|t| !t.is_live()));
    let plan = f.compile(&cat).map_err(|p| fail(format!("{p:?}")))?;
    let entries: Vec<&str> = plan.entries().map(|n| n.id.as_str()).collect();
    assert_eq!(entries, ["watched_folders"]);
    let transcribe = plan
        .node("transcribe")
        .ok_or_else(|| fail("no transcribe"))?;
    assert_eq!(transcribe.lane, "remote:watcher");
    assert!(
        !transcribe.memo(),
        "the batch isn't memoized: the watcher decides"
    );
    // what runs after the batch takes the recording itself as well as the batch's word
    let store = plan
        .node("archive_store")
        .ok_or_else(|| fail("no archive_store"))?;
    assert!(
        store
            .inputs
            .iter()
            .any(|i| i.port.name == "resource" && i.bound)
    );
    assert_eq!(builtin::runs_by("transcription"), Some("watcher"));
    assert!(builtin::RESERVED.contains(&"runs"));
    // the numbers the watcher gives, per node
    let live = builtin::live(Some(
        &json!({"queued": 3, "running": null, "runs": 2, "folders": {"/a": 4, "/b": 1}}),
    ));
    assert_eq!(live["nodes"]["transcribe"]["queued"], json!(3));
    assert_eq!(live["nodes"]["watched_folders"]["folders"], json!(2));
    assert_eq!(live["nodes"]["graph"]["runs_by_itself"], json!(true));
    assert_eq!(builtin::live(None)["watching"], json!(false));
    Ok(())
}

fn flow(id: &str, title: &str) -> Result<Flow> {
    Flow::from_json(
        &json!({"format": 1, "id": id, "title": title, "triggers": ["manual"],
                "nodes": [{"id": "p", "step": "meta.probe"}]})
        .to_string(),
    )
    .map_err(|p| fail(format!("{p:?}")))
}

#[test]
fn flow_files_keep_every_version() -> Result<()> {
    let d = dir("files")?;
    let files = FlowFiles::for_home(&d.0);
    assert!(files.list().is_empty());
    assert!(files.read("a").is_none());
    let v1 = files.save(&flow("a", "First")?).map_err(fail)?;
    assert_eq!(v1.version, 1);
    // unchanged: not saved again
    assert_eq!(files.save(&flow("a", "First")?).map_err(fail)?.version, 1);
    assert!(files.history("a").is_empty());
    let v2 = files.save(&flow("a", "Second")?).map_err(fail)?;
    assert_eq!(v2.version, 2);
    let history = files.history("a");
    assert_eq!(history.len(), 1);
    assert_eq!(
        (history[0].version, history[0].title.as_str()),
        (1, "First")
    );
    let old = files
        .version("a", 1)
        .ok_or_else(|| fail("no v1"))?
        .map_err(|p| fail(format!("{p:?}")))?;
    assert_eq!(old.title, "First");
    // nothing temporary left; the file is the flow's own JSON
    let names: Vec<String> = std::fs::read_dir(&files.dir)
        .map_err(os)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let mut names = names;
    names.sort();
    assert_eq!(names, [".history", "a.json"]);
    let text = std::fs::read_to_string(files.path("a")).map_err(os)?;
    assert!(Flow::from_json(&text).is_ok_and(|f| f.version == 2));
    // a file named for another flow, and one that doesn't read: listed with their problems
    std::fs::write(files.dir.join("b.json"), flow("c", "C")?.to_json()).map_err(os)?;
    std::fs::write(files.dir.join("d.json"), "{not json").map_err(os)?;
    let listed = files.list();
    let ids: Vec<(&str, bool)> = listed
        .iter()
        .map(|l| (l.id.as_str(), l.flow.is_ok()))
        .collect();
    assert_eq!(ids, [("a", true), ("b", false), ("d", false)]);
    // deleting keeps it in the history
    assert!(files.remove("a").map_err(fail)?);
    assert!(!files.remove("a").map_err(fail)?);
    assert!(files.read("a").is_none());
    let versions: Vec<u32> = files.history("a").iter().map(|v| v.version).collect();
    assert_eq!(versions, [2, 1]);
    // made again after a delete: numbered past its history
    assert_eq!(files.save(&flow("a", "Third")?).map_err(fail)?.version, 3);
    Ok(())
}

#[test]
fn flows_json_and_its_defaults() -> Result<()> {
    let d = dir("settings")?;
    let s = settings::load(&d.0);
    assert!(s.enabled);
    assert_eq!(s.classes.remote.get("watcher"), Some(&64));
    assert_eq!((s.classes.gpu, s.classes.io, s.keep_done_days), (1, 8, 7.0));
    // the engine's limits: four runs at once, three tries again after the jobs' waits, 5000 steps a file
    assert_eq!(
        (
            s.max_parallel_runs,
            s.max_retries,
            s.retry_waits_s.clone(),
            s.max_steps
        ),
        (4, 3, vec![60, 300, 1800], 5000)
    );
    let l = s.limits();
    assert_eq!(
        l.policy(&fusion_flow::RetryPolicy::default()),
        fusion_flow::RetryPolicy::default()
    );
    // what it says over the defaults; a lane of its own beside the watcher's
    std::fs::write(
        d.0.join("flows.json"),
        r#"{"enabled": false, "classes": {"cpu": 2, "remote": {"comfyui:main": 2}}, "mine": "kept"}"#,
    )
    .map_err(os)?;
    let s = settings::load(&d.0);
    assert!(!s.enabled);
    assert_eq!(s.classes.cpu, Some(2));
    assert_eq!(s.classes.remote.get("watcher"), Some(&64));
    assert_eq!(s.classes.remote.get("comfyui:main"), Some(&2));
    let mut changes = Map::new();
    changes.insert("enabled".into(), Value::Null);
    changes.insert("gpu_with_whisper".into(), json!(true));
    let s = settings::save(&d.0, &changes).map_err(fail)?;
    assert!(s.enabled && s.gpu_with_whisper);
    let text = std::fs::read_to_string(d.0.join("flows.json")).map_err(os)?;
    assert!(text.contains("\"mine\": \"kept\""), "{text}");
    let mut bad = Map::new();
    bad.insert("keep_done_days".into(), json!(-1));
    assert!(settings::save(&d.0, &bad).is_err());
    bad.insert("keep_done_days".into(), json!("soon"));
    assert!(settings::save(&d.0, &bad).is_err());
    let mut bad = Map::new();
    bad.insert("retry_waits_s".into(), json!([]));
    assert!(settings::save(&d.0, &bad).is_err());
    bad.insert("retry_waits_s".into(), json!([30, 120]));
    bad.insert("max_retries".into(), json!(5));
    bad.insert("max_parallel_runs".into(), json!(1));
    let s = settings::save(&d.0, &bad).map_err(fail)?;
    assert_eq!(
        s.limits()
            .policy(&fusion_flow::RetryPolicy::default())
            .waits_s,
        vec![30, 120, 120, 120, 120]
    );
    assert_eq!(s.limits().max_parallel_runs, 1);
    // unreadable: the defaults
    std::fs::write(d.0.join("flows.json"), "[1]").map_err(os)?;
    assert_eq!(settings::load(&d.0).classes, {
        let mut l = Lanes::default();
        l.remote.insert("watcher".into(), 64);
        l
    });
    assert_eq!(
        settings::made_store(&d.0, &fusion_config::Env::default()).root,
        d.0.join("made")
    );
    Ok(())
}

#[test]
fn what_ffprobe_says_as_facts() {
    let doc = json!({
        "format": {"format_name": "mov,mp4", "duration": "12.5", "bit_rate": "800000",
                   "tags": {"creation_time": "2024-05-20T10:00:00Z", "Title": "Lahore"}},
        "streams": [
            {"codec_type": "video", "codec_name": "mjpeg", "disposition": {"attached_pic": 1}},
            {"codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080, "avg_frame_rate": "30000/1001",
             "side_data_list": [{"rotation": -90}], "tags": {"language": "und"}},
            {"codec_type": "audio", "codec_name": "aac", "sample_rate": "48000", "channels": 2}
        ]
    });
    let f = crate::meta::probe_facts(&doc);
    assert_eq!(f["duration"], json!(12.5));
    assert_eq!(f["bit_rate"], json!(800000));
    assert_eq!(
        (
            f["codec"].clone(),
            f["sample_rate"].clone(),
            f["channels"].clone()
        ),
        (json!("aac"), json!(48000), json!(2))
    );
    assert_eq!(
        (
            f["video_codec"].clone(),
            f["width"].clone(),
            f["height"].clone()
        ),
        (json!("h264"), json!(1920), json!(1080))
    );
    assert_eq!(f["fps"], json!(29.97));
    assert_eq!(f["rotation"], json!(-90));
    assert_eq!(
        (f["has_audio"].clone(), f["has_video"].clone()),
        (json!(true), json!(true))
    );
    assert_eq!(f["created"], json!("2024-05-20T10:00:00Z"));
    assert_eq!(f["title"], json!("Lahore"));
    assert_eq!(f["tags"]["language"], json!("und"));
    // a cover alone isn't a picture; nothing known: nothing said
    let song = json!({"streams": [{"codec_type": "audio", "codec_name": "mp3"},
                                  {"codec_type": "video", "codec_name": "png", "disposition": {"attached_pic": 1}}]});
    let f = crate::meta::probe_facts(&song);
    assert_eq!(
        (f["has_video"].clone(), f.get("width")),
        (json!(false), None)
    );
    assert_eq!(
        crate::meta::probe_facts(&json!({}))["has_audio"],
        json!(false)
    );
}
