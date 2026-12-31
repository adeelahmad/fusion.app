//! What each feature takes on this computer, and turning one off (ADR-213): Storage's list, as a phone shows its apps.
//!
//! Every file Fusion keeps belongs to one feature here, and is one of three kinds:
//! - **downloads**: models, fetched again the next time the feature needs them;
//! - **made**: indexes and small copies, made again from what the person has;
//! - **kept**: the person's own things, and what can't be had again. Never deleted from here: the feature's page is
//!   where that's done.
//!
//! A feature that's off is in `<home>/features-off.json` (`{"off": ["music"]}`). Its steps are skipped, its downloads
//! refused, the requests that make something with it are answered with why, and what it does by itself waits. What it
//! made stays. Faces and the clipboard had a switch of their own before (`faces.json`, `clips.json`): it's the same
//! switch, asked and set by the app.

use std::collections::BTreeSet;

use super::*;
use fusion_catalogue::Store;

pub const OFF_FILE: &str = "features-off.json";

/// How a feature is turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// It can't be: it's where things are kept, not something that works.
    None,
    /// Here ([`OFF_FILE`]).
    Here,
    /// It has a setting of its own, which the app reads and writes.
    Own,
}

/// How what a feature made is taken away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Undo {
    /// Its files deleted.
    Files,
    /// The search index's rows, in a database that's open.
    Index,
    /// The mirror and the streaming cache, which rclone may be reading.
    Fetched,
    /// Only files nobody has used for an hour: something may be working on the others.
    Idle,
}

pub struct Feature {
    pub id: &'static str,
    pub name: &'static str,
    /// What it does, in a line.
    pub about: &'static str,
    /// The names it has under What you use (`uses.json`): when it was last used.
    pub uses: &'static [&'static str],
    /// Where the person's own things of it are managed.
    pub page: Option<&'static str>,
    pub switch: Switch,
    /// What stops while it's off, and what doesn't.
    pub off: &'static str,
    /// What deleting what it made means.
    pub lost: &'static str,
    /// Flow steps it is (`*` at the end: any that start so).
    pub steps: &'static [&'static str],
    /// Requests that make something with it: a method and how the address starts.
    pub routes: &'static [&'static str],
    downloads: &'static [&'static str],
    made: &'static [&'static str],
    kept: &'static [&'static str],
    undo: Undo,
}

impl Feature {
    /// Whether it has models that are downloaded.
    pub fn fetches(&self) -> bool {
        !self.downloads.is_empty()
    }

    /// Whether it has something it can make again.
    pub fn makes(&self) -> bool {
        !self.made.is_empty()
    }
}

const NOTHING: Feature = Feature {
    id: "",
    name: "",
    about: "",
    uses: &[],
    page: None,
    switch: Switch::None,
    off: "",
    lost: "",
    steps: &[],
    routes: &[],
    downloads: &[],
    made: &[],
    kept: &[],
    undo: Undo::Files,
};

/// Where a file no feature has a place for goes.
const REST: &str = "system";

