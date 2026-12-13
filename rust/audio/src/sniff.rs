//! audio.py's files ffmpeg won't open: what they are by their bytes, and other ways in (another demuxer,
//! a skipped vendor header, or untrunc rebuilding an MP4 whose recording was cut off).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_config::{PyError, Result};

fn os_error(e: &std::io::Error, path: &Path) -> PyError {
    fusion_config::path::os_error(e, &path.to_string_lossy())
}

/// `mp4_boxes(path, limit)`: the top-level MP4 boxes, by walking their headers as far as the file goes.
pub fn mp4_boxes(path: &Path, limit: usize) -> Result<Vec<String>> {
    let total = u128::from(
        std::fs::metadata(path)
            .map_err(|e| os_error(&e, path))?
            .len(),
    );
    let mut f = std::fs::File::open(path).map_err(|e| os_error(&e, path))?;
    let mut out = Vec::new();
    let mut pos: u128 = 0;
    while pos + 8 <= total && out.len() < limit {
        f.seek(SeekFrom::Start(pos as u64))
            .map_err(|e| os_error(&e, path))?;
        let mut h = Vec::with_capacity(16);
        f.by_ref()
            .take(16)
            .read_to_end(&mut h)
            .map_err(|e| os_error(&e, path))?;
        if h.len() < 8 {
            break;
        }
        let mut size = u128::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        let kind = &h[4..8];
        if !kind.iter().all(|&c| (32..127).contains(&c)) {
            break;
        }
        if size == 1 && h.len() == 16 {
            let mut big = [0u8; 8];
            big.copy_from_slice(&h[8..16]);
            size = u128::from(u64::from_be_bytes(big));
        } else if size == 0 {
            size = total - pos;
        }
        if size < 8 {
            break;
        }
        out.push(kind.iter().map(|&c| char::from(c)).collect());
        pos += size;
    }
    Ok(out)
}

fn index_error() -> PyError {
    PyError::new("IndexError", "index out of range")
}

/// `sniff(path)`: what a file is by its first bytes: mp4 / mp4-unfinished (no index: the recording was
/// cut off), imkh (Hikvision), ps, ts, adts, mp3, h264, hevc, empty (zeros), or unknown.
pub fn sniff(path: &Path) -> Result<&'static str> {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(1 << 16).read_to_end(&mut head))
        .map_err(|e| os_error(&e, path))?;
    if head.iter().all(|&b| b == 0) {
        return Ok("empty");
    }
    if head.starts_with(b"IMKH") {
        return Ok("imkh");
    }
    let tag = head.get(4..8.min(head.len())).unwrap_or(&[]);
    if [
        b"ftyp", b"mdat", b"moov", b"free", b"wide", b"skip", b"uuid",
    ]
    .iter()
    .any(|k| tag == k.as_slice())
    {
        let boxes = mp4_boxes(path, 400)?;
        return Ok(if boxes.iter().any(|b| b == "moov") {
            "mp4"
        } else {
            "mp4-unfinished"
        });
    }
    if head.len() >= 188 * 4 && (0..4).all(|i| head[i * 188] == 0x47) {
        return Ok("ts");
    }
    let first = &head[..head.len().min(4096)];
    if first.windows(4).any(|w| w == b"\x00\x00\x01\xba") {
        return Ok("ps");
    }
    let second = || head.get(1).copied().ok_or_else(index_error);
    if head.starts_with(b"ID3")
        || (head[0] == 0xFF && (second()? & 0xE0) == 0xE0 && (second()? & 0x06) != 0)
    {
        return Ok("mp3");
    }
    if head[0] == 0xFF && (second()? & 0xF6) == 0xF0 {
        return Ok("adts");
    }
    if let Some(at) = first.windows(3).position(|w| w == b"\x00\x00\x01")
        && at + 3 < head.len()
    {
        let nal = head[at + 3];
        if [1, 5, 6, 7, 8, 9].contains(&(nal & 0x1F)) {
            return Ok("h264");
        }
        if [32, 33, 34, 35, 39].contains(&((nal >> 1) & 0x3F)) {
            return Ok("hevc");
        }
    }
    Ok("unknown")
}

