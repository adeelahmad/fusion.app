//! pipeline.py's bookkeeping beside a recording: `fingerprint`, and the two markers it guards, a
//! `.transcription.partial` (`Partial`: the finished pieces of a long file) and a
//! `.transcription.deferred` (`Resume`: the probe of a deferred file). Written as Python's
//! `json.dumps` writes them and read as its loaders read them, so either app picks up what the
//! other saved.

use std::path::Path;

use fusion_config::settings::Settings;
use fusion_reads::select::mtime_ns;
use fusion_reads::text::Seg;
use num_bigint::BigInt;
use pycompat::{Dict, Py};
use sha1::{Digest, Sha1};

/// Bump when the `.deferred` layout or what it depends on changes.
pub const MARKER_VERSION: i64 = 2;
pub const PARTIAL_VERSION: i64 = 1;

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn int(v: impl Into<BigInt>) -> Py {
    Py::Int(v.into())
}

/// What a stored probe depends on: the media and every setting that shapes the head transcript.
/// The error is the media's `stat()` failing.
pub fn fingerprint(cfg: &Settings, src: &Path) -> std::io::Result<String> {
    let st = std::fs::metadata(src)?;
    let name = cfg.get("model");
    // (`Path("")` is "."; a model that isn't a path is kept by name)
    let stat = name
        .str_value()
        .map(|n| std::fs::metadata(if n.is_empty() { "." } else { n }));
    let model = match stat {
        Some(Ok(m)) => Py::List(vec![name.clone(), int(m.len()), int(mtime_ns(&m))]),
        _ => Py::List(vec![name.clone()]),
    };
    let mut key = vec![
        int(MARKER_VERSION),
        int(st.len()),
        int(mtime_ns(&st)),
        model,
    ];
    for k in [
        "language",
        "beam_size",
        "with_context",
        "prepare",
        "classify",
        "vad",
        "vad_min_silence_ms",
        "vad_speech_pad_ms",
        "language_probe_seconds",
        "whisper_args",
        "enhance",
    ] {
        key.push(cfg.get(k).clone());
    }
    let auto = match cfg.get("enhance") {
        Py::Str(e) => pycompat::lower(pycompat::strip(e)) == "auto",
        _ => false,
    };
    if auto && *cfg.get("denoiser") != s("gtcrn") {
        key.push(cfg.get("denoiser").clone());
    }
    // (other before-transcribing options: pieces saved with others aren't carried on)
    let prep: Vec<Py> = [
        ("level", s("auto")),
        ("silence", s("auto")),
        ("denoise", s("light")),
        ("vad_threshold", Py::Float(0.5)),
    ]
    .into_iter()
    .filter(|(k, d)| cfg.get(k) != d)
    .map(|(k, _)| Py::List(vec![s(k), cfg.get(k).clone()]))
    .collect();
    if !prep.is_empty() {
        key.push(Py::List(prep));
    }
    let text = pycompat::json_dumps(&Py::List(key), true).map_err(std::io::Error::other)?;
    let digest = Sha1::digest(text.as_bytes());
    Ok(digest.iter().take(8).map(|b| format!("{b:02x}")).collect())
}

/// What's done of a long file: transcribed pieces on the original media's clock, plus the
/// decisions they were made with. Saved after every piece; a later run picks up from it.
#[derive(Debug, Clone)]
pub struct Partial {
    pub fingerprint: String,
    pub use_vad: bool,
    pub note: String,
    /// Speech check / probe results, for the catalogue.
    pub info: Dict,
    /// (t0, t1, segments) per finished piece.
    pub done: Vec<(f64, f64, Vec<Seg>)>,
}

impl PartialEq for Partial {
    fn eq(&self, o: &Partial) -> bool {
        (&self.fingerprint, self.use_vad, &self.note, &self.done)
            == (&o.fingerprint, o.use_vad, &o.note, &o.done)
            && Py::Dict(self.info.clone()) == Py::Dict(o.info.clone())
    }
}

