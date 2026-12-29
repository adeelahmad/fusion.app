//! Files coming from phones and tablets, in pieces (ADR-139), and the recordings among them (ADR-157).
//!
//! `<home>/from-devices/.parts/<digest>` grows until its last piece; then the file is in `from-devices/<day>/` and
//! `.parts/<digest>.json` ([`Came`]) says where, so an end that's sent twice, because its answer was lost, adds nothing
//! twice.
//!
//! A recording's last piece also says the checksum of the whole (`sha`), when it began (`began`, seconds since 1970) and
//! what's known of it (`about`). Only a file with that very checksum is taken: the device deletes its own on our word.
//! It arrives as it was recorded, sound as ADTS frames or video as MP4 fragments, and is put in an ordinary container
//! after the answer ([`settle`]: nothing is encoded again). When Fusion stops in the middle of that, it's done at the
//! next start ([`Incoming::unfinished`]).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::phones::{ADDED, digest, file_name, free_place, lock};

/// What came is remembered for this long.
const REMEMBERED: Duration = Duration::from_secs(30 * 24 * 3600);
/// The most names and gaps taken with a recording.
const MOST: usize = 200;

type Refused = (StatusCode, String);

/// A stretch that isn't in the recording, or not all of it: `why` is paused, interrupted, protected or cut.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Gap {
    at: f64,
    lasted: f64,
    why: String,
}

/// What a device says of its recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    /// iPhone, iPad or Apple Watch.
    on: String,
    /// sound, camera or screen.
    how: String,
    agreed: Vec<String>,
    gaps: Vec<Gap>,
}

/// The end of a recording.
#[derive(Clone, Debug)]
pub struct End {
    pub sum: String,
    pub began: f64,
    pub about: About,
}

/// A file that came whole.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Came {
    #[serde(skip)]
    note: PathBuf,
    pub path: PathBuf,
    #[serde(default)]
    began: f64,
    /// A recording's own; a file's is empty.
    #[serde(default)]
    pub about: Option<About>,
    /// In the catalogue, with nothing left to do.
    #[serde(default)]
    pub done: bool,
}

/// A piece of a file.
#[derive(Clone, Copy, Debug)]
pub struct Piece<'a> {
    /// The device's id, and its own name for this file.
    pub phone: &'a str,
    pub up: &'a str,
    pub from: u64,
    pub name: &'a str,
    pub bytes: &'a [u8],
    pub last: bool,
}

/// The moving part of a Live Photo comes as `<the photo's name>.live.mov` (`fusion_phone::roll`): its name beside the
/// photo, in a folder of its own, so that it isn't one more video in the library.
fn live_part(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    let photo = stem.strip_suffix(".live").filter(|s| !s.is_empty())?;
    ["mov", "mp4"]
        .contains(&ext.to_lowercase().as_str())
        .then(|| format!("{photo}.{ext}"))
}

impl Came {
    /// It belongs to a photo: nothing is made of it.
    pub fn moves(&self) -> bool {
        self.path
            .parent()
            .is_some_and(|d| d.ends_with(fusion_gallery::api::APART))
    }
}

pub struct Incoming {
    dir: PathBuf,
    /// The checksums of the files that are coming, each up to where. So the end of a long one is answered at once.
    /// Held over each piece: two of one file never cross.
    sums: Mutex<HashMap<String, (u64, Sha256)>>,
}

