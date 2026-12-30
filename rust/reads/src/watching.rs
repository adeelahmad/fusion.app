//! A video recording on the screen of its page: the original when the browser plays it as it is,
//! else its watching copy (H.264 at most 720p and AAC in an MP4, made in the background and kept
//! beside the listening copy as web/media/<id>-<mtime_ns>.mp4); its poster (a frame about a tenth
//! of the way in, kept as web/media/<id>-<mtime_ns>.jpg); and its captions (WebVTT of the
//! transcript, who speaks as `<v Name>`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use crate::db;

/// Containers the browsers read (by the file's extension).
pub const CONTAINERS: [&str; 4] = ["mp4", "m4v", "mov", "webm"];
/// Video every browser decodes.
pub const PICTURES: [&str; 3] = ["h264", "vp9", "av1"];
/// Sound every browser decodes in those containers.
pub const SOUNDS: [&str; 5] = ["aac", "mp3", "opus", "vorbis", "flac"];
/// The H.264 they decode: 8-bit 4:2:0 (not High 10, 4:2:2 or 4:4:4).
const H264_PIXELS: [&str; 2] = ["yuv420p", "yuvj420p"];
/// At most 720p: inside 1280x720 (a portrait video 720 high), never made bigger, sizes even.
const SCALE: &str = "scale=w='min(1280,iw)':h='min(720,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2";
/// The poster's frame: this far through the recording.
const POSTER_AT: f64 = 0.1;
/// How long a poster may take (a remote one is read over HTTP).
const POSTER_LIMIT: Duration = Duration::from_secs(60);
pub const NO_FFMPEG: &str =
    "ffmpeg wasn't found: install it, or set where it is in Settings > Audio > ffmpeg";

/// What the file holds, as ffprobe said when it was catalogued (`media.probe`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Streams {
    /// Its picture: the first video stream that isn't a cover.
    pub picture: Option<Picture>,
    /// Its sound's codec: the first audio stream's.
    pub sound: Option<String>,
}

/// A video stream: its codec, its tag (hvc1, avc1...) and its pixel format, as ffprobe names them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Picture {
    pub codec: String,
    pub tag: String,
    pub pixels: String,
}

/// The streams in ffprobe's JSON (the text `media.probe` keeps); None when there's none to read.
pub fn streams(probe: &Py) -> Option<Streams> {
    let doc = match probe {
        Py::Str(t) if !t.is_empty() => pycompat::json_loads(t).ok()?,
        Py::Dict(_) => probe.clone(),
        _ => return None,
    };
    let Some(Py::List(items)) = crate::py::get(&doc, "streams") else {
        return None;
    };
    let text =
        |st: &Py, k: &str| pycompat::lower(&crate::py::str_or_empty(crate::py::get_or_none(st, k)));
    let mut out = Streams::default();
    for st in items {
        match text(st, "codec_type").as_str() {
            "video" if out.picture.is_none() => {
                let cover =
                    crate::py::get(crate::py::get_or_none(st, "disposition"), "attached_pic")
                        .is_some_and(Py::truthy);
                if !cover {
                    out.picture = Some(Picture {
                        codec: text(st, "codec_name"),
                        tag: text(st, "codec_tag_string"),
                        pixels: text(st, "pix_fmt"),
                    });
                }
            }
            "audio" if out.sound.is_none() => out.sound = Some(text(st, "codec_name")),
            _ => {}
        }
    }
    Some(out)
}

/// Whether the browser plays the original as it is: a container it reads (mp4, m4v, mov, webm)
/// holding video it decodes (H.264 in 8-bit 4:2:0, VP9, AV1; HEVC tagged hvc1 too when the browser
/// says it plays HEVC: `hevc`) and sound it decodes, or none. Without ffprobe's word, by the
/// container alone (the page asks for the copy when the original doesn't play after all).
pub fn plays_as_is(path: &str, ext: &str, found: Option<&Streams>, hevc: bool) -> bool {
    let ext = pycompat::lower(ext.trim_start_matches('.'));
    if !CONTAINERS.contains(&ext.as_str()) || pycompat::lower(path).ends_with(".whisper") {
        return false;
    }
    let Some(found) = found else {
        return true;
    };
    let Some(p) = &found.picture else {
        return false;
    };
    let picture = match p.codec.as_str() {
        "h264" => p.pixels.is_empty() || H264_PIXELS.contains(&p.pixels.as_str()),
        "hevc" => hevc && p.tag == "hvc1" && ext != "webm",
        c => PICTURES.contains(&c),
    };
    picture && found.sound.as_deref().is_none_or(|c| SOUNDS.contains(&c))
}