/// Every feature. A file is the first one's whose place it's in. A place is how an address below the home starts (the
/// cache is `cache/`, wherever it is), with `*` for any letters.
pub const FEATURES: &[Feature] = &[
    Feature {
        id: "recordings",
        name: "Recordings",
        about: "Turns speech into text, and tells who is speaking",
        uses: &[
            "recordings",
            "recording",
            "player",
            "watch",
            "transcribe-rest",
            "reprocess",
            "voices",
            "parakeet",
            "whisper-remote",
            "mood",
        ],
        page: Some("/search"),
        switch: Switch::Here,
        off: "New recordings wait in the queue and aren't transcribed. What's being transcribed now is finished. You can still read, search and play the ones you have.",
        steps: &[
            "asr.whisper",
            "asr.parakeet",
            "asr.sensevoice",
            "voice.index",
        ],
        routes: &["POST /api/reprocess", "POST /api/files/transcribe-rest"],
        downloads: &[
            "cache/models/",
            "cache/hf/",
            "cache/inavamos/",
            "cache/models--csukuangfj--sherpa-onnx-nemo-parakeet*",
            "models/sensevoice/",
            "models/silero*",
            "models/wespeaker*",
            "models/gtcrn*",
        ],
        kept: &[
            "inbox/",
            "recordings/",
            "capture/",
            "in/",
            "cache/tracks/",
            "whisper.cpp/models/",
        ],
        ..NOTHING
    },
    Feature {
        id: "email",
        name: "Email",
        about: "Your mailboxes, kept here to read and search",
        uses: &[
            "email-app",
            "inbox",
            "mail-accounts",
            "important-email",
            "email-documents",
            "old-mail",
        ],
        page: Some("/inbox"),
        switch: Switch::Here,
        off: "Fusion stops looking for new email, and what you send waits too. New email stays in your mailbox and comes in when you turn this on again. The email you have stays.",
        kept: &["mail/"],
        ..NOTHING
    },
    Feature {
        id: "photos",
        name: "Photos",
        about: "Small copies, so your photos open quickly",
        uses: &["gallery", "photos"],
        page: Some("/photos"),
        lost: "Your photos aren't touched. Fusion makes the small copies again as you look, so Photos is slower at first.",
        made: &["cache/gallery/"],
        kept: &["imports/photos*", "imports/google*", "imports/apple*"],
        ..NOTHING
    },
    Feature {
        id: "files",
        name: "Files and notes",
        about: "What you added to Fusion, wrote in it or brought from other apps",
        uses: &[
            "files",
            "my-notes",
            "library",
            "notes-import",
            "send",
            "capture",
            "archives",
        ],
        page: Some("/files"),
        kept: &[
            "added/", "data/", "imports/", "vault/", "notes/", "pages/", "files/", "sent/",
            "send/", "trash/",
        ],
        ..NOTHING
    },
    Feature {
        id: "faces",
        name: "Faces",
        about: "Finds people in photos and videos",
        uses: &["faces", "face-find", "face-tag"],
        page: Some("/faces"),
        switch: Switch::Own,
        off: "New photos and videos aren't looked at for faces. The faces you named stay.",
        downloads: &[
            "models/face_detection_yunet*",
            "models/face_recognition_sface*",
        ],
        ..NOTHING
    },
    Feature {
        id: "pictures",
        name: "Objects and captions",
        about: "Says what's in a picture, and flags sensitive ones",
        uses: &["pictures", "objects", "captions", "moderate"],
        page: Some("/resources"),
        switch: Switch::Here,
        off: "New pictures get no labels or captions, and none are flagged. The ones you have stay.",
        steps: &[
            "image.caption",
            "image.detect",
            "image.find",
            "image.moderate",
            "image.classify",
            "shots.describe",
        ],
        downloads: &[
            "models/owlv2*",
            "models/florence-2*",
            "models/object_detection_yolox*",
            "models/vit-base-nsfw*",
            "models/efficientnet*",
            "models/efficientdet*",
            "models/rfdetr*",
            "models/mobilenet*",
            "cache/blip/",
        ],
        ..NOTHING
    },
    Feature {
        id: "picture-search",
        name: "Finding pictures",
        about: "Finds pictures and moments in videos by what they show",
        uses: &["picture-search", "scenes"],
        page: Some("/scenes"),
        switch: Switch::Here,
        off: "New pictures and videos aren't found by what they show. The ones already read still are.",
        steps: &["image.embed", "shots.embed"],
        downloads: &["models/clip-*"],
        ..NOTHING
    },
    Feature {
        id: "ocr",
        name: "Text in pictures",
        about: "Reads the words in photos, scans and screenshots",
        uses: &["ocr"],
        page: Some("/resources"),
        switch: Switch::Here,
        off: "Words in new pictures and scans aren't read, so search doesn't find them.",
        steps: &["image.ocr", "doc.ocr"],
        downloads: &["models/ocr/", "models/ocrs/", "models/ocr-scripts/"],
        ..NOTHING
    },
    Feature {
        id: "layout",
        name: "Page layout",
        about: "Finds the tables, columns and form fields in documents",
        uses: &["page-layout"],
        switch: Switch::Here,
        off: "New documents are read as plain text, without their tables and fields.",
        steps: &[
            "doc.layout",
            "doc.tables",
            "doc.fields",
            "doc.reading_order",
        ],
        downloads: &["models/docling/"],
        ..NOTHING
    },
    Feature {
        id: "enlarge",
        name: "Restore and enlarge",
        about: "Makes pictures and videos larger and sharper",
        uses: &["copy-larger"],
        switch: Switch::Here,
        off: "Pictures and videos can't be made larger or restored.",
        steps: &["image.upscale", "image.restore_faces", "video.upscale"],
        downloads: &[
            "models/real_esrgan*",
            "models/gfpgan*",
            "models/codeformer*",
        ],
        ..NOTHING
    },
    Feature {
        id: "bodies",
        name: "Cut-outs, hands and poses",
        about: "Cuts things out of pictures, and follows hands and bodies",
        uses: &["cut-outs", "pose", "mediapipe", "live"],
        switch: Switch::Here,
        off: "Nothing new is cut out, and hands, poses and gaze aren't read.",
        steps: &[
            "image.pose*",
            "image.gaze",
            "image.hands",
            "image.face_mesh",
            "image.whole_body",
            "image.touch",
            "image.cutout",
            "image.segments",
            "image.masks",
            "image.background",
            "objects.follow",
        ],
        routes: &["POST /api/pictures/cutout"],
        downloads: &[
            "models/vitpose*",
            "models/mobileone*",
            "models/slimsam*",
            "models/gesture*",
            "models/face_landmarker*",
            "models/blaze_face*",
            "models/pose_landmarker*",
            "models/selfie*",
            "models/hair_segmenter*",
            "models/deeplab*",
            "models/interactive_segmentation*",
            "models/edgetam*",
        ],
        ..NOTHING
    },
    Feature {
        id: "sounds",
        name: "Sounds",
        about: "Finds applause, rain, music and other sounds in recordings",
        uses: &["sound-search"],
        switch: Switch::Here,
        off: "New recordings aren't found by their sounds. The ones already read still are.",
        steps: &["sound.embed", "sound.classify"],
        downloads: &["models/clap-*", "models/yamnet*"],
        ..NOTHING
    },
    Feature {
        id: "meaning",
        name: "Search by meaning",
        about: "Finds things by what you mean, not only by their words",
        uses: &["search-everything", "text-meaning", "ask-meaning"],
        page: Some("/settings/search"),
        switch: Switch::Here,
        off: "New things are found by their words only, and Chats finds less. The index you have stays until you delete it.",
        lost: "Search finds words only until the index is built again. While this is on, Fusion reads your files and recordings again by itself, which can take hours for a large library. For pictures, videos and sounds, run the workflow Search everything by meaning again.",
        steps: &["text.embed", "media.embed"],
        routes: &["POST /api/ask/meaning/"],
        downloads: &["models/fastembed/"],
        made: &["lancedb/vectors.db*"],
        kept: &["lancedb/"],
        undo: Undo::Index,
    },
    Feature {
        id: "ai",
        name: "Fusion's own AI",
        about: "The model on this computer that answers in Chats and writes summaries",
        uses: &["gemma-4"],
        page: Some("/settings/models"),
        switch: Switch::Here,
        off: "Chats, the assistant and summaries can't use the model on this computer. One you connect under AI models still works.",
        steps: &["media.ask"],
        downloads: &[
            "cache/chat/",
            "cache/models--onnx-community--gemma*",
            "cache/models--google--gemma*",
        ],
        ..NOTHING
    },
    Feature {
        id: "facts",
        name: "Facts and questions",
        about: "Pulls facts, questions and answers out of what you have",
        uses: &["facts", "build-qa"],
        switch: Switch::Here,
        off: "No new facts or questions are found. The ones you have stay.",
        steps: &["text.facts"],
        routes: &["POST /api/facts/"],
        downloads: &["cache/qa/"],
        ..NOTHING
    },
    Feature {
        id: "writing",
        name: "Proofread, summarise and decide",
        about: "Small models that check writing and answer yes or no",
        uses: &["writing", "decide", "check", "sentiment"],
        page: Some("/check"),
        switch: Switch::Here,
        off: "Proofreading, short summaries and Check don't work, in the app or in workflows.",
        steps: &["text.proofread", "text.summarise", "decide.*"],
        routes: &["POST /api/write", "POST /api/decide", "POST /api/tone"],
        downloads: &[
            "models/bert_classifier*",
            "models/average_word*",
            "models/laya*",
            "models/gliner*",
            "models/proofread*",
            "models/summarization*",
        ],
        ..NOTHING
    },
    Feature {
        id: "speak",
        name: "Reading aloud",
        about: "Voices that read your files, briefings and podcasts",
        uses: &[
            "read-aloud",
            "make-speech",
            "made-words",
            "podcast",
            "my-voice",
        ],
        page: Some("/settings/speech"),
        switch: Switch::Here,
        off: "Fusion's own voices don't read anything aloud. What's already made still plays.",
        steps: &["text.speak", "make.speech"],
        downloads: &[
            "cache/models--csukuangfj--kokoro*",
            "cache/models--litert-community--*",
            "cache/models--Zyphra--*",
            "cache/mecab-ipadic/",
        ],
        ..NOTHING
    },
    Feature {
        id: "music",
        name: "Music from words",
        about: "Makes music from a description",
        uses: &["make-music"],
        page: Some("/make"),
        switch: Switch::Here,
        off: "Fusion can't make new music. What's already made still plays.",
        steps: &["make.music"],
        downloads: &["models/music-*"],
        ..NOTHING
    },
    Feature {
        id: "made",
        name: "Things Fusion made",
        about: "Pages, frames, clips, exports and everything else made from your files",
        uses: &[
            "make",
            "export",
            "video-nodes",
            "share",
            "make-video",
            "make-picture",
        ],
        page: Some("/storage/places"),
        kept: &["derived/", "made/", "shared/", "exports/"],
        ..NOTHING
    },
    Feature {
        id: "teach",
        name: "Datasets and teaching",
        about: "Your datasets, and the models you taught",
        uses: &[
            "datasets",
            "teach",
            "your-models",
            "fine-tune",
            "learning",
            "benchmarks",
            "evals",
        ],
        page: Some("/datasets"),
        kept: &["datasets/", "tune/", "evals/", "refine/"],
        ..NOTHING
    },
    Feature {
        id: "feeds",
        name: "Websites and podcasts",
        about: "New episodes and pages from what you follow",
        uses: &["feeds"],
        page: Some("/feeds"),
        switch: Switch::Here,
        off: "Fusion stops looking for new episodes and pages. What it brought in stays.",
        routes: &["POST /api/feeds/check"],
        kept: &["feeds/"],
        ..NOTHING
    },
    Feature {
        id: "clipboard",
        name: "Clipboard history",
        about: "What you copied, to find and paste again",
        uses: &["clipboard"],
        page: Some("/clipboard"),
        switch: Switch::Own,
        off: "What you copy isn't kept. The history you have stays until you delete it.",
        kept: &["clips/"],
        ..NOTHING
    },
    Feature {
        id: "functions",
        name: "Plugins and functions",
        about: "Code that you, or a plugin, added to workflows",
        uses: &[
            "plugins",
            "functions",
            "python",
            "marketplace",
            "function-layers",
        ],
        page: Some("/settings/plugins"),
        kept: &["plugins/", "functions/", "python/", "node-builds/"],
        ..NOTHING
    },
    Feature {
        id: "stores",
        name: "Fetched from your stores",
        about: "Copies of files that live in Google Drive, S3 and other places",
        page: Some("/storage/places"),
        lost: "The files stay where they live. Fusion fetches each one again when you open it.",
        made: &["remote_cache/", "vfs-cache/"],
        undo: Undo::Fetched,
        ..NOTHING
    },
    Feature {
        id: "copies",
        name: "Copies before updates",
        about: "Your databases as they were, to go back to if an update goes wrong",
        uses: &["before-updates", "backups"],
        page: Some("/system/backups"),
        kept: &["before-updates/"],
        ..NOTHING
    },
    Feature {
        id: "library",
        name: "Your library",
        about: "Transcripts, names, tags and everything else Fusion knows",
        page: Some("/system/backups"),
        kept: &["*.db", "*.db-wal", "*.db-shm"],
        ..NOTHING
    },
    Feature {
        id: "working",
        name: "Working copies",
        about: "Web pages, backups and other things Fusion is in the middle of",
        lost: "Nothing of yours is in them. Fusion makes or fetches them again when it needs them.",
        made: &[
            "cache/web/",
            "cache/offsite/",
            "cache/backup/try/",
            "cache/backup/repositories/",
        ],
        kept: &[
            "cache/backup/",
            "cache/flows/",
            "cache/python-run/",
            "archive-staging/",
        ],
        undo: Undo::Idle,
        ..NOTHING
    },
    Feature {
        id: REST,
        name: "Fusion itself",
        about: "Settings, programs Fusion fetched, and logs",
        ..NOTHING
    },
];