fn lost(p: &Path, e: &std::io::Error) -> Refused {
    let status = if e.kind() == std::io::ErrorKind::StorageFull {
        StatusCode::INSUFFICIENT_STORAGE
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    (status, format!("{}: {e}", p.display()))
}

fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The checksum of a file's first `len` bytes.
fn sum_to(p: &Path, len: u64) -> std::io::Result<Sha256> {
    let mut h = Sha256::new();
    std::io::copy(&mut File::open(p)?.take(len), &mut h)?;
    Ok(h)
}

fn time(began: f64) -> Option<SystemTime> {
    // (after 2001 and before 2100: anything else is a clock that isn't set)
    (978_307_200.0..4_102_444_800.0)
        .contains(&began)
        .then(|| SystemTime::UNIX_EPOCH + Duration::from_secs_f64(began))
}

impl Came {
    pub(crate) fn write(&self) -> Result<(), Refused> {
        let text = serde_json::to_string(self).unwrap_or_default();
        fusion_mcp::settings::write_atomic(&self.note, &text, true)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
    }

    fn read(note: &Path) -> Option<Came> {
        let mut c: Came = serde_json::from_slice(&fs::read(note).ok()?).ok()?;
        c.note = note.to_path_buf();
        Some(c)
    }

    /// Nothing is left to do for it.
    pub fn finished(&mut self) {
        self.done = true;
        if let Err((_, why)) = self.write() {
            eprintln!("a recording from a device: {why}");
        }
    }

    /// The recording's own facts, under `recorded`.
    pub fn facts(&self) -> Value {
        let mut set = Map::new();
        if let Some(a) = &self.about {
            for (k, v) in [("recorded.on", &a.on), ("recorded.how", &a.how)] {
                if !v.is_empty() {
                    set.insert(k.into(), json!(v));
                }
            }
            if !a.agreed.is_empty() {
                set.insert("recorded.agreed".into(), json!(a.agreed));
            }
            if !a.gaps.is_empty() {
                set.insert("recorded.gaps".into(), json!(a.gaps));
            }
        }
        json!({ "set": set })
    }
}

/// What a device says of a recording, kept to what's expected: it's written into the catalogue.
pub fn about(text: &str) -> About {
    let a: About = serde_json::from_str(text).unwrap_or_default();
    let known = |v: String, of: &[&str]| {
        if of.contains(&v.as_str()) {
            v
        } else {
            String::new()
        }
    };
    About {
        on: a
            .on
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect::<String>()
            .trim()
            .into(),
        how: known(a.how, &["sound", "camera", "screen"]),
        agreed: a
            .agreed
            .iter()
            .map(|n| {
                let n: String = n.chars().filter(|c| !c.is_control()).take(120).collect();
                n.trim().to_string()
            })
            .filter(|n| !n.is_empty())
            .take(MOST)
            .collect(),
        gaps: a
            .gaps
            .into_iter()
            .filter(|g| g.at.is_finite() && g.lasted.is_finite())
            .map(|g| Gap {
                why: known(g.why, &["paused", "interrupted", "protected", "cut"]),
                ..g
            })
            .filter(|g| !g.why.is_empty())
            .take(MOST)
            .collect(),
    }
}

impl Incoming {
    pub fn new(home: &Path) -> Incoming {
        Incoming {
            dir: home.join(ADDED),
            sums: Mutex::default(),
        }
    }

    fn parts(&self) -> PathBuf {
        self.dir.join(".parts")
    }

    /// Keep a piece. None: more is to come; else the whole file, in its place.
    pub fn keep(&self, p: &Piece<'_>, end: Option<&End>) -> Result<Option<Came>, Refused> {
        if p.up.is_empty() || p.up.len() > 64 || !p.up.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err((StatusCode::BAD_REQUEST, "up: letters and digits".into()));
        }
        let mut sums = lock(&self.sums);
        let parts = self.parts();
        fs::create_dir_all(&parts).map_err(|e| lost(&parts, &e))?;
        let key = digest(&format!("{} {}", p.phone, p.up));
        let part = parts.join(&key);
        let note = parts.join(format!("{key}.json"));
        if p.last
            && let Some(came) = Came::read(&note)
        {
            // (its answer was lost, and the device sent the end again, or all of it)
            let _ = fs::remove_file(&part);
            sums.remove(&key);
            return Ok(Some(came));
        }
        let mut f = File::options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&part)
            .map_err(|e| lost(&part, &e))?;
        let have = f.metadata().map_err(|e| lost(&part, &e))?.len();
        if p.from > have {
            return Err((
                StatusCode::CONFLICT,
                "A piece of this file is missing. Send it again.".into(),
            ));
        }
        let so_far = match sums.remove(&key) {
            _ if p.from == 0 => Some(Sha256::new()),
            Some((at, h)) if at == p.from => Some(h),
            _ => None,
        };
        // (a piece sent twice, because its answer was lost, takes the same place)
        f.set_len(p.from)
            .and_then(|()| f.seek(SeekFrom::Start(p.from)))
            .and_then(|_| f.write_all(p.bytes))
            .map_err(|e| lost(&part, &e))?;
        if !p.last {
            if let Some(mut h) = so_far {
                h.update(p.bytes);
                sums.insert(key, (p.from + p.bytes.len() as u64, h));
            }
            return Ok(None);
        }
        f.sync_all().map_err(|e| lost(&part, &e))?;
        drop(f);
        if let Some(end) = end {
            let mut h = match so_far {
                Some(h) => h,
                None => sum_to(&part, p.from).map_err(|e| lost(&part, &e))?,
            };
            sums.insert(key.clone(), (p.from, h.clone()));
            h.update(p.bytes);
            if !hex(h).eq_ignore_ascii_case(&end.sum) {
                let _ = fs::remove_file(&part);
                sums.remove(&key);
                return Err((
                    StatusCode::CONFLICT,
                    "This recording didn't arrive as it was sent. It will be sent again.".into(),
                ));
            }
        }
        let began = end.and_then(|e| time(e.began));
        let (day, _) =
            fusion_server::capture::file_name(began.unwrap_or_else(SystemTime::now), "x");
        let mut dir = self.dir.join(day);
        let live = live_part(p.name);
        if live.is_some() {
            dir.push(fusion_gallery::api::APART);
        }
        fs::create_dir_all(&dir).map_err(|e| lost(&dir, &e))?;
        let to = free_place(&dir, &file_name(live.as_deref().unwrap_or(p.name)));
        let came = Came {
            note,
            path: to.clone(),
            began: began.and(end).map_or(0.0, |e| e.began),
            about: end.map(|e| e.about.clone()),
            done: false,
        };
        fs::rename(&part, &to).map_err(|e| lost(&to, &e))?;
        // (without its note it would be a file nobody knows of: the device keeps its own and sends it again)
        came.write().inspect_err(|_| drop(fs::rename(&to, &part)))?;
        sums.remove(&key);
        Ok(Some(came))
    }

    /// The recordings that came and weren't seen to, because Fusion stopped. Notes of what came long ago go.
    pub fn unfinished(&self) -> Vec<Came> {
        let mut all = Vec::new();
        for f in fs::read_dir(self.parts()).into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let old = f
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d > REMEMBERED);
            match Came::read(&p) {
                Some(c) if c.about.is_some() && !c.done && c.path.exists() => all.push(c),
                _ if old => drop(fs::remove_file(&p)),
                _ => {}
            }
        }
        all
    }
}