/// What each kind of file is, in words for the person whose recording it is.
pub const WHAT: [(&str, &str); 11] = [
    (
        "empty",
        "it's all zeros: an empty recording, or a copy that went wrong (copy it from the device again)",
    ),
    (
        "imkh",
        "a Hikvision recording (an MPEG stream behind a 40-byte header, named .mp4)",
    ),
    ("ps", "an MPEG program stream named like something else"),
    ("ts", "an MPEG transport stream named like something else"),
    ("adts", "raw AAC audio"),
    ("mp3", "MP3 audio named like something else"),
    (
        "h264",
        "a bare H.264 video stream: no sound in it to transcribe",
    ),
    (
        "hevc",
        "a bare H.265 video stream: no sound in it to transcribe",
    ),
    ("mp4", "an MP4 ffmpeg can't read (damaged inside)"),
    (
        "mp4-unfinished",
        "an MP4 that was never finished (the recording was cut off - battery, card pulled - before its index was written)",
    ),
    ("unknown", "not a format ffmpeg knows"),
];

/// `WHAT[kind]`.
pub fn what(kind: &str) -> Result<&'static str> {
    WHAT.iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, w)| *w)
        .ok_or_else(|| PyError::new("KeyError", pycompat::str_repr(kind)))
}

/// `_has_audio(ffprobe, args, path)`: ffprobe finds a sound stream with these input options (a minute
/// at most).
fn has_audio(ffprobe: &str, args: &[&str], path: &Path) -> bool {
    let mut cmd: Vec<String> = vec![ffprobe.into(), "-v".into(), "error".into()];
    cmd.extend(args.iter().map(|a| (*a).to_string()));
    cmd.extend(
        [
            "-i",
            &path.to_string_lossy(),
            "-select_streams",
            "a",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "csv=p=0",
        ]
        .iter()
        .map(|a| (*a).to_string()),
    );
    match crate::tools::run_limited(&cmd, None, Duration::from_secs(60)) {
        Ok(p) => p.returncode == 0 && !pycompat::strip(&p.stdout).is_empty(),
        Err(_) => false,
    }
}

