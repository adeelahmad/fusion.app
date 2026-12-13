//! audio.py's media metadata ("capture everything the file already says about itself"): the file's own
//! stat, the keys that find the same recording again, what ffprobe (or `ffmpeg -i`) says, and what a
//! MacWhisper `.whisper` archive says.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;

use fusion_config::{PyError, Result};
use fusion_reads::py::{get_attr, iter_or_empty, s};
use pycompat::re::{MULTILINE, Re};
use pycompat::{Dict, Py};

pub use fusion_reads::audio::extract_whisper_audio;

/// A dict from pairs, in order.
pub(crate) fn dict_of<const N: usize>(pairs: [(&str, Py); N]) -> Dict {
    let mut d = Dict::new();
    for (k, v) in pairs {
        d.insert(s(k), v);
    }
    d
}

fn os_error(e: &std::io::Error, path: &Path) -> PyError {
    fusion_config::path::os_error(e, &path.to_string_lossy())
}

/// `fs_info(path)`: size, mtime and ctime in nanoseconds, and the birth time where the platform has one
/// (macOS and the BSDs: seconds as a float; None on Linux, as Python's os.stat gives it).
pub fn fs_info(path: &Path) -> Result<Dict> {
    let md = std::fs::metadata(path).map_err(|e| os_error(&e, path))?;
    #[cfg(unix)]
    let (mtime_ns, ctime_ns) = {
        use std::os::unix::fs::MetadataExt;
        (
            i128::from(md.mtime()) * 1_000_000_000 + i128::from(md.mtime_nsec()),
            i128::from(md.ctime()) * 1_000_000_000 + i128::from(md.ctime_nsec()),
        )
    };
    #[cfg(not(unix))]
    let (mtime_ns, ctime_ns) = {
        let ns = |t: std::io::Result<std::time::SystemTime>| -> i128 {
            t.ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i128)
        };
        (ns(md.modified()), ns(md.created()))
    };
    let birthtime = if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        windows
    )) {
        md.created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(Py::None, |d| {
                Py::Float(d.as_secs() as f64 + 1e-9 * f64::from(d.subsec_nanos()))
            })
    } else {
        Py::None
    };
    Ok(dict_of([
        ("size", Py::Int(md.len().into())),
        ("mtime_ns", Py::Int(mtime_ns.into())),
        ("ctime_ns", Py::Int(ctime_ns.into())),
        ("birthtime", birthtime),
    ]))
}

/// `content_key(path, size)`: the same recording under another name or folder: its size and its first
/// and last 64 KiB (fusion-nodes' `content_key`, which the catalogue's replication uses too).
pub fn content_key(path: &Path, size: Option<u64>) -> Result<String> {
    fusion_nodes::replicate::content_key(path, size).map_err(|e| os_error(&e, path))
}

/// `audio_key(wav)`: the sound itself, hashed: a decoded WAV's format (format, channels, rate, bits) and
/// its data chunk, not the header ffmpeg writes, so the same recording re-tagged or in another container
/// gets the same key while its bytes (content_key) differ. Streamed WAVs (data size 0 or -1) are read to
/// the end.
pub fn audio_key(wav: &Path) -> Result<String> {
    use sha1::{Digest, Sha1};
    const CHUNK: u64 = 1 << 20;
    let shown = wav.to_string_lossy();
    let mut f = std::fs::File::open(wav).map_err(|e| os_error(&e, wav))?;
    let read = |f: &mut std::fs::File, n: u64| -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        f.by_ref()
            .take(n)
            .read_to_end(&mut buf)
            .map_err(|e| os_error(&e, wav))?;
        Ok(buf)
    };
    let mut h = Sha1::new();
    h.update(b"pcm1");
    let head = read(&mut f, 12)?;
    if head.get(..4) != Some(b"RIFF".as_slice()) || head.get(8..12) != Some(b"WAVE".as_slice()) {
        return Err(PyError::new("ValueError", format!("{shown}: not a WAV")));
    }
    loop {
        let hdr = read(&mut f, 8)?;
        if hdr.len() < 8 {
            return Err(PyError::new(
                "ValueError",
                format!("{shown}: no data chunk"),
            ));
        }
        let size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        let padded = u64::from(size) + u64::from(size & 1);
        match &hdr[..4] {
            b"fmt " => {
                let body = read(&mut f, padded)?;
                h.update(&body[..body.len().min(16)]);
            }
            b"data" => {
                let mut left = if size == 0 || size == u32::MAX {
                    None
                } else {
                    Some(u64::from(size))
                };
                while left.is_none_or(|l| l > 0) {
                    let buf = read(&mut f, left.map_or(CHUNK, |l| l.min(CHUNK)))?;
                    if buf.is_empty() {
                        break;
                    }
                    h.update(&buf);
                    if let Some(l) = left.as_mut() {
                        *l -= buf.len() as u64;
                    }
                }
                return Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect());
            }
            _ => {
                f.seek(SeekFrom::Current(padded as i64))
                    .map_err(|e| os_error(&e, wav))?;
            }
        }
    }
}

