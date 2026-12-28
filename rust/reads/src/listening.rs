//! pytts/listening.py: a recording's listening copy, AAC audio for the player, when the original is
//! heavy to play (a video, or audio over `HEAVY_KBPS`) or one the browser can't play. Made once and
//! kept in the cache (web/media/<id>-<mtime_ns>.m4a); played even when the original isn't at hand.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db;

/// Above this (MP3's most), a recording is heavy to play: a copy is played instead.
pub const HEAVY_KBPS: f64 = 320.0;
const BITRATE: &str = "96k";
/// Clean voices (the player's Clean noise): rumble and hiss cut, the noise taken down, then speech
/// evened out (speechnorm lifts quiet half-cycles up to 25x), a limiter keeping the peaks in.
pub const CLEAN: &str = "highpass=f=80,lowpass=f=8000,afftdn=nr=18:nf=-50:tn=1,speechnorm=e=25:r=0.0001:l=1,alimiter=limit=0.95:level=false";

fn at<'a>(row: &'a Dict, k: &str) -> &'a Py {
    db::at(row, k)
}

fn num(v: &Py) -> Option<f64> {
    match v {
        Py::Int(i) => i.to_string().parse().ok(),
        Py::Float(f) => Some(*f),
        Py::Str(s) => s.trim().parse().ok(),
        Py::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

fn stamp(mtime_ns: &Py) -> String {
    if mtime_ns.truthy() {
        mtime_ns.to_str()
    } else {
        "0".into()
    }
}

/// Where a recording's copy is kept.
pub fn path_for(cache: &Path, mid: i64, mtime_ns: &Py) -> PathBuf {
    cache
        .join("web")
        .join("media")
        .join(format!("{mid}-{}.m4a", stamp(mtime_ns)))
}

/// Where a recording's clean-voices copy is kept.
pub fn clean_path_for(cache: &Path, mid: i64, mtime_ns: &Py) -> PathBuf {
    cache
        .join("web")
        .join("media")
        .join(format!("{mid}-{}.clean.m4a", stamp(mtime_ns)))
}

/// Its bit rate: what ffprobe said, else its size over its length.
pub fn kbps(row: &Dict) -> f64 {
    if at(row, "bit_rate").truthy() {
        return num(at(row, "bit_rate")).map_or(0.0, |b| b / 1000.0);
    }
    if at(row, "size").truthy()
        && at(row, "duration").truthy()
        && let (Some(size), Some(d)) = (num(at(row, "size")), num(at(row, "duration")))
        && d != 0.0
    {
        return size * 8.0 / d / 1000.0;
    }
    0.0
}

/// The browser plays the original as it is (its format).
pub fn playable(row: &Dict) -> bool {
    let ext = crate::py::str_or_empty(at(row, "ext"));
    let path = match at(row, "path") {
        Py::None => String::new(),
        p => p.to_str(),
    };
    crate::api::DIRECT.contains(&ext.as_str()) && !path.to_lowercase().ends_with(".whisper")
}

/// A video, or audio over `HEAVY_KBPS`.
pub fn heavy(row: &Dict) -> bool {
    at(row, "has_video").truthy() || kbps(row) > HEAVY_KBPS
}

/// A copy is what's played: the original is heavy, or the browser can't play it.
pub fn wanted(row: &Dict) -> bool {
    heavy(row) || !playable(row)
}

pub fn ready(cache: &Path, mid: i64, mtime_ns: &Py) -> Option<PathBuf> {
    found(path_for(cache, mid, mtime_ns))
}

pub fn clean_ready(cache: &Path, mid: i64, mtime_ns: &Py) -> Option<PathBuf> {
    found(clean_path_for(cache, mid, mtime_ns))
}

fn found(p: PathBuf) -> Option<PathBuf> {
    std::fs::metadata(&p)
        .is_ok_and(|m| m.is_file() && m.len() > 0)
        .then_some(p)
}

/// The copy, from a file or a URL (rclone serve's): ffmpeg, audio only (through the filters `af` when
/// given); written beside and moved in.
pub fn make(ffmpeg_setting: &str, src: &str, dest: &Path, af: &str) -> Result<PathBuf> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
    }
    let served = crate::vault::served(src)?;
    let mut input = served.source().to_string();
    let mut tmpdir = None;
    if src.to_lowercase().ends_with(".whisper") && !served.is_locked() {
        let t = crate::files_api::mkdtemp("pytts_w_")?;
        input = crate::audio::extract_whisper_audio(Path::new(src), &t)?
            .to_string_lossy()
            .to_string();
        tmpdir = Some(t);
    }
    let part = dest.with_extension("part.m4a");
    let out = crate::tools::need_ffmpeg(ffmpeg_setting).and_then(|ff| {
        std::process::Command::new(&ff)
            .args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(&input)
            .args(["-vn", "-ac", "1"])
            .args(if af.is_empty() {
                vec![]
            } else {
                vec!["-af", af]
            })
            .args(["-c:a", "aac", "-b:a", BITRATE, "-movflags", "+faststart"])
            .arg(&part)
            .env("PATH", crate::tools::path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::inherit())
            .output()
            .map_err(|e| fusion_config::path::os_error(&e, &ff))
    });
    if let Some(t) = tmpdir {
        let _ = std::fs::remove_dir_all(t);
    }
    let out = out?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&part);
        let err = String::from_utf8_lossy(&out.stderr);
        let chars: Vec<char> = err.chars().collect();
        let tail: String = chars[chars.len().saturating_sub(200)..].iter().collect();
        return Err(db::value_error(format!(
            "can't convert it for the browser: {tail}"
        )));
    }
    crate::vault::keep(&served, &part)?;
    std::fs::rename(&part, dest)
        .map_err(|e| fusion_config::path::os_error(&e, &part.to_string_lossy()))?;
    Ok(dest.to_path_buf())
}

