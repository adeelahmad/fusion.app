//! Per-source rules (ADR-060): which kinds of file a source takes in, and which flows run on what it brings.
//! A source is a watched folder (here, on a remote or on another node) and, later, a watched mailbox. Its rules
//! live in its own options, beside its filters:
//!
//! - `kinds`: the kinds of file it takes, from [`KINDS`]. Absent or empty: what it took before, the
//!   recordings the global `extensions` list names. Naming a kind that isn't a recording (`image`, `document`
//!   and so on) adds that kind's file types; naming only `audio` leaves the videos out.
//! - `flows`: `{"<flow id>": false}` keeps that flow off this source's files (`true` and absent: the flow's own
//!   default). `"transcription": false` catalogues the files without transcribing them, so the other flows
//!   (keyframes, pictures) still see them.
//!
//! Nothing here changes a default: a source without these options takes and runs what it did before.

use std::collections::BTreeMap;

use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::py::{dict, s};

/// The kinds a source may take, as resources name them.
pub const KINDS: [&str; 8] = [
    "audio", "video", "image", "document", "email", "webpage", "archive", "other",
];

/// The flow id that stands for transcription (the watcher's own run).
pub const TRANSCRIPTION: &str = "transcription";

/// Recordings with a picture, by their type (the rest of the recordings list is sound).
pub const VIDEO_EXTS: [&str; 15] = [
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "3gp", "ts", "mts", "m2ts", "wmv", "flv", "mpg",
    "mpeg", "ogv",
];
/// Sound, for a source that names `audio` while the global list is empty.
pub const AUDIO_EXTS: [&str; 16] = [
    "mp3", "m4a", "m4b", "wav", "flac", "ogg", "oga", "opus", "aac", "wma", "amr", "aif", "aiff",
    "caf", "whisper", "weba",
];
pub const IMAGE_EXTS: [&str; 15] = [
    "jpg", "jpeg", "png", "gif", "heic", "heif", "avif", "webp", "tif", "tiff", "bmp", "dng",
    "cr2", "nef", "arw",
];
pub const DOCUMENT_EXTS: [&str; 18] = [
    "pdf", "txt", "md", "rtf", "doc", "docx", "odt", "xls", "xlsx", "ods", "ppt", "pptx", "odp",
    "csv", "epub", "xps", "oxps", "vsdx",
];
pub const EMAIL_EXTS: [&str; 3] = ["eml", "msg", "mbox"];
pub const WEBPAGE_EXTS: [&str; 5] = ["html", "htm", "mhtml", "mht", "webarchive"];
pub const ARCHIVE_EXTS: [&str; 8] = ["zip", "tar", "gz", "tgz", "7z", "rar", "xz", "trilium"];

/// The recording types a look takes, lower case without the dot: the settings' `extensions`, and while nobody has
/// changed that list, the older video and camcorder types too (`wmv`, `flv`, `mpg`, `mts`...). A list somebody
/// changed is kept to the letter.
pub fn recordings(cfg: &fusion_config::Settings) -> Vec<String> {
    let set = cfg.get("extensions");
    let mut out: Vec<String> = crate::py::iter_or_empty(Some(set))
        .unwrap_or_default()
        .iter()
        .map(|e| {
            pycompat::lower(&e.to_str())
                .trim_start_matches('.')
                .to_string()
        })
        .collect();
    let nowhere = fusion_config::Paths {
        home: fusion_config::path::PurePath::new(""),
        root: fusion_config::path::PurePath::new(""),
    };
    let untouched =
        fusion_config::settings::default_of("extensions", &nowhere).is_ok_and(|d| d == *set);
    if untouched {
        for e in VIDEO_EXTS {
            if !out.iter().any(|x| x == e) {
                out.push(e.to_string());
            }
        }
    }
    out
}

/// The kinds a folder may hold that only come in when its `kinds` name them.
pub const OTHER_KINDS: [&str; 4] = ["image", "document", "email", "webpage"];