pub fn feature(id: &str) -> Option<&'static Feature> {
    FEATURES.iter().find(|f| f.id == id)
}

/// `at` starts as `pattern` says, with `*` for any letters. A pattern with no folder in it is one name in the home.
fn fits(pattern: &str, at: &str) -> bool {
    match pattern.split_once('*') {
        None => at.starts_with(pattern),
        Some(("", end)) => !at.contains('/') && at.ends_with(end),
        Some((start, _)) => at.starts_with(start),
    }
}

/// A file's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Downloads = 0,
    Made = 1,
    Kept = 2,
}

/// Whose a file is, by its address below the home, and of which kind.
pub fn owner(at: &str) -> (&'static str, Kind) {
    for f in FEATURES {
        for (places, kind) in [
            (f.downloads, Kind::Downloads),
            (f.made, Kind::Made),
            (f.kept, Kind::Kept),
        ] {
            if places.iter().any(|p| fits(p, at)) {
                return (f.id, kind);
            }
        }
    }
    (REST, Kind::Kept)
}

// --------------------------------------------------------------------------- the sizes

/// Folders the namespaces of one Fusion share, by a link: theirs all the same.
const SHARED: [&str; 3] = ["models", "whisper.cpp", "python"];

/// Every folder there is to look in, with what its files' addresses start with.
fn places(c: &ST::Ctx) -> Vec<(PathBuf, String)> {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut all = vec![(c.home.to_path_buf(), String::new())];
    let mut counted = vec![real(c.home)];
    let cache = whole::cache_dir(c);
    let mut more = vec![(cache, "cache")];
    more.extend(SHARED.iter().map(|d| (c.home.join(d), *d)));
    more.extend(parts(c).into_iter().map(|p| {
        let to = match p.name {
            "mirror" => "remote_cache",
            "stream" => "vfs-cache",
            other => other,
        };
        (p.dir, to)
    }));
    for (dir, to) in more {
        let at = real(&dir);
        // (a link is looked through here: the walk of the home doesn't follow it)
        if counted.iter().any(|x| at.starts_with(x)) {
            continue;
        }
        counted.push(at.clone());
        all.push((at, format!("{to}/")));
    }
    all
}