static MAKING: Mutex<Option<HashSet<(i64, bool)>>> = Mutex::new(None);
/// The clean copies that couldn't be made, and why (for the player to say).
static FAILED: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);

fn mark(key: (i64, bool), on: bool) -> bool {
    let mut g = MAKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let set = g.get_or_insert_with(HashSet::new);
    if on {
        set.insert(key)
    } else {
        set.remove(&key)
    }
}

pub fn making(mid: i64, clean: bool) -> bool {
    MAKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|s| s.contains(&(mid, clean)))
}

/// Why the clean copy couldn't be made (None: not tried, or it worked); `forget` clears it.
pub fn failed(mid: i64, forget: bool) -> Option<String> {
    let mut g = FAILED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = g.get_or_insert_with(HashMap::new);
    if forget {
        map.remove(&mid)
    } else {
        map.get(&mid).cloned()
    }
}

/// Make the copy (or the clean-voices copy) in the background (the original plays meanwhile); once
/// at a time per recording.
pub fn soon(
    ffmpeg_setting: String,
    cache: &Path,
    mid: i64,
    mtime_ns: &Py,
    src: String,
    clean: bool,
) {
    if !mark((mid, clean), true) {
        return;
    }
    if clean {
        failed(mid, true);
    }
    let dest = if clean {
        clean_path_for(cache, mid, mtime_ns)
    } else {
        path_for(cache, mid, mtime_ns)
    };
    std::thread::spawn(move || {
        if let Err(e) = make(&ffmpeg_setting, &src, &dest, if clean { CLEAN } else { "" }) {
            if clean {
                FAILED
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get_or_insert_with(HashMap::new)
                    .insert(mid, e.message.clone());
            }
            crate::logs::info(&format!(
                "{} of #{mid}: {}",
                if clean {
                    "clean voices"
                } else {
                    "listening copy"
                },
                e.message
            ));
        }
        mark((mid, clean), false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pairs: &[(&str, Py)]) -> Dict {
        let mut d = Dict::new();
        for (k, v) in pairs {
            d.insert(Py::Str((*k).into()), v.clone());
        }
        d
    }

    #[test]
    fn what_gets_a_copy() {
        let wav16k = row(&[
            ("ext", Py::Str("wav".into())),
            ("path", Py::Str("/a/b.wav".into())),
            ("size", Py::Int(4_363_374.into())),
            ("duration", Py::Float(136.354)),
        ]);
        assert!(!wanted(&wav16k), "{}", kbps(&wav16k));
        let wav48k = row(&[
            ("ext", Py::Str("wav".into())),
            ("path", Py::Str("/a/b.wav".into())),
            ("bit_rate", Py::Int(1_536_000.into())),
        ]);
        assert!(heavy(&wav48k) && playable(&wav48k) && wanted(&wav48k));
        let video = row(&[
            ("ext", Py::Str("mp4".into())),
            ("path", Py::Str("/v.mp4".into())),
            ("has_video", Py::Int(1.into())),
        ]);
        assert!(wanted(&video));
        let mkv = row(&[
            ("ext", Py::Str("mkv".into())),
            ("path", Py::Str("/v.mkv".into())),
        ]);
        assert!(!playable(&mkv) && wanted(&mkv));
        let whisper = row(&[
            ("ext", Py::Str("mp3".into())),
            ("path", Py::Str("/x.WHISPER".into())),
        ]);
        assert!(!playable(&whisper));
        assert_eq!(
            path_for(Path::new("/c"), 3, &Py::None),
            PathBuf::from("/c/web/media/3-0.m4a")
        );
    }
}