/// The file types a kind brings (none for `other`: it is what's left).
pub fn exts_of(kind: &str) -> &'static [&'static str] {
    match kind {
        "audio" => &AUDIO_EXTS,
        "video" => &VIDEO_EXTS,
        "image" => &IMAGE_EXTS,
        "document" => &DOCUMENT_EXTS,
        "email" => &EMAIL_EXTS,
        "webpage" => &WEBPAGE_EXTS,
        "archive" => &ARCHIVE_EXTS,
        _ => &[],
    }
}

/// A file's kind by its type (lower case, without the dot): a recording is `video` when its type usually has a
/// picture, else `audio`; then the tables above; then what its MIME type says.
pub fn kind_of_ext(ext: &str) -> &'static str {
    let e = pycompat::lower(ext.trim_start_matches('.'));
    for k in [
        "video", "audio", "image", "document", "email", "webpage", "archive",
    ] {
        if exts_of(k).contains(&e.as_str()) {
            return k;
        }
    }
    match crate::mime::guess_type(&format!("x.{e}"))
        .as_deref()
        .and_then(|m| m.split('/').next())
    {
        Some("audio") => "audio",
        Some("video") => "video",
        Some("image") => "image",
        Some("text") => "document",
        _ => "other",
    }
}

/// A path's type, lower case, without the dot ("" when it has none).
pub fn ext_of(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() => pycompat::lower(e),
        _ => String::new(),
    }
}

/// Whether a kind is a recording (what transcription takes).
pub fn is_recording(kind: &str) -> bool {
    matches!(kind, "audio" | "video")
}

/// One source's rules.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceRules {
    /// Empty: what the source took before (the recordings).
    pub kinds: Vec<String>,
    /// A flow id and whether it runs on this source's files (absent: the flow's own default).
    pub flows: BTreeMap<String, bool>,
}

impl SourceRules {
    /// From a source's options (unknown kinds and odd values are left out; [`clean`] refuses them on save).
    pub fn from_options(options: &Dict) -> SourceRules {
        let mut out = SourceRules::default();
        if let Some(Py::List(l) | Py::Tuple(l)) = options.get_str("kinds") {
            for k in l {
                let k = pycompat::lower(pycompat::strip(&k.to_str()));
                if KINDS.contains(&k.as_str()) && !out.kinds.contains(&k) {
                    out.kinds.push(k);
                }
            }
        }
        if let Some(Py::Dict(f)) = options.get_str("flows") {
            for (k, v) in f.iter() {
                if let Py::Bool(b) = v {
                    out.flows.insert(k.to_str(), *b);
                }
            }
        }
        out
    }

    /// From a source's options as JSON (a mailbox's, kept as JSON).
    pub fn from_json(options: &serde_json::Value) -> SourceRules {
        match pycompat::from_json(options) {
            Py::Dict(d) => SourceRules::from_options(&d),
            _ => SourceRules::default(),
        }
    }

    /// Nothing set: the source behaves as before.
    pub fn is_default(&self) -> bool {
        self.kinds.is_empty() && self.flows.is_empty()
    }

    /// Whether the source takes files of this kind.
    pub fn takes_kind(&self, kind: &str) -> bool {
        if self.kinds.is_empty() {
            return is_recording(kind);
        }
        self.kinds.iter().any(|k| k == kind)
    }

    /// Whether a file of this type is taken. `recordings` is the global `extensions` list: with no kinds named it
    /// alone decides (as before); with kinds named, a recording type it lists counts as its kind, and the other
    /// kinds bring their own types.
    pub fn takes_ext(&self, ext: &str, recordings: &[String]) -> bool {
        let e = pycompat::lower(ext.trim_start_matches('.'));
        if self.kinds.is_empty() {
            return recordings.contains(&e);
        }
        let kind = kind_of_ext(&e);
        if is_recording(kind) && !recordings.is_empty() && !recordings.contains(&e) {
            return false; // a recording type the settings leave out stays out
        }
        self.takes_kind(kind)
    }

