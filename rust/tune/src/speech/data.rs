//! The dataset: the lines the owner corrected (by hand, or with the chat's fixing tools: both are in `edits`),
//! each a clip of its recording (16 kHz mono WAV) and the words as they are now, plus some lines of the same
//! recordings left as heard, so the model learns the corrections without drifting from what it already got right.
//!
//! Split by recording, never by line (lines of one conversation share voices and words): a recording's bucket is
//! a hash of its content key, so it stays in the same split as more lines are corrected (test 15%, validation
//! 10%, train the rest). With few recordings the test split could be empty: then the recordings nearest to it move
//! in until it has enough lines, and the manifest says so.
//!
//! The layout is Hugging Face's `audiofolder`: `<dir>/<split>/metadata.jsonl` and the clips beside it, so the
//! same folder trains here or on any computer with a GPU.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::wer;
use crate::store::value_error;

/// Whisper hears 30 seconds at a time: longer lines are left out.
pub const MAX_SECONDS: f64 = 30.0;
pub const MIN_SECONDS: f64 = 0.3;
/// Kept around each line so its first and last words aren't clipped.
pub const PAD: f64 = 0.15;
/// The fewest corrected lines to train on, and to judge by.
pub const MIN_TRAIN: usize = 30;
pub const MIN_TEST: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Split {
    Train,
    Validation,
    Test,
}

impl Split {
    pub const ALL: [Split; 3] = [Split::Train, Split::Validation, Split::Test];

    pub fn name(self) -> &'static str {
        match self {
            Split::Train => "train",
            Split::Validation => "validation",
            Split::Test => "test",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The owner changed its words.
    Corrected,
    /// Left as whisper heard it, in a recording the owner corrected.
    AsHeard,
    /// Picked by the owner (from Search), its words checked and maybe changed ([`super::picked`]).
    Picked,
}

impl Kind {
    /// Lines the owner vouched for: what the model learns from and is judged by.
    pub fn checked(self) -> bool {
        matches!(self, Kind::Corrected | Kind::Picked)
    }
}

/// A line to learn from.
#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub media_id: i64,
    pub idx: i64,
    pub t0: f64,
    pub t1: f64,
    /// The words now (what the model should hear).
    pub text: String,
    /// What whisper wrote first.
    pub heard: String,
    pub kind: Kind,
    #[serde(skip)]
    pub path: String,
    #[serde(skip)]
    pub key: String,
}

/// A recording's bucket, 0-99, from its content key (else its path): the same every time.
pub fn bucket(key: &str) -> u8 {
    let h = Sha256::digest(format!("fusion-speech-split:{key}").as_bytes());
    (u64::from_le_bytes([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]]) % 100) as u8
}

pub fn split_of_bucket(b: u8) -> Split {
    match b {
        0..=14 => Split::Test,
        15..=24 => Split::Validation,
        _ => Split::Train,
    }
}

fn text(v: &Py) -> String {
    match v {
        Py::Str(s) => s.trim().to_string(),
        _ => String::new(),
    }
}

fn num(v: &Py) -> Option<f64> {
    match v {
        Py::Float(f) => Some(*f),
        Py::Int(i) => i.to_string().parse().ok(),
        _ => None,
    }
}