impl Partial {
    pub fn dumps(&self) -> String {
        let done = self
            .done
            .iter()
            .map(|(a, b, segs)| Py::List(vec![Py::Float(*a), Py::Float(*b), seg_list(segs)]))
            .collect();
        let mut d = Dict::new();
        d.insert(s("version"), int(PARTIAL_VERSION));
        d.insert(s("fingerprint"), s(&self.fingerprint));
        d.insert(s("use_vad"), Py::Bool(self.use_vad));
        d.insert(s("note"), s(&self.note));
        d.insert(s("info"), Py::Dict(self.info.clone()));
        d.insert(s("done"), Py::List(done));
        dumps(&Py::Dict(d))
    }

    /// None for a file that isn't there, isn't this version's or doesn't parse.
    pub fn load(path: &Path) -> Option<Partial> {
        let mut d = read(path, PARTIAL_VERSION)?;
        let done = items(&d.remove_str("done")?)?
            .iter()
            .map(|piece| {
                let [a, b, segs] = items(piece)?.try_into().ok()?;
                Some((float(&a)?, float(&b)?, segments(&segs)?))
            })
            .collect::<Option<Vec<_>>>()?;
        let fields = take(&mut d, &["fingerprint", "use_vad", "note", "info"])?;
        let [fingerprint, use_vad, note, Py::Dict(info)] = fields else {
            return None;
        };
        Some(Partial {
            fingerprint: fingerprint.str_value()?.to_owned(),
            use_vad: use_vad.truthy(),
            note: note.to_str(),
            info,
            done,
        })
    }

    pub fn seconds(&self) -> f64 {
        self.done.iter().map(|(a, b, _)| b - a).sum()
    }
}

/// Probe of a deferred (English) file: only the tail after `split_at` is left to transcribe.
#[derive(Debug, Clone, PartialEq)]
pub struct Resume {
    pub fingerprint: String,
    /// Where the probe ended, on the original media's clock (survives prepare changes).
    pub split_at: f64,
    pub use_vad: bool,
    pub note: String,
    pub reason: String,
    /// Probe segments, times on the original media.
    pub head: Vec<Seg>,
}

impl Resume {
    pub fn dumps(&self) -> String {
        let mut d = Dict::new();
        d.insert(s("version"), int(MARKER_VERSION));
        d.insert(s("fingerprint"), s(&self.fingerprint));
        d.insert(s("split_at"), Py::Float(self.split_at));
        d.insert(s("use_vad"), Py::Bool(self.use_vad));
        d.insert(s("note"), s(&self.note));
        d.insert(s("reason"), s(&self.reason));
        d.insert(s("head"), seg_list(&self.head));
        dumps(&Py::Dict(d))
    }

    /// None for a file that isn't there, isn't this version's or doesn't parse.
    pub fn load(path: &Path) -> Option<Resume> {
        let mut d = read(path, MARKER_VERSION)?;
        let head = segments(&d.remove_str("head")?)?;
        let fields = take(
            &mut d,
            &["fingerprint", "split_at", "use_vad", "note", "reason"],
        )?;
        let [fingerprint, split_at, use_vad, note, reason] = fields;
        Some(Resume {
            fingerprint: fingerprint.str_value()?.to_owned(),
            split_at: float(&split_at)?,
            use_vad: use_vad.truthy(),
            note: note.to_str(),
            reason: reason.to_str(),
            head,
        })
    }
}

/// `json.dumps(..., ensure_ascii=False)` (it can't fail: every key is a string).
fn dumps(v: &Py) -> String {
    pycompat::json_dumps(v, false).unwrap_or_default()
}

fn seg_list(segs: &[Seg]) -> Py {
    let t = |x: Option<f64>| x.map_or(Py::None, Py::Float);
    Py::List(
        segs.iter()
            .map(|(a, b, text)| Py::List(vec![t(*a), t(*b), s(text)]))
            .collect(),
    )
}

/// The marker's dict without its version, when the version is `version`.
fn read(path: &Path, version: i64) -> Option<Dict> {
    let text = std::fs::read_to_string(path).ok()?;
    let Py::Dict(mut d) = pycompat::json_loads(&text).ok()? else {
        return None;
    };
    (d.remove_str("version")? == int(version)).then_some(d)
}