/// Each of Fusion's files, with its address.
fn each(c: &ST::Ctx, mut see: impl FnMut(&str, &File)) {
    for (dir, to) in places(c) {
        for f in files(&dir) {
            let Ok(rel) = f.path.strip_prefix(&dir) else {
                continue;
            };
            let rel = rel.to_string_lossy();
            let rel = if cfg!(windows) {
                rel.replace('\\', "/")
            } else {
                rel.into_owned()
            };
            see(&format!("{to}{rel}"), &f);
        }
    }
}

/// Bytes by feature: downloads, made, kept.
pub type Sized3 = HashMap<&'static str, [u64; 3]>;

type Known = Option<(Instant, PathBuf, Sized3)>;
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(|| Mutex::new(None));
const AGAIN: Duration = Duration::from_secs(60);

pub(super) fn forget() {
    if let Ok(mut g) = KNOWN.lock() {
        *g = None;
    }
}

/// What every feature takes.
pub fn taken(c: &ST::Ctx) -> Sized3 {
    if let Ok(g) = KNOWN.lock()
        && let Some((at, home, v)) = g.as_ref()
        && home == c.home
        && at.elapsed() < AGAIN
    {
        return v.clone();
    }
    let mut out: Sized3 = FEATURES.iter().map(|f| (f.id, [0; 3])).collect();
    each(c, |at, f| {
        let (id, kind) = owner(at);
        if let Some(n) = out.entry(id).or_default().get_mut(kind as usize) {
            *n += f.size;
        }
    });
    if let Ok(mut g) = KNOWN.lock() {
        *g = Some((Instant::now(), c.home.to_path_buf(), out.clone()));
    }
    out
}