/// Container and stream tags that say when a recording was made, in the order they're trusted.
pub const CREATED_TAGS: [&str; 5] = [
    "com.apple.quicktime.creationdate",
    "creation_time",
    "date",
    "creation_date",
    "recorded_date",
];

/// `x or default`.
fn or<'a>(v: &'a Py, default: &'a Py) -> &'a Py {
    if v.truthy() { v } else { default }
}

/// `(v or {}).items()`: the AttributeError Python raises for what isn't a dict.
fn items(v: &Py) -> Result<Vec<(Py, Py)>> {
    match v {
        Py::Dict(d) => Ok(d.iter().cloned().collect()),
        x if !x.truthy() => Ok(Vec::new()),
        other => Err(PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'items'", other.type_name()),
        )),
    }
}

fn is_missing(v: &Py) -> bool {
    matches!(v, Py::None) || *v == Py::Str(String::new()) || *v == Py::Str("N/A".into())
}

/// `num(v)`: float(v), None for None, "", "N/A" and what float() refuses.
fn num_float(v: &Py) -> Result<Py> {
    if is_missing(v) {
        return Ok(Py::None);
    }
    Ok(fusion_reads::py::py_float(v).map_or(Py::None, Py::Float))
}

/// `num(v, int)`: int(v), None for None, "", "N/A" and what int() refuses with a TypeError or
/// ValueError (an infinite float's OverflowError goes on, as in the original).
fn num_int(v: &Py) -> Result<Py> {
    if is_missing(v) {
        return Ok(Py::None);
    }
    match v {
        Py::Int(_) => Ok(v.clone()),
        Py::Float(f) if f.is_infinite() => Err(PyError::new(
            "OverflowError",
            "cannot convert float infinity to integer",
        )),
        Py::Str(t) => Ok(pycompat::int_from_str(t).map_or(Py::None, Py::Int)),
        other => Ok(fusion_reads::py::py_int(other).map_or(Py::None, |i| Py::Int(i.into()))),
    }
}

/// `media_info(doc)`: the useful parts of ffprobe's JSON, plus every tag from the container and its
/// streams.
pub fn media_info(doc: &Py) -> Result<Dict> {
    let empty_dict = Py::Dict(Dict::new());
    let fmt = or(get_attr(doc, "format")?, &empty_dict).clone();
    let streams = iter_or_empty(Some(get_attr(doc, "streams")?))?;
    let mut audio = empty_dict.clone();
    for st in &streams {
        if *get_attr(st, "codec_type")? == Py::Str("audio".into()) {
            audio = st.clone();
            break;
        }
    }
    let mut tags = Dict::new();
    for (k, v) in items(get_attr(&fmt, "tags")?)? {
        tags.insert(k, v);
    }
    for st in &streams {
        for (k, v) in items(get_attr(st, "tags")?)? {
            if tags.get(&k).is_none() {
                tags.insert(k.clone(), v.clone());
            }
            let kind = match st {
                Py::Dict(d) => d
                    .get_str("codec_type")
                    .cloned()
                    .unwrap_or_else(|| s("stream")),
                _ => s("stream"),
            };
            let index = match st {
                Py::Dict(d) => d.get_str("index").cloned().unwrap_or_else(|| s("")),
                _ => s(""),
            };
            tags.insert(
                s(format!(
                    "{}{}.{}",
                    kind.to_str(),
                    index.to_str(),
                    k.to_str()
                )),
                v,
            );
        }
    }
    let mut lowered: Vec<(String, Py)> = Vec::new();
    for (k, v) in tags.iter() {
        let low = pycompat::lower(&k.to_str());
        match lowered.iter_mut().find(|(have, _)| *have == low) {
            Some(slot) => slot.1 = v.clone(),
            None => lowered.push((low, v.clone())),
        }
    }
    let created = CREATED_TAGS
        .iter()
        .find_map(|k| {
            lowered
                .iter()
                .find(|(have, _)| have == k)
                .map(|(_, v)| v.clone())
        })
        .unwrap_or(Py::None);
    let duration = {
        let first = num_float(get_attr(&fmt, "duration")?)?;
        if first.truthy() {
            first
        } else {
            num_float(get_attr(&audio, "duration")?)?
        }
    };
    let format_name = get_attr(&fmt, "format_name")?.clone();
    let codec = get_attr(&audio, "codec_name")?.clone();
    let sample_rate = num_int(get_attr(&audio, "sample_rate")?)?;
    let channels = get_attr(&audio, "channels")?.clone();
    let bit_rate = num_int(get_attr(&fmt, "bit_rate")?)?;
    let has_audio = audio.truthy();
    let mut has_video = false;
    for st in &streams {
        if *get_attr(st, "codec_type")? == Py::Str("video".into()) {
            let disposition = get_attr(st, "disposition")?;
            let attached = if disposition.truthy() {
                get_attr(disposition, "attached_pic")?.truthy()
            } else {
                false
            };
            if !attached {
                has_video = true;
                break;
            }
        }
    }
    Ok(dict_of([
        ("duration", duration),
        ("format_name", format_name),
        ("codec", codec),
        ("sample_rate", sample_rate),
        ("channels", channels),
        ("bit_rate", bit_rate),
        ("has_audio", Py::Bool(has_audio)),
        ("has_video", Py::Bool(has_video)),
        ("created", created),
        ("tags", Py::Dict(tags)),
    ]))
}