    /// The file types a look at the source must list: the recordings' (as before) and those of the other kinds it
    /// takes.
    pub fn extensions(&self, recordings: &[String]) -> Vec<String> {
        let mut out: Vec<String> = recordings.to_vec();
        for k in &self.kinds {
            if is_recording(k) && !recordings.is_empty() {
                continue;
            }
            for e in exts_of(k) {
                if !out.iter().any(|x| x == e) {
                    out.push((*e).to_string());
                }
            }
        }
        // looked inside: Telegram's export of a chat is a document (the watcher leaves other JSON alone)
        if self.kinds.iter().any(|k| k == "other") && !out.iter().any(|x| x == "json") {
            out.push("json".into());
        }
        out
    }

    /// What the source says of a flow: `Some(false)` off here, `Some(true)` on, None its own default.
    pub fn runs(&self, flow: &str) -> Option<bool> {
        self.flows.get(flow).copied()
    }

    /// Whether the source's recordings are transcribed.
    pub fn transcribes(&self) -> bool {
        self.runs(TRANSCRIPTION) != Some(false)
    }

    /// As options (`kinds`, `flows`; absent when unset).
    pub fn to_options(&self) -> Dict {
        let mut out = Dict::new();
        if !self.kinds.is_empty() {
            out.insert(
                s("kinds"),
                Py::List(self.kinds.iter().map(|k| s(k.as_str())).collect()),
            );
        }
        if !self.flows.is_empty() {
            let mut f = Dict::new();
            for (k, v) in &self.flows {
                f.insert(s(k.as_str()), Py::Bool(*v));
            }
            out.insert(s("flows"), Py::Dict(f));
        }
        out
    }

    /// A line for lists: `audio, video; transcription off, video-frames off`.
    pub fn describe(&self) -> String {
        let kinds = if self.kinds.is_empty() {
            "recordings".to_string()
        } else {
            self.kinds.join(", ")
        };
        let flows: Vec<String> = self
            .flows
            .iter()
            .map(|(k, v)| format!("{k} {}", if *v { "on" } else { "off" }))
            .collect();
        if flows.is_empty() {
            kinds
        } else {
            format!("{kinds}; {}", flows.join(", "))
        }
    }
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

/// A source's `kinds` and `flows` options checked as they're saved (in place): kinds from [`KINDS`] (a list, or
/// text with commas), flows an object of flow ids to true or false; empty ones taken out.
pub fn clean(options: &mut Dict) -> Result<()> {
    if let Some(v) = options.get_str("kinds").cloned() {
        let given: Vec<String> = match &v {
            Py::None => Vec::new(),
            Py::Str(t) => t.split([',', ' ', '\n']).map(str::to_string).collect(),
            Py::List(l) | Py::Tuple(l) => l.iter().map(Py::to_str).collect(),
            _ => return Err(value_error("kinds: a list such as [\"audio\", \"video\"]")),
        };
        let mut kinds: Vec<String> = Vec::new();
        for k in given {
            let k = pycompat::lower(pycompat::strip(&k));
            if k.is_empty() {
                continue;
            }
            if !KINDS.contains(&k.as_str()) {
                return Err(value_error(format!(
                    "kinds: {k} isn't one (one of {})",
                    KINDS.join(", ")
                )));
            }
            if !kinds.contains(&k) {
                kinds.push(k);
            }
        }
        if kinds.is_empty() {
            options.remove_str("kinds");
        } else {
            options.insert(
                s("kinds"),
                Py::List(kinds.into_iter().map(|k| s(k.as_str())).collect()),
            );
        }
    }
    if let Some(v) = options.get_str("flows").cloned() {
        let mut flows = Dict::new();
        match v {
            Py::None => {}
            Py::Dict(d) => {
                for (k, on) in d.iter() {
                    let id = pycompat::strip(&k.to_str()).to_string();
                    if id.is_empty() {
                        return Err(value_error("flows: a flow's id"));
                    }
                    let on = match on {
                        Py::Bool(b) => *b,
                        Py::Int(_) => on.truthy(),
                        Py::Str(t) => match pycompat::lower(pycompat::strip(t)).as_str() {
                            "on" | "true" | "yes" | "1" => true,
                            "off" | "false" | "no" | "0" => false,
                            _ => {
                                return Err(value_error(format!(
                                    "flows: {id} is on or off (true or false)"
                                )));
                            }
                        },
                        Py::None => continue,
                        _ => {
                            return Err(value_error(format!(
                                "flows: {id} is on or off (true or false)"
                            )));
                        }
                    };
                    flows.insert(s(id.as_str()), Py::Bool(on));
                }
            }
            _ => {
                return Err(value_error(
                    "flows: an object such as {\"video-frames\": false}",
                ));
            }
        }
        if flows.iter().next().is_none() {
            options.remove_str("flows");
        } else {
            options.insert(s("flows"), Py::Dict(flows));
        }
    }
    Ok(())
}

/// The watched folder a file is in: the deepest whose path holds it (a local path, or `remote:path`).
pub fn folder_of<'a>(folders: &'a [Dict], path: &str) -> Option<&'a Dict> {
    let mut best: Option<(&Dict, usize)> = None;
    for f in folders {
        let root = f.get_str("path").map(Py::to_str).unwrap_or_default();
        let root = root.trim_end_matches(['/', '\\']);
        if root.is_empty() {
            continue;
        }
        let inside = path == root
            || path.starts_with(&format!("{root}/"))
            || path.starts_with(&format!("{root}\\"))
            || (root.ends_with(':') && path.starts_with(root));
        if inside && best.is_none_or(|(_, n)| root.len() > n) {
            best = Some((f, root.len()));
        }
    }
    best.map(|(f, _)| f)
}