/// How large the disk Fusion's home is on is, and how much of it is free.
pub fn disk(home: &Path) -> Option<(u64, u64)> {
    Some((ST::disk_total(home)?, ST::disk_free(home)?))
}

// --------------------------------------------------------------------------- removing

/// What removing came to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Gone {
    pub files: u64,
    pub bytes: u64,
    /// Files that couldn't be deleted (open, on Windows), and their bytes.
    pub left: u64,
}

fn delete(c: &ST::Ctx, id: &str, kind: Kind, idle: Option<Duration>) -> Gone {
    let mut going = Vec::new();
    each(c, |at, f| {
        if owner(at) == (id, kind) {
            going.push((f.path.clone(), f.size, f.used));
        }
    });
    let now = SystemTime::now();
    let mut gone = Gone::default();
    for (path, size, used) in going {
        if idle.is_some_and(|i| now.duration_since(used).is_ok_and(|a| a < i)) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            gone.files += 1;
            gone.bytes += size;
            // (a folder with nothing left in it goes too, and the ones it was alone in)
            for d in path.ancestors().skip(1).take(6) {
                if d == c.home || std::fs::remove_dir(d).is_err() {
                    break;
                }
            }
        } else {
            gone.left += 1;
        }
    }
    gone
}

fn known(id: &str) -> Result<&'static Feature> {
    feature(id).ok_or_else(|| PyError::new("KeyError", format!("There's no feature called {id}.")))
}