fn stamp(mtime_ns: &Py) -> String {
    if mtime_ns.truthy() {
        mtime_ns.to_str()
    } else {
        "0".into()
    }
}

fn kept(cache: &Path, mid: i64, mtime_ns: &Py, ext: &str) -> PathBuf {
    cache
        .join("web")
        .join("media")
        .join(format!("{mid}-{}.{ext}", stamp(mtime_ns)))
}

/// Where a recording's watching copy is kept (beside its listening copy).
pub fn path_for(cache: &Path, mid: i64, mtime_ns: &Py) -> PathBuf {
    kept(cache, mid, mtime_ns, "mp4")
}

/// Where its poster is kept.
pub fn poster_path_for(cache: &Path, mid: i64, mtime_ns: &Py) -> PathBuf {
    kept(cache, mid, mtime_ns, "jpg")
}

pub fn ready(cache: &Path, mid: i64, mtime_ns: &Py) -> Option<PathBuf> {
    found(path_for(cache, mid, mtime_ns))
}

pub fn poster_ready(cache: &Path, mid: i64, mtime_ns: &Py) -> Option<PathBuf> {
    found(poster_path_for(cache, mid, mtime_ns))
}

fn found(p: PathBuf) -> Option<PathBuf> {
    std::fs::metadata(&p)
        .is_ok_and(|m| m.is_file() && m.len() > 0)
        .then_some(p)
}

/// The copies being made (how far each is, 0 to 1), those that couldn't be made and the posters
/// that couldn't be (why), by recording and its file's stamp.
#[derive(Default)]
struct Work {
    making: HashMap<(i64, String), f64>,
    failed: HashMap<(i64, String), String>,
    no_poster: HashMap<(i64, String), String>,
}

static WORK: Mutex<Option<Work>> = Mutex::new(None);
/// One copy made at a time: ffmpeg takes every core it can.
static ONE: Mutex<()> = Mutex::new(());

fn work<T>(f: impl FnOnce(&mut Work) -> T) -> T {
    let mut g = WORK.lock().unwrap_or_else(PoisonError::into_inner);
    f(g.get_or_insert_with(Work::default))
}

/// How far the copy being made is (0 to 1); None when it isn't being made.
pub fn making(mid: i64, mtime_ns: &Py) -> Option<f64> {
    work(|w| w.making.get(&(mid, stamp(mtime_ns))).copied())
}

/// Why the copy couldn't be made (None: not tried, or it worked); `forget` clears it.
pub fn failed(mid: i64, mtime_ns: &Py, forget: bool) -> Option<String> {
    let key = (mid, stamp(mtime_ns));
    work(|w| {
        if forget {
            w.failed.remove(&key)
        } else {
            w.failed.get(&key).cloned()
        }
    })
}

/// Why the poster couldn't be made, when it was tried and ffmpeg ran (so it isn't tried at every
/// visit); `why` records it.
pub fn no_poster(mid: i64, mtime_ns: &Py, why: Option<String>) -> Option<String> {
    let key = (mid, stamp(mtime_ns));
    work(|w| match why {
        Some(why) => w.no_poster.insert(key, why),
        None => w.no_poster.get(&key).cloned(),
    })
}