/// The lines: every corrected one (its words now differ from what whisper wrote first, so an undone correction
/// doesn't count), and `keep` times as many lines left as heard from the same recordings, spread through each.
pub fn lines(st: &Store, keep: f64) -> Result<Vec<Line>> {
    let rows = fusion_reads::db::all(
        st,
        "SELECT s.media_id AS media_id, s.idx AS idx, s.t0 AS t0, s.t1 AS t1, s.text AS text, \
           (SELECT e.old FROM edits e WHERE e.media_id = s.media_id AND e.idx = s.idx AND e.field = 'text' \
            ORDER BY e.id LIMIT 1) AS heard, \
           m.path AS path, COALESCE(m.content_key, '') AS key \
         FROM segments s JOIN media m ON m.id = s.media_id \
         WHERE s.media_id IN (SELECT DISTINCT media_id FROM edits WHERE field = 'text') \
         ORDER BY s.media_id, s.idx",
        &[],
    )?;
    let at = fusion_reads::db::at;
    let mut by_media: BTreeMap<i64, (Vec<Line>, Vec<Line>)> = BTreeMap::new();
    for r in &rows {
        let (Some(media_id), Some(idx)) = (
            fusion_reads::db::i(at(r, "media_id")),
            fusion_reads::db::i(at(r, "idx")),
        ) else {
            continue;
        };
        let (Some(t0), Some(t1)) = (num(at(r, "t0")), num(at(r, "t1"))) else {
            continue;
        };
        let now = text(at(r, "text"));
        if now.is_empty() {
            continue;
        }
        let path = text(at(r, "path"));
        let key = match text(at(r, "key")) {
            k if k.is_empty() => path.clone(),
            k => k,
        };
        let heard_v = at(r, "heard");
        let corrected =
            matches!(heard_v, Py::Str(_)) && wer::normalize(&text(heard_v)) != wer::normalize(&now);
        let line = Line {
            media_id,
            idx,
            t0,
            t1,
            heard: if corrected {
                text(heard_v)
            } else {
                now.clone()
            },
            text: now,
            kind: if corrected {
                Kind::Corrected
            } else {
                Kind::AsHeard
            },
            path,
            key,
        };
        let slot = by_media.entry(media_id).or_default();
        if corrected {
            slot.0.push(line);
        } else if !matches!(heard_v, Py::Str(_)) {
            slot.1.push(line);
        }
    }
    let mut out = Vec::new();
    for (_, (fixed, heard)) in by_media {
        if fixed.is_empty() {
            continue;
        }
        let want = ((fixed.len() as f64) * keep.max(0.0)).round() as usize;
        let want = want.min(heard.len());
        out.extend(fixed);
        if want > 0 {
            // spread through the recording: every n-th
            let step = heard.len() as f64 / want as f64;
            for k in 0..want {
                if let Some(l) = heard.get((k as f64 * step) as usize) {
                    out.push(l.clone());
                }
            }
        }
    }
    Ok(out)
}

/// The lines to learn from: [`lines`] and the passages the owner picked ([`super::picked`]). A line both
/// corrected and picked is there once, as picked (its words are the ones the owner checked last).
pub fn all_lines(st: &Store, home: &Path, keep: f64) -> Result<Vec<Line>> {
    let picked = super::picked::lines(st, home)?;
    let seen: std::collections::HashSet<(i64, i64)> =
        picked.iter().map(|l| (l.media_id, l.idx)).collect();
    let mut out: Vec<Line> = lines(st, keep)?
        .into_iter()
        .filter(|l| !seen.contains(&(l.media_id, l.idx)))
        .collect();
    out.extend(picked);
    Ok(out)
}

/// Each recording's split, by its bucket; recordings nearest the test bucket move in when the test split has
/// fewer than [`MIN_TEST`] corrected lines (as long as another recording is left to train on). Returns the splits
/// and how many recordings moved.
pub fn splits(lines: &[Line]) -> (HashMap<i64, Split>, usize) {
    let mut per: BTreeMap<i64, (u8, usize)> = BTreeMap::new();
    for l in lines {
        let e = per.entry(l.media_id).or_insert((bucket(&l.key), 0));
        if l.kind.checked() {
            e.1 += 1;
        }
    }
    let mut out: HashMap<i64, Split> = per
        .iter()
        .map(|(m, (b, _))| (*m, split_of_bucket(*b)))
        .collect();
    let count = |out: &HashMap<i64, Split>, s: Split| -> usize {
        per.iter()
            .filter(|(m, _)| out.get(m) == Some(&s))
            .map(|(_, (_, n))| *n)
            .sum()
    };
    let mut moved = 0;
    let mut order: Vec<(u8, i64)> = per.iter().map(|(m, (b, _))| (*b, *m)).collect();
    order.sort();
    for (_, m) in order {
        if count(&out, Split::Test) >= MIN_TEST {
            break;
        }
        let others = out.values().filter(|s| **s != Split::Test).count();
        if out.get(&m) != Some(&Split::Test) && others > 1 {
            out.insert(m, Split::Test);
            moved += 1;
        }
    }
    (out, moved)
}