/// A feature's downloads deleted: they're fetched again when it needs them.
pub fn remove_downloads(c: &ST::Ctx, id: &str) -> Result<Gone> {
    let f = known(id)?;
    if f.downloads.is_empty() {
        return Err(value_error(format!("{} has no downloads.", f.name)));
    }
    let gone = delete(c, f.id, Kind::Downloads, None);
    super::forget();
    Ok(gone)
}

/// What a feature made deleted: it's made again from what the person has.
pub fn remove_made(c: &ST::Ctx, st: &Store, id: &str) -> Result<Gone> {
    let f = known(id)?;
    if f.made.is_empty() {
        return Err(value_error(format!(
            "What {} keeps is yours, so it can't be deleted here. Open its page to choose what to delete.",
            f.name
        )));
    }
    let gone = match f.undo {
        Undo::Files => delete(c, f.id, Kind::Made, None),
        Undo::Idle => delete(c, f.id, Kind::Made, Some(whole::AGAIN_AGE)),
        Undo::Fetched => {
            ST::stop_serving();
            delete(c, f.id, Kind::Made, None)
        }
        Undo::Index => {
            let had = taken(c).get(f.id).map_or(0, |b| b[1]);
            let rows = crate::rag_texts::remove_all(st, c.home)?;
            forget();
            let has = taken(c).get(f.id).map_or(0, |b| b[1]);
            Gone {
                files: rows as u64,
                bytes: had.saturating_sub(has),
                left: 0,
            }
        }
    };
    super::forget();
    Ok(gone)
}