/// Put a recording in the container everything plays: `.aac` becomes `.m4a`, and a video in fragments one with its index
/// at the front. Nothing is encoded again. With no ffmpeg, or when it fails, the recording stays as it came: Fusion reads
/// that too.
pub fn settle(came: &mut Came, ffmpeg: &str) -> Result<(), String> {
    let from = came.path.clone();
    let ext = from
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let (format, to_ext) = match ext.as_str() {
        "aac" => ("aac", "m4a"),
        "mp4" => ("mp4", "mp4"),
        _ => return Ok(()),
    };
    let work = came.note.with_extension(format!("new.{to_ext}"));
    let made = remux(ffmpeg, &from, format, &work, came.began);
    if let Err(why) = made {
        let _ = fs::remove_file(&work);
        return Err(why);
    }
    let said = |e: std::io::Error| e.to_string();
    if to_ext == ext {
        // (the note says the same place before and after)
        fs::rename(&work, &from).map_err(said)?;
    } else {
        let dir = from.parent().unwrap_or(Path::new("."));
        let name = from
            .with_extension(to_ext)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let to = free_place(dir, &name);
        fs::rename(&work, &to).map_err(said)?;
        came.path = to;
        // (what came goes once the note says where the new one is)
        came.write().map_err(|(_, why)| why)?;
        fs::remove_file(&from).map_err(said)?;
    }
    if let Some(t) = time(came.began) {
        let _ = File::options()
            .write(true)
            .open(&came.path)
            .and_then(|f| f.set_modified(t));
    }
    Ok(())
}