/// What a [`Decode`] says when the recording isn't on this computer (a remote, a disk not plugged in).
pub const NOT_HERE: &str = "not on this computer";

/// How the clips are cut from a recording: `(path, from, to)` to 16 kHz mono samples.
pub type Decode<'a> = dyn Fn(&str, f64, f64) -> std::result::Result<Vec<f32>, String> + 'a;

/// The clip cut with ffmpeg (Fusion's own, fetched on first use, when none is installed).
pub fn ffmpeg_clip(
    setting: &str,
    path: &str,
    from: f64,
    to: f64,
) -> std::result::Result<Vec<f32>, String> {
    if !Path::new(path).is_file() {
        return Err(format!("{NOT_HERE}: {path}"));
    }
    let exe = fusion_reads::tools::need_ffmpeg(setting).map_err(|e| e.message)?;
    let out = std::process::Command::new(exe)
        .args(["-nostdin", "-hide_banner", "-v", "error", "-ss"])
        .arg(format!("{from:.3}"))
        .arg("-t")
        .arg(format!("{:.3}", (to - from).max(0.0)))
        .arg("-i")
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"])
        .output()
        .map_err(|e| format!("ffmpeg didn't run: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffmpeg couldn't cut {path}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
        .collect())
}

/// 16 kHz mono 16-bit WAV.
pub fn wav(samples: &[f32]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes());
    b.extend_from_slice(&32000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&((s * 32768.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    }
    b
}

/// Samples back from a WAV [`wav`] wrote (16-bit PCM; other WAVs are refused).
pub fn unwav(b: &[u8]) -> Option<Vec<f32>> {
    if b.len() < 44 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = u32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]) as usize;
        if id == b"data" {
            let end = (at + 8 + len).min(b.len());
            return Some(
                b[at + 8..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
                    .collect(),
            );
        }
        at += 8 + len + (len % 2);
    }
    None
}

/// What an export wrote.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Export {
    pub dir: PathBuf,
    /// `{split: {corrected, picked, as_heard, seconds}}`
    pub counts: Value,
    pub recordings: usize,
    /// Recordings moved into the test split (too few corrected lines there otherwise).
    pub moved: usize,
    /// Lines left out, by why.
    pub skipped: BTreeMap<String, usize>,
}