// --------------------------------------------------------------------------- on and off

type Offs = Option<(Instant, PathBuf, BTreeSet<String>)>;
static OFF: LazyLock<Mutex<Offs>> = LazyLock::new(|| Mutex::new(None));
/// How long what the file says is taken as read (another Fusion, or the command line, may change it).
const READ: Duration = Duration::from_secs(2);

/// The features that are off here.
pub fn off(home: &Path) -> BTreeSet<String> {
    let mut g = OFF
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, h, v)) = g.as_ref()
        && h == home
        && at.elapsed() < READ
    {
        return v.clone();
    }
    let v = read_off(home);
    *g = Some((Instant::now(), home.to_path_buf(), v.clone()));
    v
}

fn read_off(home: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(home.join(OFF_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("off").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        // (a name from a newer Fusion turns nothing off here)
        .filter(|id| feature(id).is_some_and(|f| f.switch == Switch::Here))
        .map(str::to_string)
        .collect()
}

pub fn is_off(home: &Path, id: &str) -> bool {
    off(home).contains(id)
}

/// Turns a feature on or off. The ones with a switch of their own are the app's to set.
pub fn turn(home: &Path, id: &str, on: bool) -> Result<()> {
    let f = known(id)?;
    if f.switch != Switch::Here {
        return Err(value_error(format!("{} can't be turned off.", f.name)));
    }
    let mut g = OFF
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut v = read_off(home);
    if on {
        v.remove(id);
    } else {
        v.insert(id.to_string());
    }
    std::fs::create_dir_all(home).map_err(|e| os_error(&e, home))?;
    let path = home.join(OFF_FILE);
    let part = home.join(format!(".{OFF_FILE}.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&json!({"off": v})).unwrap_or_default();
    if let Err(e) = std::fs::write(&part, text + "\n").and_then(|()| std::fs::rename(&part, &path))
    {
        let _ = std::fs::remove_file(&part);
        return Err(os_error(&e, &path));
    }
    *g = Some((Instant::now(), home.to_path_buf(), v));
    Ok(())
}

/// What's said to someone who asks for something that's off.
pub fn said(f: &Feature) -> String {
    format!(
        "{} is off. Turn it on in Settings › Storage › {}.",
        f.name, f.name
    )
}

fn first_off(home: &Path, whose: impl Fn(&Feature) -> bool) -> Option<String> {
    let off = off(home);
    if off.is_empty() {
        return None;
    }
    FEATURES
        .iter()
        .find(|f| off.contains(f.id) && whose(f))
        .map(said)
}

/// Why a flow's step doesn't run: the feature it is, is off.
pub fn step_off(home: &Path, step: &str) -> Option<String> {
    first_off(home, |f| {
        f.steps.iter().any(|s| match s.strip_suffix('*') {
            Some(start) => step.starts_with(start),
            None => *s == step,
        })
    })
}

/// Why a request isn't answered: it makes something with a feature that's off.
pub fn request_off(home: &Path, method: &str, path: &str) -> Option<String> {
    first_off(home, |f| {
        f.routes.iter().any(|r| {
            r.split_once(' ')
                .is_some_and(|(m, start)| m == method && path.starts_with(start))
        })
    })
}

/// Why a file isn't downloaded: it's for a feature that's off. `cache`: where the cache is.
pub fn download_off(home: &Path, cache: &Path, to: &Path) -> Option<String> {
    if off(home).is_empty() {
        return None;
    }
    let at = match (to.strip_prefix(cache), to.strip_prefix(home)) {
        (Ok(rel), _) => format!("cache/{}", rel.to_string_lossy()),
        (_, Ok(rel)) => rel.to_string_lossy().into_owned(),
        _ => return None,
    };
    let (id, kind) = owner(&at.replace('\\', "/"));
    (kind == Kind::Downloads)
        .then(|| first_off(home, |f| f.id == id))
        .flatten()
}