fn pattern(p: &str, flags: u32) -> Option<Re> {
    pycompat::re::compile(p, flags).ok()
}

static DURATION: LazyLock<Option<Re>> =
    LazyLock::new(|| pattern(r"Duration: (\d+):(\d+):([\d.]+)", 0));
static AUDIO: LazyLock<Option<Re>> =
    LazyLock::new(|| pattern(r"Audio: (\w+)[^,\n]*, (\d+) Hz, ([^,\n]+)", 0));
static VIDEO: LazyLock<Option<Re>> = LazyLock::new(|| pattern(r"Stream #\S+.*: Video:", 0));
static TAG: LazyLock<Option<Re>> =
    LazyLock::new(|| pattern(r"^\s{4}(\w[\w.\-]*)\s*:\s(.*)$", MULTILINE));

fn re(p: &LazyLock<Option<Re>>) -> Result<&Re> {
    p.as_ref()
        .ok_or_else(|| PyError::new("RuntimeError", "a pattern of audio.py didn't compile"))
}

fn int(text: &str) -> Result<i64> {
    let n = pycompat::int_from_str(text).map_err(|e| PyError::new("ValueError", e))?;
    n.to_string()
        .parse()
        .map_err(|_| PyError::new("OverflowError", "int too large"))
}

/// `media_info_from_ffmpeg(stderr)`: the fallback when there's no ffprobe: what `ffmpeg -i` prints.
pub fn media_info_from_ffmpeg(stderr: &str) -> Result<Dict> {
    let mut info = Dict::new();
    info.insert(s("tags"), Py::Dict(Dict::new()));
    if let Some(m) = re(&DURATION)?.search(stderr) {
        let (h, mi, sec) = (
            m.group(1).unwrap_or(""),
            m.group(2).unwrap_or(""),
            m.group(3).unwrap_or(""),
        );
        let whole = int(h)? * 3600 + int(mi)? * 60;
        info.insert(
            s("duration"),
            Py::Float(whole as f64 + crate::prepare::float(sec)?),
        );
    }
    let audio = re(&AUDIO)?.search(stderr);
    info.insert(s("has_audio"), Py::Bool(audio.is_some()));
    if let Some(m) = audio {
        info.insert(s("codec"), s(m.group(1).unwrap_or("")));
        info.insert(
            s("sample_rate"),
            Py::Int(int(m.group(2).unwrap_or(""))?.into()),
        );
        info.insert(s("channels"), s(pycompat::strip(m.group(3).unwrap_or(""))));
    }
    info.insert(
        s("has_video"),
        Py::Bool(re(&VIDEO)?.search(stderr).is_some()),
    );
    let mut tags = Dict::new();
    for g in re(&TAG)?.findall(stderr) {
        let (k, v) = (
            g.first().cloned().unwrap_or_default(),
            g.get(1).cloned().unwrap_or_default(),
        );
        if tags.get_str(&k).is_none() {
            tags.insert(s(k), s(pycompat::strip(&v)));
        }
    }
    let created = tags
        .iter()
        .find(|(k, _)| CREATED_TAGS.contains(&pycompat::lower(&k.to_str()).as_str()))
        .map_or(Py::None, |(_, v)| v.clone());
    info.insert(s("tags"), Py::Dict(tags));
    info.insert(s("created"), created);
    Ok(info)
}

/// `probe_cmd(path)`: ffprobe's JSON of a file's format and streams, or None without ffprobe.
pub fn probe_cmd(path: &str, setting: &str) -> Option<Vec<String>> {
    let exe = crate::tools::ffprobe_exe(setting)?;
    Some(
        [
            exe.as_str(),
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            path,
        ]
        .iter()
        .map(|a| (*a).to_string())
        .collect(),
    )
}