impl Export {
    pub fn corrected(&self, s: Split) -> usize {
        self.counts
            .get(s.name())
            .and_then(|c| c.get("corrected"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize
    }

    /// The lines the owner vouched for in a split: corrected and picked.
    pub fn checked(&self, s: Split) -> usize {
        let n = |k: &str| {
            self.counts
                .get(s.name())
                .and_then(|c| c.get(k))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize
        };
        n("corrected") + n("picked")
    }
}

/// The dataset written to `dir` (emptied first): clips and `metadata.jsonl` per split, `manifest.json` on top.
pub fn export(lines: &[Line], dir: &Path, decode: &Decode<'_>) -> Result<Export> {
    let io = |e: std::io::Error, p: &Path| fusion_config::path::os_error(&e, &p.to_string_lossy());
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| io(e, dir))?;
    }
    let (split, moved) = splits(lines);
    let mut ex = Export {
        dir: dir.to_path_buf(),
        moved,
        ..Export::default()
    };
    let mut skip = |why: &str| *ex.skipped.entry(why.to_string()).or_insert(0) += 1;
    let mut meta: BTreeMap<Split, Vec<String>> = BTreeMap::new();
    let mut counts: BTreeMap<Split, (usize, usize, usize, f64)> = BTreeMap::new();
    let mut recordings = std::collections::HashSet::new();
    for s in Split::ALL {
        let d = dir.join(s.name());
        std::fs::create_dir_all(&d).map_err(|e| io(e, &d))?;
    }
    for l in lines {
        let dur = l.t1 - l.t0;
        if dur > MAX_SECONDS {
            skip("longer than 30 s");
            continue;
        }
        if dur < MIN_SECONDS {
            skip("shorter than 0.3 s");
            continue;
        }
        let from = (l.t0 - PAD).max(0.0);
        let to = l.t1 + PAD;
        let samples = match decode(&l.path, from, to) {
            Ok(s) if s.len() >= (MIN_SECONDS * 16000.0) as usize => s,
            Ok(_) => {
                skip("no audio there");
                continue;
            }
            Err(e) if e.starts_with(NOT_HERE) => {
                skip("recording not on this computer");
                continue;
            }
            Err(e) => {
                log::warn!("speech dataset: line {} of #{}: {e}", l.idx, l.media_id);
                skip("couldn't cut the clip");
                continue;
            }
        };
        let s = split.get(&l.media_id).copied().unwrap_or(Split::Train);
        let file = format!("{}-{}.wav", l.media_id, l.idx);
        let p = dir.join(s.name()).join(&file);
        fusion_crypt::door::put(&p, wav(&samples)).map_err(|e| io(e, &p))?;
        recordings.insert(l.media_id);
        let c = counts.entry(s).or_default();
        match l.kind {
            Kind::Corrected => c.0 += 1,
            Kind::AsHeard => c.1 += 1,
            Kind::Picked => c.2 += 1,
        }
        c.3 += samples.len() as f64 / 16000.0;
        meta.entry(s).or_default().push(
            json!({
                "file_name": file,
                "text": l.text,
                "heard": l.heard,
                "kind": l.kind,
                "media_id": l.media_id,
                "idx": l.idx,
            })
            .to_string(),
        );
    }
    let mut cj = serde_json::Map::new();
    for s in Split::ALL {
        let p = dir.join(s.name()).join("metadata.jsonl");
        let mut body = meta.get(&s).map(|v| v.join("\n")).unwrap_or_default();
        if !body.is_empty() {
            body.push('\n');
        }
        fusion_crypt::door::put(&p, body).map_err(|e| io(e, &p))?;
        let (c, h, p, secs) = counts.get(&s).copied().unwrap_or_default();
        cj.insert(
            s.name().into(),
            json!({"corrected": c, "picked": p, "as_heard": h, "seconds": (secs * 10.0).round() / 10.0}),
        );
    }
    ex.counts = Value::Object(cj);
    ex.recordings = recordings.len();
    let manifest = json!({
        "format": "fusion-speech-dataset/1",
        "made": crate::store::now(),
        "counts": ex.counts,
        "recordings": ex.recordings,
        "moved_to_test": ex.moved,
        "skipped": ex.skipped,
        "layout": "audiofolder: <split>/metadata.jsonl (file_name, text) and 16 kHz mono WAV clips",
    });
    let mp = dir.join("manifest.json");
    fusion_crypt::door::put(
        &mp,
        serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
    )
    .map_err(|e| io(e, &mp))?;
    Ok(ex)
}

/// A split's lines read back: `(clip, text, heard, kind)`.
pub fn read_split(dir: &Path, s: Split) -> Result<Vec<(PathBuf, String, String, String)>> {
    let p = dir.join(s.name()).join("metadata.jsonl");
    let body = fusion_crypt::door::read_to_string(&p)
        .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))?;
    let mut out = Vec::new();
    for line in body.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value =
            serde_json::from_str(line).map_err(|e| value_error(format!("{}: {e}", p.display())))?;
        let g = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        out.push((
            dir.join(s.name()).join(g("file_name")),
            g("text"),
            g("heard"),
            g("kind"),
        ));
    }
    Ok(out)
}
