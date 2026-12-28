//! A stopped recording (or one a crash cut off) put together: one ordinary file that any player opens.
//!
//! The leading picture and all sound mixed come first and are marked as the ones to play, so whatever reads the file
//! sees one video with one sound; after them each other picture and each sound, as its own track with its own name.
//! Pictures are copied as they were recorded; sound is put on the computer's clock ([`crate::sound::aligned`]).

use std::io::{BufReader, BufWriter, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::sound;
use crate::source::Kind;
use crate::take::{Journal, main_picture};

/// Tracks shorter than this have nothing to show.
const SHORTEST: f64 = 0.05;

/// The start and the length ffmpeg reads in a file (either may be missing), and whether it has a picture that opens.
pub fn times(ffmpeg: &str, file: &Path) -> (Option<f64>, Option<f64>, bool) {
    let said = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
        .unwrap_or_default();
    let mut start = None;
    let mut long = None;
    for l in said.lines() {
        let Some(l) = l.trim().strip_prefix("Duration: ") else {
            continue;
        };
        for (i, part) in l.split(", ").enumerate() {
            if i == 0 {
                long = clock(part);
            } else if let Some(s) = part.strip_prefix("start: ") {
                start = s.trim().parse().ok();
            }
        }
    }
    (start, long, said.contains("Video:"))
}

/// `01:02:03.45`
fn clock(t: &str) -> Option<f64> {
    let mut out = 0.0;
    for p in t.trim().split(':') {
        out = out * 60.0 + p.parse::<f64>().ok()?;
    }
    Some(out)
}

/// The last moment in a file that was cut short (nothing says how long it is).
fn read_length(ffmpeg: &str, file: &Path) -> Option<f64> {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-nostats", "-progress", "pipe:1", "-i"])
        .arg(file)
        .args(["-map", "0:v:0", "-c", "copy", "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("out_time="))
        .filter_map(clock)
        .next_back()
}

struct Picture {
    /// Its place among the journal's tracks.
    track: usize,
    /// (file, when it starts, when it ends)
    parts: Vec<(PathBuf, f64, f64)>,
}

struct Sound {
    track: usize,
    pieces: Vec<sound::Piece>,
    channels: u16,
    pcm: PathBuf,
}

/// What came out.
#[derive(Debug, Clone)]
pub struct Made {
    pub file: PathBuf,
    /// `mp4`, or `m4a` with no picture
    pub ext: &'static str,
    pub seconds: f64,
}

fn quoted(p: &Path) -> String {
    p.to_string_lossy().replace('\'', "'\\''")
}

/// One file from the tracks in `folder`, made there; `far` is told how far it is (0 to 1).
pub fn put_together(
    ffmpeg: &str,
    folder: &Path,
    j: &Journal,
    far: &dyn Fn(f64),
) -> Result<Made, String> {
    let mut pictures = Vec::new();
    let mut sounds = Vec::new();
    let mut end: f64 = 0.0;
    for (i, t) in j.tracks.iter().enumerate() {
        if t.source.kind.is_picture() {
            let mut parts = Vec::new();
            for p in &t.pieces {
                let file = folder.join(&p.file);
                let (start, long, opens) = times(ffmpeg, &file);
                if !opens {
                    continue;
                }
                let own = start.unwrap_or(0.0);
                let long = long
                    .map(|l| {
                        if file.extension().is_some_and(|e| e == "mkv") {
                            l - own // (Matroska's length counts from 0)
                        } else {
                            l
                        }
                    })
                    .or_else(|| read_length(ffmpeg, &file))
                    .unwrap_or(0.0);
                let at = p.at.unwrap_or(own).max(0.0);
                end = end.max(at + long);
                parts.push((file, at, at + long));
            }
            if !parts.is_empty() {
                pictures.push(Picture { track: i, parts });
            }
        } else {
            let pieces: Vec<sound::Piece> = t
                .pieces
                .iter()
                .filter_map(|p| sound::piece(&folder.join(&p.file)))
                .collect();
            for p in &pieces {
                end = end.max(p.at + p.frames as f64 / f64::from(sound::RATE) * p.pace);
            }
            if let Some(ch) = pieces.iter().map(|p| p.channels.min(2)).max() {
                sounds.push(Sound {
                    track: i,
                    pieces,
                    channels: ch,
                    pcm: folder.join(format!("aligned-{i:02}.pcm")),
                });
            }
        }
    }
    // (a crash loses the last seconds of `seconds`; a picture that stood still ends before the recording did)
    let seconds = if j.stopped {
        j.seconds
    } else {
        end.max(j.seconds)
    };
    if (pictures.is_empty() && sounds.is_empty()) || seconds < SHORTEST {
        return Err("Nothing was recorded.".into());
    }
    let lead = main_picture(j);
    pictures.sort_by_key(|p| (Some(p.track) != lead, p.track));

    for (n, s) in sounds.iter().enumerate() {
        let out = std::fs::File::create(&s.pcm).map_err(|e| full(&e))?;
        sound::aligned(
            &s.pieces,
            s.channels,
            seconds,
            &mut BufWriter::with_capacity(1 << 20, out),
        )
        .map_err(|e| full(&e))?;
        far(0.4 * (n + 1) as f64 / sounds.len() as f64);
    }

    let ext = if pictures.is_empty() { "m4a" } else { "mp4" };
    let out = folder.join(format!("out.{ext}"));
    let args = args(folder, j, &pictures, &sounds, seconds, &out)?;
    let mut child = Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg can't be started: {e}"))?;
    let err = child.stderr.take();
    let said = std::thread::spawn(move || {
        let mut t = Vec::new();
        if let Some(mut e) = err {
            let _ = e.read_to_end(&mut t);
        }
        String::from_utf8_lossy(&t).into_owned()
    });
    if let Some(o) = child.stdout.take() {
        use std::io::BufRead;
        for l in BufReader::new(o).lines().map_while(Result::ok) {
            if let Some(t) = l.strip_prefix("out_time=").and_then(clock) {
                far(0.4 + 0.6 * (t / seconds).clamp(0.0, 1.0));
            }
        }
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    let said = said.join().unwrap_or_default();
    for s in &sounds {
        let _ = std::fs::remove_file(&s.pcm);
    }
    if !ok {
        let _ = std::fs::remove_file(&out);
        let last = said
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ffmpeg stopped");
        return Err(format!(
            "The tracks couldn't be put together: {}",
            last.trim()
        ));
    }
    far(1.0);
    Ok(Made {
        file: out,
        ext,
        seconds,
    })
}

fn full(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::StorageFull {
        "The disk is full. Make room, then try again: everything recorded is still there.".into()
    } else {
        format!("The sound couldn't be written: {e}")
    }
}

/// A track's name in the file: its kind, then what it was, as one text, because players and tools keep a track's
/// `handler_name` and lose its title.
pub fn label(kind: Kind, name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("{}: {}", kind.as_str(), clean.trim())
}

fn args(
    folder: &Path,
    j: &Journal,
    pictures: &[Picture],
    sounds: &[Sound],
    seconds: f64,
    out: &Path,
) -> Result<Vec<String>, String> {
    let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let mut a = v(&[
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
        "-y",
    ]);
    for (n, p) in pictures.iter().enumerate() {
        let list = folder.join(format!("pictures-{n:02}.ffconcat"));
        let mut text = String::from("ffconcat version 1.0\n");
        for (k, (file, at, to)) in p.parts.iter().enumerate() {
            let next = p.parts.get(k + 1).map_or(*to, |x| x.1);
            // (the picture stands still until the next piece)
            text.push_str(&format!(
                "file '{}'\nduration {:.6}\n",
                quoted(file),
                (next - at).max(0.001)
            ));
        }
        std::fs::write(&list, text).map_err(|e| full(&e))?;
        a.extend(v(&[
            "-itsoffset",
            &format!("{:.6}", p.parts[0].1),
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            &list.to_string_lossy(),
        ]));
    }
    for s in sounds {
        a.extend(v(&[
            "-f",
            "s16le",
            "-ar",
            &sound::RATE.to_string(),
            "-ac",
            &s.channels.to_string(),
            "-i",
            &s.pcm.to_string_lossy(),
        ]));
    }
    let first = pictures.len();
    let mixed = sounds.len() > 1;
    if mixed {
        let mut f = String::new();
        for (n, _) in sounds.iter().enumerate() {
            f.push_str(&format!(
                "[{}:a]aformat=channel_layouts=stereo[s{n}];",
                first + n
            ));
        }
        for n in 0..sounds.len() {
            f.push_str(&format!("[s{n}]"));
        }
        f.push_str(&format!(
            "amix=inputs={}:normalize=0,alimiter=limit=0.95:level=0[mix]",
            sounds.len()
        ));
        a.extend(v(&["-filter_complex", &f]));
    }
    let (mut vi, mut ai) = (0, 0);
    let mut name = |a: &mut Vec<String>, picture: bool, label: &str| {
        let (k, n) = if picture {
            vi += 1;
            ("v", vi - 1)
        } else {
            ai += 1;
            ("a", ai - 1)
        };
        a.extend(v(&[
            &format!("-metadata:s:{k}:{n}"),
            &format!("handler_name={label}"),
            &format!("-disposition:{k}:{n}"),
            if n == 0 { "default" } else { "0" },
        ]));
    };
    let of = |t: usize| label(j.tracks[t].source.kind, &j.tracks[t].source.name);
    for (n, p) in pictures.iter().enumerate() {
        a.extend(v(&["-map", &format!("{n}:v:0")]));
        name(&mut a, true, &of(p.track));
        if n == 0 && mixed {
            a.extend(v(&["-map", "[mix]"]));
            name(&mut a, false, "mix: Everything");
        }
    }
    if pictures.is_empty() && mixed {
        a.extend(v(&["-map", "[mix]"]));
        name(&mut a, false, "mix: Everything");
    }
    for (n, s) in sounds.iter().enumerate() {
        a.extend(v(&["-map", &format!("{}:a:0", first + n)]));
        name(&mut a, false, &of(s.track));
    }
    a.extend(v(&["-c:v", "copy", "-c:a", "aac", "-b:a", "128k"]));
    if !j.name.trim().is_empty() {
        a.extend(v(&["-metadata", &format!("title={}", j.name.trim())]));
    }
    a.extend(v(&[
        "-metadata",
        &format!("creation_time={}", utc(j.began)),
        "-t",
        &format!("{seconds:.3}"),
        "-movflags",
        "+faststart",
        "-f",
        "mp4",
        &out.to_string_lossy(),
    ]));
    Ok(a)
}

/// `2026-12-27T14:40:58Z`
pub fn utc(t: f64) -> String {
    let secs = t.max(0.0) as i64;
    let (days, s) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read() {
        assert_eq!(clock("01:02:03.50"), Some(3723.5));
        assert_eq!(clock("N/A"), None);
        assert_eq!(utc(1_798_382_458.0), "2026-12-27T14:40:58Z");
    }
}