/// json.loads(bytes)'s decoding: UTF-8 (a BOM dropped); UnicodeDecodeError's words for bad bytes.
fn json_text(raw: &[u8]) -> std::result::Result<String, String> {
    let raw = raw.strip_prefix(b"\xef\xbb\xbf".as_slice()).unwrap_or(raw);
    match std::str::from_utf8(raw) {
        Ok(t) => Ok(t.to_string()),
        Err(e) => {
            let at = e.valid_up_to();
            let why = match e.error_len() {
                None => "unexpected end of data",
                Some(_) if raw[at] >= 0xC2 && raw[at] <= 0xF4 => "invalid continuation byte",
                Some(_) => "invalid start byte",
            };
            Err(format!(
                "'utf-8' codec can't decode byte 0x{:02x} in position {at}: {why}",
                raw[at]
            ))
        }
    }
}

/// `archive_meta(path)`: what a MacWhisper `.whisper` archive says about itself (its metadata.json and
/// its first 50 members); None for other files; {"error": ...} for a broken archive.
pub fn archive_meta(path: &Path) -> Result<Option<Dict>> {
    let suffix = fusion_config::path::PurePath::new(&path.to_string_lossy())
        .suffix()
        .to_string();
    if pycompat::lower(&suffix) != ".whisper" {
        return Ok(None);
    }
    let error = |m: String| Ok(Some(dict_of([("error", s(m))])));
    let file = std::fs::File::open(path).map_err(|e| os_error(&e, path))?;
    let mut z = match zip::ZipArchive::new(file) {
        Ok(z) => z,
        Err(zip::result::ZipError::Io(e)) => return Err(os_error(&e, path)),
        Err(_) => return error("File is not a zip file".into()),
    };
    let names: Vec<String> = (0..z.len())
        .filter_map(|i| {
            z.name_for_index(i)
                .and_then(|r| r.ok())
                .map(std::borrow::Cow::into_owned)
        })
        .collect();
    let meta = if names.iter().any(|n| n == "metadata.json") {
        let mut raw = Vec::new();
        let got = z
            .by_name("metadata.json")
            .map_err(|e| e.to_string())
            .and_then(|mut m| {
                m.read_to_end(&mut raw)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = got {
            return error(e);
        }
        if raw.is_empty() {
            raw = b"{}".to_vec();
        }
        let text = match json_text(&raw) {
            Ok(t) => t,
            Err(e) => return error(e),
        };
        match pycompat::json_loads(&text) {
            Ok(v) => v,
            Err(e) => return error(e),
        }
    } else {
        Py::Dict(Dict::new())
    };
    let members = Py::List(names.iter().take(50).map(|n| s(n.as_str())).collect());
    Ok(Some(dict_of([("members", members), ("metadata", meta)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_i_says_what_it_knows() {
        let err = "Input #0, mov,mp4, from 'a.m4a':\n  Metadata:\n    major_brand     : M4A \n    creation_time   : 2024-01-02T03:04:05.000000Z\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 128 kb/s\n  Stream #0:0[0x1](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp, 125 kb/s (default)\n";
        let info = media_info_from_ffmpeg(err)
            .map(Py::Dict)
            .unwrap_or(Py::None);
        let got = pycompat::json_dumps(&info, false).unwrap_or_default();
        assert_eq!(
            got,
            r#"{"tags": {"major_brand": "M4A", "creation_time": "2024-01-02T03:04:05.000000Z"}, "duration": 62.5, "has_audio": true, "codec": "aac", "sample_rate": 44100, "channels": "stereo", "has_video": false, "created": "2024-01-02T03:04:05.000000Z"}"#
        );
    }

    #[test]
    fn ffprobe_json_reads_as_the_original_reads_it() {
        let doc = pycompat::json_loads(r#"{"format": {"duration": "0", "format_name": "wav", "bit_rate": "256000", "tags": {"Date": "2024"}}, "streams": [{"index": 0, "codec_type": "audio", "codec_name": "pcm_s16le", "sample_rate": "16000", "channels": 1, "duration": "2.5", "tags": {"title": "x"}}]}"#).unwrap_or(Py::None);
        let info = media_info(&doc).map(Py::Dict).unwrap_or(Py::None);
        let got = pycompat::json_dumps(&info, false).unwrap_or_default();
        assert_eq!(
            got,
            r#"{"duration": 2.5, "format_name": "wav", "codec": "pcm_s16le", "sample_rate": 16000, "channels": 1, "bit_rate": 256000, "has_audio": true, "has_video": false, "created": "2024", "tags": {"Date": "2024", "title": "x", "audio0.title": "x"}}"#
        );
        assert!(media_info(&Py::List(vec![])).is_err());
    }
}