/// Make the copy in the background (the sound plays meanwhile): once at a time per recording, one
/// recording at a time. `duration` (seconds) says how far it is.
pub fn soon(
    ffmpeg_setting: String,
    cache: &Path,
    mid: i64,
    mtime_ns: &Py,
    src: String,
    duration: Option<f64>,
) {
    let key = (mid, stamp(mtime_ns));
    let fresh = work(|w| {
        if w.making.contains_key(&key) {
            return false;
        }
        w.failed.remove(&key);
        w.making.insert(key.clone(), 0.0);
        true
    });
    if !fresh {
        return;
    }
    let dest = path_for(cache, mid, mtime_ns);
    let mine = key.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("watching copy #{mid}"))
        .spawn(move || {
            let done = {
                let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
                let far = |p: f64| {
                    work(|w| {
                        if let Some(at) = w.making.get_mut(&mine) {
                            *at = p;
                        }
                    });
                };
                make(&ffmpeg_setting, &src, &dest, duration, &far)
            };
            work(|w| {
                w.making.remove(&mine);
                if let Err(e) = &done {
                    w.failed.insert(mine.clone(), e.message.clone());
                }
            });
            if let Err(e) = done {
                crate::logs::info(&format!("watching copy of #{mid}: {}", e.message));
            }
        });
    if let Err(e) = spawned {
        work(|w| {
            w.making.remove(&key);
            w.failed.insert(key, format!("can't start making it: {e}"));
        });
    }
}

/// The copy, from a file or a URL (rclone serve's): the first picture (not a cover) as H.264
/// (`-preset veryfast -crf 28`) at most 720p, the first sound as AAC, its index first so it plays
/// while it loads; written beside and moved in. `far` hears how far it is (0 to 1) when its length
/// is known.
pub fn make(
    ffmpeg_setting: &str,
    src: &str,
    dest: &Path,
    duration: Option<f64>,
    far: &dyn Fn(f64),
) -> Result<PathBuf> {
    let ff =
        crate::tools::find("ffmpeg", ffmpeg_setting).ok_or_else(|| db::value_error(NO_FFMPEG))?;
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
    }
    let served = crate::vault::served(src)?;
    let src = served.source();
    let part = dest.with_extension("part.mp4");
    let mut child = Command::new(&ff)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-nostats",
            "-progress",
            "pipe:1",
            "-y",
        ])
        .args(stall_limit(src))
        .arg("-i")
        .arg(src)
        .args(["-map", "0:V:0", "-map", "0:a:0?", "-vf", SCALE])
        .args([
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "28", "-pix_fmt", "yuv420p",
        ])
        .args(["-c:a", "aac", "-b:a", "128k", "-ac", "2"])
        .args(["-movflags", "+faststart", "-max_muxing_queue_size", "1024"])
        .arg(&part)
        .env("PATH", crate::tools::path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, &ff))?;
    let errors = drain(child.stderr.take());
    if let Some(out) = child.stdout.take() {
        let total = duration.filter(|d| d.is_finite() && *d > 0.0);
        for line in BufReader::new(out)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let (Some(total), Some(us)) = (total, out_time_us(&line)) {
                far((us / 1e6 / total).clamp(0.0, 0.99));
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| fusion_config::path::os_error(&e, &ff))?;
    let said = errors.and_then(|t| t.join().ok()).unwrap_or_default();
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(db::value_error(format!(
            "can't make the video for the browser: {}",
            tail(&said, 300)
        )));
    }
    crate::vault::keep(&served, &part)?;
    std::fs::rename(&part, dest)
        .map_err(|e| fusion_config::path::os_error(&e, &part.to_string_lossy()))?;
    Ok(dest.to_path_buf())
}

/// A remote recording is read over HTTP (rclone serve's): a read that stalls for a minute ends it, so
/// the copies waiting their turn aren't held up for good.
pub(crate) fn stall_limit(src: &str) -> &'static [&'static str] {
    if src.starts_with("http://") || src.starts_with("https://") {
        &["-rw_timeout", "60000000"]
    } else {
        &[]
    }
}

/// Microseconds of it made so far, from a line of ffmpeg's -progress (out_time_us, or out_time_ms,
/// which counts microseconds too).
fn out_time_us(line: &str) -> Option<f64> {
    let (k, v) = line.trim().split_once('=')?;
    if k != "out_time_us" && k != "out_time_ms" {
        return None;
    }
    v.trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && *x >= 0.0)
}

/// What a program writes there, read to the end in a thread of its own.
pub(crate) fn drain<R: Read + Send + 'static>(r: Option<R>) -> Option<JoinHandle<Vec<u8>>> {
    r.map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    })
}