fn remux(ffmpeg: &str, from: &Path, format: &str, to: &Path, began: f64) -> Result<(), String> {
    let mut c = Command::new(ffmpeg);
    c.args(["-v", "error", "-nostdin", "-y", "-f", format, "-i"])
        .arg(from)
        .args(["-map", "0:v?", "-map", "0:a?", "-c", "copy"])
        .args(["-movflags", "+faststart"]);
    if time(began).is_some() {
        c.arg("-metadata").arg(format!(
            "creation_time={}",
            fusion_flow::waits::rfc3339(began)
        ));
    }
    let out = c
        .arg(to)
        .env("PATH", fusion_reads::tools::path())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{ffmpeg}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.trim().chars().take(300).collect());
    }
    // (a file much smaller than what came lost something on the way)
    let len = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    if len(to) < len(from) / 10 * 8 {
        return Err("ffmpeg left something out".into());
    }
    File::open(to)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-incoming-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn piece<'a>(up: &'a str, from: u64, bytes: &'a [u8], last: bool) -> Piece<'a> {
        Piece {
            phone: "p1",
            up,
            from,
            name: "a.txt",
            bytes,
            last,
        }
    }

    fn end(all: &[u8]) -> End {
        let mut h = Sha256::new();
        h.update(all);
        End {
            sum: hex(h),
            began: 1_798_000_000.0,
            about: about(
                r#"{"on":"iPhone","how":"sound","agreed":[" Sana ",""],"gaps":[{"at":3,"lasted":2,"why":"paused"},{"why":"x"}],"over":true}"#,
            ),
        }
    }

    #[test]
    fn a_file_comes_in_pieces_and_once() {
        let d = home("pieces");
        let i = Incoming::new(&d);
        let keep = |from, last, b: &[u8]| i.keep(&piece("u1", from, b, last), None);
        assert!(keep(0, false, b"one ").unwrap().is_none());
        assert!(keep(9, true, b"lost").is_err(), "a piece is missing");
        // (sent again after a lost answer)
        assert!(keep(0, false, b"one ").unwrap().is_none());
        let at = keep(4, true, b"two").unwrap().unwrap().path;
        assert_eq!(fs::read(&at).unwrap(), b"one two");
        assert!(at.starts_with(d.join(ADDED)));
        assert_eq!(
            keep(4, true, b"two").unwrap().unwrap().path,
            at,
            "told twice"
        );
        let again = i.keep(&piece("u2", 0, b"x", true), None).unwrap().unwrap();
        assert_ne!(again.path, at, "another of the same name is kept beside it");
        assert!(i.keep(&piece("../u", 0, b"", true), None).is_err());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_live_photo_s_video_goes_beside_it() {
        let d = home("live");
        let i = Incoming::new(&d);
        let keep = |up, name| {
            let p = Piece {
                name,
                ..piece(up, 0, b"x", true)
            };
            i.keep(&p, None).unwrap().unwrap()
        };
        let photo = keep("p1", "2026-01-31 10.10.10 IMG_1.HEIC");
        let video = keep("p2", "2026-01-31 10.10.10 IMG_1.live.MOV");
        assert!(video.moves() && !photo.moves());
        assert_eq!(video.path.file_stem(), photo.path.file_stem());
        assert_eq!(
            video.path.parent().and_then(std::path::Path::parent),
            photo.path.parent()
        );
        assert!(!keep("p3", "A concert.live.pdf").moves());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_recording_is_taken_only_as_it_was_sent() {
        let d = home("sum");
        let i = Incoming::new(&d);
        let e = end(b"one two");
        i.keep(&piece("r1", 0, b"one ", false), None).unwrap();
        assert!(i.keep(&piece("r1", 4, b"twX", true), Some(&e)).is_err());
        assert!(
            i.keep(&piece("r1", 4, b"two", true), Some(&e)).is_err(),
            "from the start again"
        );
        i.keep(&piece("r1", 0, b"one ", false), None).unwrap();
        // (Fusion was started again meanwhile: what came is read once more)
        let i = Incoming::new(&d);
        i.keep(&piece("r1", 4, b"tw", false), None).unwrap();
        let came = i
            .keep(&piece("r1", 6, b"o", true), Some(&e))
            .unwrap()
            .unwrap();
        assert!(
            came.path.to_string_lossy().contains("2026-12-23"),
            "{came:?}"
        );
        assert_eq!(
            came.facts(),
            json!({"set": {"recorded.on": "iPhone", "recorded.how": "sound", "recorded.agreed": ["Sana"],
                "recorded.gaps": [{"at": 3.0, "lasted": 2.0, "why": "paused"}]}})
        );
        let mut left = i.unfinished();
        assert_eq!(left.len(), 1);
        left[0].finished();
        assert!(i.unfinished().is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_recording_in_parts_becomes_an_ordinary_one() {
        let Some(ff) = fusion_reads::tools::find("ffmpeg", "") else {
            return;
        };
        let d = home("settle");
        let make = |args: &[&str], to: &Path| {
            let ok = Command::new(&ff)
                .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
                .args(args)
                .arg(to)
                .status()
                .unwrap()
                .success();
            assert!(ok, "{args:?}");
        };
        let sound = d.join("s.aac");
        make(&["sine=duration=2", "-c:a", "aac", "-f", "adts"], &sound);
        let one = fs::read(&sound).unwrap();
        // two parts, one after the other, the second cut in the middle of a frame as a crash leaves it
        let both = [one.as_slice(), &one[..one.len() - 7]].concat();
        let film = d.join("f.mp4");
        make(
            &[
                "testsrc=duration=2:size=64x64",
                "-c:v",
                "libx264",
                "-g",
                "10",
                "-movflags",
                "+frag_keyframe+empty_moov+default_base_moof",
            ],
            &film,
        );
        let i = Incoming::new(&d);
        for (up, name, all) in [
            ("s", "Talk.aac", both),
            ("f", "Film.mp4", fs::read(&film).unwrap()),
        ] {
            let p = Piece {
                name,
                ..piece(up, 0, &all, true)
            };
            let mut came = i.keep(&p, Some(&end(&all))).unwrap().unwrap();
            settle(&mut came, &ff).unwrap();
            let out = Command::new(&ff)
                .arg("-i")
                .arg(&came.path)
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(said.contains("2026-12-23T"), "when it began: {said}");
            assert!(
                said.contains(if up == "s" {
                    "Duration: 00:00:04"
                } else {
                    "Duration: 00:00:02"
                }),
                "{said}"
            );
            assert_eq!(
                came.path.extension().unwrap(),
                if up == "s" { "m4a" } else { "mp4" }
            );
            assert_eq!(
                fs::read_dir(came.path.parent().unwrap()).unwrap().count(),
                if up == "s" { 1 } else { 2 }
            );
            assert_eq!(
                i.unfinished()
                    .iter()
                    .filter(|c| c.path == came.path)
                    .count(),
                1
            );
        }
        fs::remove_dir_all(d).unwrap();
    }
}