/// `_reference(path, ffprobe)`: a good recording from the same device to rebuild an unfinished one
/// from: the same kind of file in the same folder (or its siblings), with sound, closest in size.
fn reference(path: &Path, ffprobe: &str) -> Result<Option<PathBuf>> {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let grand = parent.parent().unwrap_or_else(|| Path::new(""));
    let suffix = fusion_config::path::PurePath::new(&path.to_string_lossy())
        .suffix()
        .to_string();
    let dir_of = |p: &Path| {
        if p.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            p.to_path_buf()
        }
    };
    let mut near: Vec<PathBuf> = Vec::new();
    if dir_of(grand).is_dir() {
        let mut dirs = vec![parent.to_path_buf()];
        let listed = std::fs::read_dir(dir_of(grand)).map_err(|e| os_error(&e, grand))?;
        let mut subdirs = Vec::new();
        for entry in listed {
            let entry = entry.map_err(|e| os_error(&e, grand))?;
            let p = grand.join(entry.file_name());
            if p.is_dir() {
                subdirs.push(p);
            }
        }
        dirs.extend(subdirs.into_iter().take(20));
        for d in dirs {
            let Ok(listed) = std::fs::read_dir(dir_of(&d)) else {
                continue;
            };
            for entry in listed.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let p = d.join(&name);
                if name.ends_with(&suffix) && p != path && p.is_file() {
                    near.push(p);
                }
            }
        }
    }
    let size_of = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| m.len() as i128)
            .map_err(|e| os_error(&e, p))
    };
    let own = size_of(path)?;
    let mut keyed = Vec::with_capacity(near.len());
    for p in near {
        let key = (p.parent() != Some(parent), (size_of(&p)? - own).abs());
        keyed.push((key, p));
    }
    keyed.sort_by_key(|k| k.0);
    for (_, p) in keyed.into_iter().take(12) {
        if sniff(&p)? == "mp4" && has_audio(ffprobe, &[], &p) {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

/// What `rescue` found: the input options for another way in (None when there's none), the file to
/// read, and what the file is (and, when there's no way in, why and what would help).
#[derive(Clone, Debug, PartialEq)]
pub struct Rescue {
    pub args: Option<Vec<String>>,
    pub file: PathBuf,
    pub what: String,
}

/// `rescue(path, tmp, log)`: for a file ffmpeg won't open, another way in.
pub fn rescue(path: &Path, tmp: &Path, setting: &str, log: &dyn Fn(&str)) -> Result<Rescue> {
    let ffprobe = crate::tools::ffprobe_exe(setting);
    let kind = sniff(path)?;
    let what = what(kind)?.to_string();
    let none = |what: String| {
        Ok(Rescue {
            args: None,
            file: path.to_path_buf(),
            what,
        })
    };
    let Some(ffprobe) = ffprobe else {
        return none(what);
    };
    let tries: &[&[&str]] = match kind {
        "imkh" => &[
            &["-skip_initial_bytes", "40", "-f", "mpeg"],
            &["-f", "mpeg"],
        ],
        "ps" => &[&["-f", "mpeg"]],
        "ts" => &[&["-f", "mpegts"]],
        "adts" => &[&["-f", "aac"]],
        "mp3" => &[&["-f", "mp3"]],
        "mp4" => &[&["-err_detect", "ignore_err"]],
        "unknown" => &[
            &["-f", "mpeg"],
            &["-f", "mpegts"],
            &["-f", "aac"],
            &["-f", "mp3"],
        ],
        _ => &[],
    };
    for args in tries {
        if has_audio(&ffprobe, args, path) {
            return Ok(Rescue {
                args: Some(args.iter().map(|a| (*a).to_string()).collect()),
                file: path.to_path_buf(),
                what,
            });
        }
    }
    if kind == "mp4-unfinished" {
        let Some(tool) = crate::tools::untrunc_exe() else {
            return none(format!(
                "{what}. It can be rebuilt with untrunc (github.com/anthwlock/untrunc) and a good recording from the same device: install it, then run Fusion on this file again"
            ));
        };
        let Some(reference) = reference(path, &ffprobe)? else {
            return none(format!(
                "{what}; untrunc needs a good recording from the same device next to it, and there's none"
            ));
        };
        let suffix = fusion_config::path::PurePath::new(&path.to_string_lossy())
            .suffix()
            .to_string();
        let copy = tmp.join(format!("broken{suffix}"));
        std::fs::copy(path, &copy).map_err(|e| os_error(&e, path))?;
        let ref_name = reference
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        log(&format!("rebuilding it with untrunc, from {ref_name}"));
        let cmd = vec![
            tool,
            reference.to_string_lossy().into_owned(),
            copy.to_string_lossy().into_owned(),
        ];
        if let Err(e) = crate::tools::run_limited(&cmd, Some(tmp), Duration::from_secs(3600)) {
            return none(format!("{what}; untrunc failed ({e})"));
        }
        let mut fixed: Vec<PathBuf> = std::fs::read_dir(tmp)
            .map_err(|e| os_error(&e, tmp))?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| glob_fixed(n, &suffix))
            .map(|n| tmp.join(n))
            .collect();
        fixed.sort();
        if let Some(first) = fixed.first()
            && has_audio(&ffprobe, &[], first)
        {
            return Ok(Rescue {
                args: Some(Vec::new()),
                file: first.clone(),
                what: format!("{what}; rebuilt with untrunc"),
            });
        }
        return none(format!(
            "{what}; untrunc couldn't rebuild it from {ref_name}"
        ));
    }
    none(what)
}

/// `fnmatch(name, "broken*_fixed*" + suffix)`.
fn glob_fixed(name: &str, suffix: &str) -> bool {
    let Some(rest) = name.strip_prefix("broken") else {
        return false;
    };
    let Some(body) = rest.strip_suffix(suffix) else {
        return false;
    };
    body.contains("_fixed")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_bytes(bytes: &[u8], f: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!(
            "pytts_audio_sniff_{}_{}",
            std::process::id(),
            bytes.len()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("x.bin");
        let _ = std::fs::write(&p, bytes);
        f(&p);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kinds_by_their_bytes() {
        with_bytes(&[0u8; 100], |p| assert_eq!(sniff(p).ok(), Some("empty")));
        with_bytes(b"IMKH\x01\x02", |p| assert_eq!(sniff(p).ok(), Some("imkh")));
        with_bytes(b"ID3\x04\x00", |p| assert_eq!(sniff(p).ok(), Some("mp3")));
        with_bytes(b"\xff\xf1\x50", |p| assert_eq!(sniff(p).ok(), Some("adts")));
        with_bytes(b"\xff", |p| assert!(sniff(p).is_err()));
        let mut mp4 = Vec::new();
        mp4.extend_from_slice(&16u32.to_be_bytes());
        mp4.extend_from_slice(b"ftypisom\0\0\0\0");
        mp4.extend_from_slice(&8u32.to_be_bytes());
        mp4.extend_from_slice(b"mdat");
        with_bytes(&mp4, |p| {
            assert_eq!(sniff(p).ok(), Some("mp4-unfinished"));
            assert_eq!(
                mp4_boxes(p, 400).ok(),
                Some(vec!["ftyp".to_string(), "mdat".to_string()])
            );
        });
    }

    #[test]
    fn untrunc_names_its_output() {
        assert!(glob_fixed("broken.mp4_fixed.mp4", ".mp4"));
        assert!(glob_fixed("broken_fixed.mp4", ".mp4"));
        assert!(!glob_fixed("broken.mp4", ".mp4"));
    }
}