/// What ffmpeg said last: its last lines within about `n` characters, whole, without the "[name @ 0x...] "
/// they start with, joined with "; " (one line longer than that: its last `n` characters).
pub(crate) fn tail(bytes: &[u8], n: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut kept: Vec<&str> = Vec::new();
    let mut size = 0;
    for line in text.lines().rev() {
        let line = match line.split_once("] ") {
            Some((head, rest)) if line.starts_with('[') && head.contains(" @ 0x") => rest,
            _ => line,
        }
        .trim();
        if line.is_empty() {
            continue;
        }
        if !kept.is_empty() && size + line.chars().count() > n {
            break;
        }
        size += line.chars().count() + 2;
        kept.push(line);
    }
    kept.reverse();
    let chars: Vec<char> = kept.join("; ").chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

/// The command's exit, its output and its errors, when it ends within `limit` (killed past it).
pub(crate) fn run_for(
    cmd: &mut Command,
    limit: Duration,
) -> std::result::Result<(bool, Vec<u8>, Vec<u8>), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't run ffmpeg: {e}"))?;
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let deadline = Instant::now() + limit;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("ffmpeg took over {} s", limit.as_secs()));
            }
        }
    };
    let read = |h: Option<JoinHandle<Vec<u8>>>| h.and_then(|t| t.join().ok()).unwrap_or_default();
    Ok((ok, read(out), read(err)))
}

/// The poster: one frame about a tenth of the way in (the first frame when that gives none: a short
/// file), at most 720p, as JPEG; written beside and moved in. A ValueError when ffmpeg gave no frame,
/// an OSError when it couldn't run or took too long.
pub fn poster(
    ffmpeg_setting: &str,
    src: &str,
    dest: &Path,
    duration: Option<f64>,
) -> Result<PathBuf> {
    let ff =
        crate::tools::find("ffmpeg", ffmpeg_setting).ok_or_else(|| db::value_error(NO_FFMPEG))?;
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)
            .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
    }
    let served = crate::vault::served(src)?;
    let src = served.source();
    let at = duration
        .filter(|d| d.is_finite() && *d > 0.0)
        .map_or(0.0, |d| d * POSTER_AT);
    let mut why = String::from("no frame came out");
    let mut ran = true;
    for t in if at > 0.0 { vec![at, 0.0] } else { vec![0.0] } {
        let mut cmd = Command::new(&ff);
        cmd.args(["-nostdin", "-v", "error", "-ss", &format!("{t:.3}")])
            .args(stall_limit(src))
            .arg("-i")
            .arg(src)
            .args(["-map", "0:V:0", "-frames:v", "1", "-vf", SCALE])
            .args(["-c:v", "mjpeg", "-q:v", "4", "-f", "image2pipe", "-"])
            .env("PATH", crate::tools::path());
        match run_for(&mut cmd, POSTER_LIMIT) {
            Ok((true, data, _)) if data.starts_with(b"\xff\xd8\xff") => {
                // (two asking at once each write their own, and the last one moved in stays)
                let part = dest.with_extension(format!("{}.part.jpg", fastrand::u32(..)));
                if served.is_locked() {
                    fusion_crypt::door::write(&part, &data[..]).map(drop)
                } else {
                    fusion_crypt::door::put(&part, &data)
                }
                .map_err(|e| fusion_config::path::os_error(&e, &part.to_string_lossy()))?;
                std::fs::rename(&part, dest).map_err(|e| {
                    let _ = std::fs::remove_file(&part);
                    fusion_config::path::os_error(&e, &part.to_string_lossy())
                })?;
                return Ok(dest.to_path_buf());
            }
            Ok((_, _, said)) => {
                ran = true;
                let said = tail(&said, 200);
                if !said.is_empty() {
                    why = said;
                }
            }
            Err(e) => {
                ran = false;
                why = e;
            }
        }
    }
    let kind = if ran { "ValueError" } else { "OSError" };
    Err(fusion_config::PyError::new(
        kind,
        format!("no poster: {why}"),
    ))
}

/// A line of the transcript on the screen: from, to (None: two seconds), who says it, what.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub t0: f64,
    pub t1: Option<f64>,
    pub who: String,
    pub text: String,
}