/// The dataclass's fields, in order; None when one is missing or there's another (`cls(**d)`).
fn take<const N: usize>(d: &mut Dict, names: &[&str; N]) -> Option<[Py; N]> {
    let fields: Vec<Py> = names
        .iter()
        .map(|n| d.remove_str(n))
        .collect::<Option<_>>()?;
    if !d.is_empty() {
        return None;
    }
    fields.try_into().ok()
}

fn items(v: &Py) -> Option<Vec<Py>> {
    match v {
        Py::List(x) | Py::Tuple(x) => Some(x.clone()),
        _ => None,
    }
}

/// `float(x)`.
fn float(v: &Py) -> Option<f64> {
    match v {
        Py::Float(x) => Some(*x),
        Py::Bool(b) => Some(f64::from(u8::from(*b))),
        Py::Int(i) => Some(pycompat::int_to_f64(i)),
        Py::Str(t) => pycompat::float_from_str(t).ok(),
        _ => None,
    }
}

/// `[(s, e, str(t)) for s, e, t in segs]` (times kept as they are: numbers or None).
fn segments(v: &Py) -> Option<Vec<Seg>> {
    items(v)?
        .iter()
        .map(|seg| {
            let [a, b, t] = items(seg)?.try_into().ok()?;
            let time = |x: &Py| match x {
                Py::None => Some(None),
                Py::Str(_) => None,
                n => float(n).map(Some),
            };
            Some((time(&a)?, time(&b)?, t.to_str()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` in a file called `name` (in a folder of its own, gone afterwards), read by `read`.
    fn tmp<T>(name: &str, text: &str, read: impl FnOnce(&std::path::Path) -> T) -> T {
        let dir = std::env::temp_dir().join(format!("pytts-markers-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        let out = read(&p);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn partial_round_trip() {
        let mut info = Dict::new();
        info.insert(s("speech"), Py::Float(0.75));
        let p = Partial {
            fingerprint: "0123456789abcdef".into(),
            use_vad: true,
            note: "é".into(),
            info,
            done: vec![(
                0.0,
                30.5,
                vec![
                    (Some(0.0), Some(1.5), "hi ü".into()),
                    (None, None, "x".into()),
                ],
            )],
        };
        let text = p.dumps();
        assert_eq!(
            text,
            r#"{"version": 1, "fingerprint": "0123456789abcdef", "use_vad": true, "note": "é", "info": {"speech": 0.75}, "done": [[0.0, 30.5, [[0.0, 1.5, "hi ü"], [null, null, "x"]]]]}"#
        );
        let back = tmp("a.partial", &text, Partial::load).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.seconds(), 30.5);
    }

    #[test]
    fn resume_round_trip_and_rejects() {
        let r = Resume {
            fingerprint: "f".into(),
            split_at: 150.0,
            use_vad: false,
            note: "n".into(),
            reason: "english".into(),
            head: vec![(Some(1.0), Some(2.0), "a".into())],
        };
        let text = r.dumps();
        assert_eq!(
            text,
            r#"{"version": 2, "fingerprint": "f", "split_at": 150.0, "use_vad": false, "note": "n", "reason": "english", "head": [[1.0, 2.0, "a"]]}"#
        );
        assert_eq!(tmp("a.deferred", &text, Resume::load), Some(r));
        // another version, an unknown field, a missing one
        assert!(
            tmp(
                "b.deferred",
                &text.replace("\"version\": 2", "\"version\": 1"),
                Resume::load
            )
            .is_none()
        );
        assert!(
            tmp(
                "c.deferred",
                &text.replace("\"note\"", "\"other\""),
                Resume::load
            )
            .is_none()
        );
        // an int time is read as Python keeps it (a number); `True == 1` as a version
        let ints = r#"{"version": true, "fingerprint": "f", "use_vad": 1, "note": "", "info": {}, "done": [[0, 2, [[0, 1, 5]]]]}"#;
        let p = tmp("d.partial", ints, Partial::load).unwrap();
        assert_eq!(
            p.done,
            vec![(0.0, 2.0, vec![(Some(0.0), Some(1.0), "5".into())])]
        );
        assert!(p.use_vad);
    }
}
