//! A finished recording's tracks, for its page: which there are, one track as a file of its own (made when it's asked
//! for, kept beside others for a while), and which microphone each line was said into.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::source::Kind;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Track {
    /// Its number in the file.
    pub index: usize,
    /// `camera`, `microphone`, `sound`, `screen`, `window`; `mix` for everything heard together.
    pub kind: String,
    pub name: String,
    pub picture: bool,
}

/// The tracks of a file the recorder (or the phone's) made; empty for any other file.
pub fn of(ffmpeg: &str, file: &Path) -> Vec<Track> {
    let said = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
        .unwrap_or_default();
    read(&said)
}

/// `Stream #0:1[0x2](und): Audio: aac …` and, under it, `handler_name    : microphone: RODE`.
fn read(said: &str) -> Vec<Track> {
    let mut out: Vec<Track> = Vec::new();
    let mut now: Option<(usize, bool)> = None;
    for l in said.lines() {
        let l = l.trim();
        if let Some(rest) = l.strip_prefix("Stream #0:") {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            now = digits
                .parse()
                .ok()
                .filter(|_| l.contains("Video:") || l.contains("Audio:"))
                .map(|i| (i, l.contains("Video:")));
        } else if let (Some((index, picture)), Some((k, v))) = (now, l.split_once(':'))
            && k.trim() == "handler_name"
            && let Some((kind, name)) = v.trim().split_once(": ")
            && (kind == "mix" || Kind::parse(kind).is_some_and(|k| k.is_picture() == picture))
        {
            out.push(Track {
                index,
                kind: kind.into(),
                name: name.into(),
                picture,
            });
        }
    }
    if out.len() < 2 {
        return Vec::new(); // (one track is the file itself)
    }
    out
}

fn own_file(t: &Track, folder: &Path) -> PathBuf {
    folder.join(format!(
        "{}.{}",
        t.index,
        if t.picture { "mp4" } else { "m4a" }
    ))
}

/// The track's own file, when it has been made.
pub fn ready(t: &Track, folder: &Path) -> Option<PathBuf> {
    Some(own_file(t, folder)).filter(|p| p.is_file())
}

/// Track `t` as a file of its own, in `folder`; made once.
pub fn alone(ffmpeg: &str, file: &Path, t: &Track, folder: &Path) -> Result<PathBuf, String> {
    let ext = if t.picture { "mp4" } else { "m4a" };
    let out = own_file(t, folder);
    if out.is_file() {
        return Ok(out);
    }
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let part = folder.join(format!(".{}-{}.{ext}", t.index, std::process::id()));
    let made = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(file)
        .args(["-map", &format!("0:{}", t.index), "-c", "copy"])
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(&part)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ffmpeg can't be started: {e}"))?;
    if !made.status.success() {
        let _ = std::fs::remove_file(&part);
        let said = String::from_utf8_lossy(&made.stderr).into_owned();
        return Err(format!(
            "The track couldn't be read: {}",
            said.trim().lines().last().unwrap_or("")
        ));
    }
    fusion_crypt::door::keep(&part)
        .and_then(|()| std::fs::rename(&part, &out))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            e.to_string()
        })?;
    Ok(out)
}

/// Single tracks nobody has opened for `days`, deleted: they're made again when they're asked for.
pub fn sweep(root: &Path, days: u64) {
    let old = SystemTime::now() - Duration::from_secs(days * 86_400);
    let Ok(all) = std::fs::read_dir(root) else {
        return;
    };
    for d in all.filter_map(Result::ok).map(|e| e.path()) {
        let newest = std::fs::read_dir(&d)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.metadata().ok())
            .filter_map(|m| m.accessed().or_else(|_| m.modified()).ok())
            .max();
        if d.is_dir() && newest.is_none_or(|t| t < old) {
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// How loud a track is, ten times a second.
pub fn loudness(ffmpeg: &str, file: &Path, index: usize) -> Result<Vec<f32>, String> {
    let mut child = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(file)
        .args(["-map", &format!("0:{index}"), "-ac", "1", "-ar", "8000"])
        .args(["-f", "s16le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ffmpeg can't be started: {e}"))?;
    let mut out = Vec::new();
    if let Some(mut o) = child.stdout.take() {
        let mut block = vec![0u8; 1600];
        while o.read_exact(&mut block).is_ok() {
            let sum: f64 = block
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f64::from(i16::from_le_bytes([b[0], b[1]])).powi(2))
                .sum();
            out.push((sum / 800.0).sqrt() as f32);
        }
    }
    let _ = child.wait();
    Ok(out)
}

/// Which of the microphones (their loudness) a line was said into: the one clearly louder than the others for it.
/// Each microphone is weighed against its own usual loudness first, as some are simply turned up more.
pub fn nearest(mics: &[Vec<f32>], usual: &[f32], t0: f64, t1: f64) -> Option<usize> {
    let mut heard: Vec<(usize, f64)> = mics
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let a = ((t0 * 10.0) as usize).min(m.len());
            let b = ((t1 * 10.0).ceil() as usize).clamp(a, m.len());
            let sum: f64 = m[a..b].iter().map(|x| f64::from(*x)).sum();
            let mean = sum / (b - a).max(1) as f64;
            (
                i,
                mean / f64::from(usual.get(i).copied().unwrap_or(1.0)).max(1.0),
            )
        })
        .collect();
    heard.sort_by(|a, b| b.1.total_cmp(&a.1));
    match heard.as_slice() {
        [a, b, ..] if a.1 > 0.05 && a.1 > 1.5 * b.1 => Some(a.0),
        _ => None,
    }
}

/// A microphone's usual loudness while somebody speaks: the ninth tenth of it.
pub fn usual(m: &[f32]) -> f32 {
    let mut v: Vec<f32> = m.iter().copied().filter(|x| *x > 1.0).collect();
    if v.is_empty() {
        return 1.0;
    }
    v.sort_by(f32::total_cmp);
    v[(v.len() - 1) * 9 / 10]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_recorders_file_has_tracks() {
        let said = "  Stream #0:0[0x1](und): Video: h264\n    Metadata:\n      handler_name    : screen: Built-in\n  \
                    Stream #0:1[0x2](und): Audio: aac\n      handler_name    : mix: Everything\n  \
                    Stream #0:2: Audio: aac\n      handler_name    : microphone: Ana: left\n";
        let t = read(said);
        assert_eq!(t.len(), 3);
        assert_eq!(
            (t[2].index, t[2].name.as_str(), t[2].picture),
            (2, "Ana: left", false)
        );
        let phone = "Stream #0:0: Video: h264\n handler_name    : Core Media Video\nStream #0:1: Audio: aac\n \
                     handler_name    : Core Media Audio\n";
        assert!(read(phone).is_empty());
    }

    #[test]
    fn a_line_goes_to_the_microphone_it_was_said_into() {
        // the second microphone is turned up five times as much, and each hears the other person a little
        let a: Vec<f32> = (0..100)
            .map(|i| if i < 50 { 100.0 } else { 20.0 })
            .collect();
        let b: Vec<f32> = (0..100)
            .map(|i| if i < 50 { 100.0 } else { 500.0 })
            .collect();
        let u = [usual(&a), usual(&b)];
        let m = [a, b];
        assert_eq!(nearest(&m, &u, 1.0, 3.0), Some(0));
        assert_eq!(nearest(&m, &u, 6.0, 8.0), Some(1));
        assert_eq!(nearest(&m, &u, 4.0, 6.0), None);
        assert_eq!(nearest(&m[..1], &u, 1.0, 2.0), None);
    }
}