/// The recording's lines as cues, each speaker named as its page names them (the voice's name, else
/// the label); `translation`: a line's translation where it has one.
pub fn cues(st: &Store, mid: i64, translation: bool) -> Result<Vec<Cue>> {
    let rows = db::all(
        st,
        "SELECT s.t0, s.t1, COALESCE(v.name, s.speaker) AS who, s.text, s.translation FROM segments s \
         LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
         LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? ORDER BY s.idx",
        &[crate::py::int(mid)],
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let t0 = crate::py::number(db::at(r, "t0")).filter(|t| t.is_finite())?;
            let own = crate::py::str_or_empty(db::at(r, "text"));
            let other = crate::py::str_or_empty(db::at(r, "translation"));
            Some(Cue {
                t0,
                t1: crate::py::number(db::at(r, "t1")),
                who: crate::py::str_or_empty(db::at(r, "who")),
                text: if translation && !other.trim().is_empty() {
                    other
                } else {
                    own
                },
            })
        })
        .collect())
}

/// WebVTT of the cues: who speaks as `<v Name>`, the text escaped (&, < and >, so no "-->" either)
/// and its blank lines (which would end the cue) taken out, times as HH:MM:SS.mmm; a cue without an
/// end after its start lasts two seconds. Lines with no words are left out.
pub fn vtt(cues: &[Cue]) -> String {
    let mut out = String::from("WEBVTT\n");
    for c in cues {
        let text = c.text.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<String> = text
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(escape)
            .collect();
        if lines.is_empty() || !c.t0.is_finite() {
            continue;
        }
        let start = c.t0.max(0.0);
        let end =
            c.t1.filter(|e| e.is_finite() && *e > start)
                .unwrap_or(start + 2.0);
        out.push_str(&format!("\n{} --> {}\n", vtt_time(start), vtt_time(end)));
        let who = c.who.split_whitespace().collect::<Vec<_>>().join(" ");
        if !who.is_empty() {
            out.push_str(&format!("<v {}>", escape(&who)));
        }
        out.push_str(&lines.join("\n"));
        out.push('\n');
    }
    out
}