/// A folder's rules (from its options).
pub fn rules_of(folder: &Dict) -> SourceRules {
    match folder.get_str("options") {
        Some(Py::Dict(o)) => SourceRules::from_options(o),
        _ => SourceRules::default(),
    }
}

/// What `GET /api/sources/kinds` lists: each kind and the file types it brings.
pub fn kinds_py() -> Py {
    Py::List(
        KINDS
            .iter()
            .map(|k| {
                dict([
                    ("kind", s(*k)),
                    (
                        "extensions",
                        Py::List(exts_of(k).iter().map(|e| s(*e)).collect()),
                    ),
                ])
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(v: serde_json::Value) -> Dict {
        match pycompat::from_json(&v) {
            Py::Dict(d) => d,
            _ => Dict::new(),
        }
    }

    fn recs() -> Vec<String> {
        ["mp3", "m4a", "wav", "mp4", "mov", "mkv"]
            .iter()
            .map(|e| (*e).to_string())
            .collect()
    }

    #[test]
    fn kinds_by_type() {
        assert_eq!(kind_of_ext("MP4"), "video");
        assert_eq!(kind_of_ext(".m4a"), "audio");
        assert_eq!(kind_of_ext("heic"), "image");
        assert_eq!(kind_of_ext("pdf"), "document");
        assert_eq!(kind_of_ext("eml"), "email");
        assert_eq!(kind_of_ext("zip"), "archive");
        assert_eq!(kind_of_ext("xyz123"), "other");
        assert_eq!(ext_of("/a/b.c/Talk.MP3"), "mp3");
        assert_eq!(ext_of("/a/.hidden"), "");
        assert_eq!(ext_of("noext"), "");
    }

    #[test]
    fn no_rules_take_what_they_took() {
        let r = SourceRules::from_options(&Dict::new());
        assert!(r.is_default());
        assert!(r.takes_ext("mp3", &recs()));
        assert!(r.takes_ext("mov", &recs()));
        assert!(!r.takes_ext("jpg", &recs()));
        assert!(!r.takes_ext("flac", &recs())); // not in the settings' list
        assert_eq!(r.extensions(&recs()), recs());
        assert!(r.transcribes());
        assert_eq!(r.runs("video-frames"), None);
    }

    #[test]
    fn older_video_comes_in_until_somebody_changes_the_list() {
        let nowhere = || fusion_config::path::PurePath::new("");
        let paths = fusion_config::Paths {
            home: nowhere(),
            root: nowhere(),
        };
        let mut cfg = fusion_config::Settings::defaults(&paths);
        let has = |cfg: &fusion_config::Settings, e: &str| recordings(cfg).iter().any(|x| x == e);
        assert!(
            ["wmv", "flv", "mpg", "mts", "mp3"]
                .iter()
                .all(|e| has(&cfg, e))
        );
        cfg.set("extensions", Py::List(vec![s("mp3"), s(".MP4")]));
        assert_eq!(recordings(&cfg), ["mp3", "mp4"]);
    }

    #[test]
    fn only_audio_or_only_video() {
        let audio = SourceRules::from_options(&opts(serde_json::json!({"kinds": ["audio"]})));
        assert!(audio.takes_ext("mp3", &recs()));
        assert!(!audio.takes_ext("mp4", &recs()));
        let video = SourceRules::from_options(&opts(serde_json::json!({"kinds": ["video"]})));
        assert!(video.takes_ext("MOV", &recs()));
        assert!(!video.takes_ext("wav", &recs()));
        assert!(!video.takes_ext("webm", &recs())); // the settings don't list it
    }

    #[test]
    fn other_kinds_bring_their_types() {
        let r = SourceRules::from_options(&opts(
            serde_json::json!({"kinds": ["video", "image", "bogus"]}),
        ));
        assert_eq!(r.kinds, ["video", "image"]);
        let exts = r.extensions(&recs());
        assert!(exts.contains(&"jpg".to_string()) && exts.contains(&"mp3".to_string()));
        assert!(!exts.contains(&"pdf".to_string()));
        assert!(r.takes_ext("jpg", &recs()));
        assert!(!r.takes_ext("pdf", &recs()));
    }

    #[test]
    fn flows_on_and_off() {
        let r = SourceRules::from_options(&opts(
            serde_json::json!({"flows": {"video-frames": false, "transcription": true, "x": "odd"}}),
        ));
        assert_eq!(r.runs("video-frames"), Some(false));
        assert_eq!(r.runs("x"), None);
        assert!(r.transcribes());
        let off = SourceRules::from_json(&serde_json::json!({"flows": {"transcription": false}}));
        assert!(!off.transcribes());
        assert_eq!(off.describe(), "recordings; transcription off");
    }

    #[test]
    fn saving_checks_them() -> Result<()> {
        let mut o = opts(
            serde_json::json!({"kinds": "Audio, video", "flows": {"video-frames": "off", "picture-facts": 1}}),
        );
        clean(&mut o)?;
        let r = SourceRules::from_options(&o);
        assert_eq!(r.kinds, ["audio", "video"]);
        assert_eq!(r.runs("video-frames"), Some(false));
        assert_eq!(r.runs("picture-facts"), Some(true));
        assert_eq!(Py::Dict(r.to_options()), Py::Dict(o));
        let mut empty = opts(serde_json::json!({"kinds": [], "flows": {}, "only": ["x"]}));
        clean(&mut empty)?;
        assert!(empty.get_str("kinds").is_none() && empty.get_str("flows").is_none());
        assert!(empty.get_str("only").is_some());
        assert!(clean(&mut opts(serde_json::json!({"kinds": ["films"]}))).is_err());
        assert!(clean(&mut opts(serde_json::json!({"flows": {"a": "maybe"}}))).is_err());
        assert!(clean(&mut opts(serde_json::json!({"flows": ["a"]}))).is_err());
        Ok(())
    }

    #[test]
    fn the_folder_a_file_is_in() {
        let f = |p: &str| opts(serde_json::json!({"path": p, "options": {"kinds": [p]}}));
        let folders = vec![f("/rec"), f("/rec/screen"), f("box:calls")];
        let path_of = |x: Option<&Dict>| x.and_then(|d| d.get_str("path")).map(Py::to_str);
        assert_eq!(
            path_of(folder_of(&folders, "/rec/screen/a.mp4")).as_deref(),
            Some("/rec/screen")
        );
        assert_eq!(
            path_of(folder_of(&folders, "/rec/a.mp3")).as_deref(),
            Some("/rec")
        );
        assert_eq!(path_of(folder_of(&folders, "/recordings/a.mp3")), None);
        assert_eq!(
            path_of(folder_of(&folders, "box:calls/x.m4a")).as_deref(),
            Some("box:calls")
        );
    }
}