/// HH:MM:SS.mmm (hours past 99 as many digits as they take).
pub fn vtt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Text as WebVTT holds it: &, < and > as character references.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(streams: &str) -> Py {
        Py::Str(format!("{{\"streams\": [{streams}], \"format\": {{}}}}"))
    }

    const H264: &str = r#"{"index": 0, "codec_type": "video", "codec_name": "h264", "codec_tag_string": "avc1", "pix_fmt": "yuv420p"}"#;
    const AAC: &str = r#"{"index": 1, "codec_type": "audio", "codec_name": "aac"}"#;

    fn plays(path: &str, ext: &str, streams_json: &str, hevc: bool) -> bool {
        plays_as_is(path, ext, streams(&probe(streams_json)).as_ref(), hevc)
    }

    #[test]
    fn what_the_browser_plays_as_it_is() {
        assert!(plays("/v/a.mp4", "mp4", &format!("{H264}, {AAC}"), false));
        assert!(plays("/v/a.MOV", "mov", &format!("{H264}, {AAC}"), false));
        assert!(plays("/v/a.m4v", "m4v", H264, false), "no sound is fine");
        // the container: mkv and avi aren't read, whatever they hold
        assert!(!plays("/v/a.mkv", "mkv", &format!("{H264}, {AAC}"), false));
        assert!(!plays("/v/a.avi", "avi", &format!("{H264}, {AAC}"), false));
        let vp9 = r#"{"codec_type": "video", "codec_name": "vp9", "pix_fmt": "yuv420p"}, {"codec_type": "audio", "codec_name": "opus"}"#;
        assert!(plays("/v/a.webm", "webm", vp9, false));
        let av1 = r#"{"codec_type": "video", "codec_name": "av1"}, {"codec_type": "audio", "codec_name": "aac"}"#;
        assert!(plays("/v/a.mp4", "mp4", av1, false));
        // H.264 at 10 bits or 4:2:2 isn't decoded
        let hi10 = r#"{"codec_type": "video", "codec_name": "h264", "pix_fmt": "yuv420p10le"}"#;
        assert!(!plays("/v/a.mp4", "mp4", hi10, false));
        // HEVC only when the browser says it plays it, and tagged hvc1 (as Safari wants)
        let hvc1 = r#"{"codec_type": "video", "codec_name": "hevc", "codec_tag_string": "hvc1"}, {"codec_type": "audio", "codec_name": "aac"}"#;
        assert!(!plays("/v/a.mov", "mov", hvc1, false));
        assert!(plays("/v/a.mov", "mov", hvc1, true));
        let hev1 = r#"{"codec_type": "video", "codec_name": "hevc", "codec_tag_string": "hev1"}"#;
        assert!(!plays("/v/a.mp4", "mp4", hev1, true));
        // sound the browsers don't decode in mp4 (a camera's PCM, AC-3)
        let pcm = format!(r#"{H264}, {{"codec_type": "audio", "codec_name": "pcm_s16le"}}"#);
        assert!(!plays("/v/a.mov", "mov", &pcm, false));
        // a cover picture isn't the picture: the first real one is
        let covered = format!(
            r#"{{"codec_type": "video", "codec_name": "mjpeg", "disposition": {{"attached_pic": 1}}}}, {H264}, {AAC}"#
        );
        assert_eq!(
            streams(&probe(&covered))
                .and_then(|s| s.picture)
                .map(|p| p.codec),
            Some("h264".to_string())
        );
        assert!(plays("/v/a.mp4", "mp4", &covered, false));
        // without ffprobe's word: by the container
        assert!(plays_as_is("/v/a.mp4", "mp4", None, false));
        assert!(!plays_as_is("/v/a.mkv", ".mkv", None, false));
        assert!(!plays_as_is("/v/a.mp4.whisper", "mp4", None, false));
        assert_eq!(streams(&Py::None), None);
        assert_eq!(streams(&Py::Str("not json".into())), None);
    }

    #[test]
    fn where_the_copy_and_the_poster_are_kept() {
        let stamp = Py::Int(1_709_368_200_000_000_000_i64.into());
        assert_eq!(
            path_for(Path::new("/c"), 7, &stamp),
            PathBuf::from("/c/web/media/7-1709368200000000000.mp4")
        );
        assert_eq!(
            poster_path_for(Path::new("/c"), 7, &Py::None),
            PathBuf::from("/c/web/media/7-0.jpg")
        );
        assert_eq!(
            stall_limit("http://127.0.0.1:5572/calls/a.mkv"),
            ["-rw_timeout", "60000000"]
        );
        assert!(stall_limit("/v/a.mkv").is_empty());
        assert_eq!(out_time_us("out_time_us=2020136"), Some(2_020_136.0));
        assert_eq!(out_time_us("out_time_ms=15"), Some(15.0));
        assert_eq!(out_time_us("out_time_us=N/A"), None);
        assert_eq!(out_time_us("progress=end"), None);
    }

    #[test]
    fn what_ffmpeg_said_last() {
        let said = b"[matroska,webm @ 0x55ebccc48780] EBML header parsing failed\n\
            [in#0 @ 0x55ebccc48680] Error opening input: Invalid data found when processing input\n\
            Error opening input file /x.mkv.\n";
        assert_eq!(
            tail(said, 300),
            "EBML header parsing failed; Error opening input: Invalid data found when processing input; \
             Error opening input file /x.mkv."
        );
        assert_eq!(tail(said, 40), "Error opening input file /x.mkv.");
        assert_eq!(tail(b"\n\n", 10), "");
        assert_eq!(tail("x".repeat(50).as_bytes(), 10), "x".repeat(10));
    }

    #[test]
    fn captions_name_who_speaks_and_escape_what_they_say() {
        let cue = |t0: f64, t1: Option<f64>, who: &str, text: &str| Cue {
            t0,
            t1,
            who: who.into(),
            text: text.into(),
        };
        let out = vtt(&[
            cue(0.0, Some(2.5), "Hina", "Tom & Jerry <b>said</b> --> go"),
            cue(3661.0004, Some(3662.9996), "A <b>", "two\n\nlines\r\nhere"),
            cue(5.0, None, "", "no end, no name"),
            cue(7.0, Some(7.0), "S1", "an end that isn't after the start"),
            cue(9.0, Some(10.0), "S2", "   "),
            cue(-1.0, Some(0.5), "Dr  Who\tsays", "before the start"),
        ]);
        assert_eq!(
            out,
            "WEBVTT\n\
             \n00:00:00.000 --> 00:00:02.500\n<v Hina>Tom &amp; Jerry &lt;b&gt;said&lt;/b&gt; --&gt; go\n\
             \n01:01:01.000 --> 01:01:03.000\n<v A &lt;b&gt;>two\nlines\nhere\n\
             \n00:00:05.000 --> 00:00:07.000\nno end, no name\n\
             \n00:00:07.000 --> 00:00:09.000\n<v S1>an end that isn't after the start\n\
             \n00:00:00.000 --> 00:00:00.500\n<v Dr Who says>before the start\n"
        );
        assert_eq!(vtt_time(360_000.25), "100:00:00.250");
        assert_eq!(vtt_time(f64::NAN), "00:00:00.000");
        assert_eq!(vtt(&[]), "WEBVTT\n");
    }

    /// ffmpeg here: a 4:3 clip in AVI (MPEG-4 Part 2 and MP3, which the browser doesn't read) made
    /// into the watching copy (H.264 and AAC, 960x720) and a poster (a JPEG). Skipped without
    /// ffmpeg and ffprobe.
    #[test]
    fn a_watching_copy_and_a_poster_are_made_by_ffmpeg() {
        let (Some(ff), Some(fp)) = (
            crate::tools::find("ffmpeg", ""),
            crate::tools::find("ffprobe", ""),
        ) else {
            eprintln!("skipped: no ffmpeg or ffprobe");
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "pytts-watching-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("clip.avi");
        let made = Command::new(&ff)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=size=1280x960:rate=10:duration=1")
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=1"])
            .args(["-c:v", "mpeg4", "-c:a", "libmp3lame", "-shortest"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        let heard = Mutex::new(Vec::new());
        let dest = dir.join("web/media/1-5.mp4");
        let copy = make("", &src.to_string_lossy(), &dest, Some(1.0), &|p| {
            heard.lock().unwrap().push(p);
        });
        let probe_of = |p: &Path| {
            let out = Command::new(&fp)
                .args(["-v", "error", "-print_format", "json", "-show_streams"])
                .arg(p)
                .output()
                .unwrap();
            pycompat::json_loads(&String::from_utf8_lossy(&out.stdout)).unwrap()
        };
        let copy = copy.unwrap_or_else(|e| panic!("{}", e.message));
        let doc = probe_of(&copy);
        let found = streams(&doc).unwrap();
        assert_eq!(
            found.picture.as_ref().map(|p| p.codec.as_str()),
            Some("h264")
        );
        assert_eq!(found.sound.as_deref(), Some("aac"));
        let Some(Py::List(items)) = crate::py::get(&doc, "streams") else {
            panic!("{doc:?}")
        };
        let size = |k: &str| crate::py::number(crate::py::get_or_none(&items[0], k));
        assert_eq!((size("width"), size("height")), (Some(960.0), Some(720.0)));
        assert!(plays_as_is(
            &copy.to_string_lossy(),
            "mp4",
            Some(&found),
            false
        ));
        assert!(!heard.lock().unwrap().is_empty(), "how far it is was said");
        assert!(!dir.join("web/media/1-5.part.mp4").exists());

        let jpg = dir.join("web/media/1-5.jpg");
        let p = poster("", &src.to_string_lossy(), &jpg, Some(1.0)).unwrap();
        assert!(std::fs::read(&p).unwrap().starts_with(b"\xff\xd8\xff"));
        // past its end, the first frame
        let late = dir.join("late.jpg");
        poster("", &src.to_string_lossy(), &late, Some(500.0)).unwrap();
        assert!(late.is_file());
        // no picture at all: why
        let sound = dir.join("sound.m4a");
        Command::new(&ff)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=1"])
            .arg(&sound)
            .status()
            .unwrap();
        let e = poster(
            "",
            &sound.to_string_lossy(),
            &dir.join("none.jpg"),
            Some(1.0),
        )
        .unwrap_err();
        assert!(e.message.starts_with("no poster: "), "{}", e.message);
        let e = make(
            "",
            &sound.to_string_lossy(),
            &dir.join("none.mp4"),
            None,
            &|_| {},
        )
        .unwrap_err();
        assert!(e.message.contains("can't make the video"), "{}", e.message);
        assert!(!dir.join("none.part.mp4").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
