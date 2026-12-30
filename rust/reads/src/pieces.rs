//! A video in short pieces (HLS), made as it's watched (ADR-212): a long one starts within a second or two, jumps
//! anywhere, and turns its picture down on a weak connection instead of stopping.
//!
//! FFmpeg makes the pieces, one run for each quality being watched: it starts at the piece asked for, goes on a little
//! ahead of the viewer and then waits, since nobody reads what it writes until the next piece is wanted. The pieces
//! stay in memory (`ROOM`, the oldest go first): nothing is written to the disk. The playlists say every piece's
//! length up front, so the player can ask for any of them.

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fusion_config::Result;

use crate::api::Reply;
use crate::db;

/// Seconds in a piece.
const LONG: f64 = 6.0;
/// The most the pieces kept may take, all videos together.
const ROOM: usize = 64 << 20;
/// How many pieces a run makes ahead of the one last asked for.
const AHEAD: usize = 4;
/// A piece this close after the next one is waited for; a farther one starts a run of its own.
const NEAR: usize = 2;
/// How many runs of FFmpeg there are at once.
const RUNS: usize = 3;
/// A run nobody asks anything of ends after this long.
const IDLE: Duration = Duration::from_secs(60);
/// How long a piece may take.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long a failure is told again before it's tried again.
const SORE: Duration = Duration::from_secs(10);
/// The time stamps begin here, not at 0: the first pictures may be decoded a moment before they're shown.
const BASE: f64 = 2.0;
/// Time stamps in a piece are 33 bits of 1/90000 s: a video longer than this isn't cut.
const LONGEST: f64 = 90_000.0;
/// Films looked at lately.
const KNOWN: usize = 32;

const PACKET: usize = 188;
const PICTURE_PID: u16 = 0x100;

/// A quality: its name in the addresses (its height), the box its picture fits, and the most it takes (kbit/s).
#[derive(Debug, PartialEq)]
pub struct Level {
    name: u32,
    wide: u32,
    high: u32,
    picture: u32,
    sound: u32,
}

const LEVELS: [Level; 4] = [
    Level {
        name: 240,
        wide: 426,
        high: 240,
        picture: 300,
        sound: 48,
    },
    Level {
        name: 480,
        wide: 854,
        high: 480,
        picture: 1100,
        sound: 96,
    },
    Level {
        name: 720,
        wide: 1280,
        high: 720,
        picture: 2800,
        sound: 128,
    },
    Level {
        name: 1080,
        wide: 1920,
        high: 1080,
        picture: 5000,
        sound: 128,
    },
];

/// A video, as FFmpeg says it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Film {
    /// A path, or an address on this computer (rclone serve's).
    src: String,
    /// The source and the state of its file: another version of it is another film.
    key: String,
    seconds: f64,
    wide: u32,
    high: u32,
    rate: (u32, u32),
    sound: bool,
}

impl Film {
    fn count(&self) -> usize {
        // (a last piece shorter than a quarter of a second goes with the one before)
        (((self.seconds - 0.25) / LONG).ceil() as usize).max(1)
    }

    fn length(&self, n: usize) -> f64 {
        if n + 1 < self.count() {
            LONG
        } else {
            self.seconds - n as f64 * LONG
        }
    }

    /// The qualities smaller than the video, and the first that holds it whole.
    fn levels(&self) -> &'static [Level] {
        let whole = LEVELS
            .iter()
            .position(|l| self.wide <= l.wide && self.high <= l.high)
            .unwrap_or(LEVELS.len() - 1);
        &LEVELS[..=whole]
    }

    fn size(&self, l: &Level) -> (u32, u32) {
        let (w, h) = (f64::from(self.wide), f64::from(self.high));
        let by = (f64::from(l.wide) / w).min(f64::from(l.high) / h).min(1.0);
        let even = |x: f64| ((x * by / 2.0).floor() as u32 * 2).max(2);
        (even(w), even(h))
    }
}

/// Whether a video this long can be cut.
pub fn fits(seconds: Option<f64>) -> bool {
    seconds.is_some_and(|d| d.is_finite() && d > 0.0 && d < LONGEST)
}

/// `00:01:02.50` in seconds.
fn clock(t: &str) -> Option<f64> {
    t.trim().split(':').try_fold(0.0, |all, part| {
        Some(all * 60.0 + part.parse::<f64>().ok()?)
    })
}

/// Pictures a second to give out: as in the video up to 30, half of a faster one.
fn rate(pictures: Option<f64>, steps: Option<f64>) -> (u32, u32) {
    // (the steps are the clock of a video whose pictures come unevenly; some files say thousands)
    let mut r = steps
        .filter(|r| (5.0..=121.0).contains(r))
        .or(pictures)
        .filter(|r| r.is_finite())
        .unwrap_or(30.0);
    while r > 31.0 {
        r /= 2.0;
    }
    let r = r.max(5.0);
    let whole = r.ceil();
    if (whole * 1000.0 / 1001.0 - r).abs() < 0.01 {
        (whole as u32 * 1000, 1001)
    } else {
        ((r * 100.0).round() as u32, 100)
    }
}

/// Seconds, width, height, pictures a second (over, under), and whether it has sound.
type Told = (f64, u32, u32, (u32, u32), bool);

/// What `ffmpeg -i` prints, read: the length, and the first picture that isn't a cover.
fn told(text: &str) -> Option<Told> {
    let mut seconds = None;
    let mut picture: Option<(u32, u32, (u32, u32))> = None;
    let mut sound = false;
    let mut turned = false;
    // (the picture's own lines go on until the next stream)
    let mut within = false;
    for line in text.lines().map(str::trim) {
        if let Some(d) = line.strip_prefix("Duration: ") {
            seconds = seconds.or_else(|| clock(d.split(',').next()?));
        } else if line.starts_with("Stream #") {
            within = false;
            if line.contains(": Audio: ") {
                sound = true;
            } else if picture.is_none()
                && !line.contains("(attached pic)")
                && let Some((_, about)) = line.split_once(": Video: ")
            {
                let size = about.split([',', ' ']).find_map(|w| {
                    let (a, b) = w.split_once('x')?;
                    let (a, b) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
                    (a > 0 && b > 0).then_some((a, b))
                });
                let number = |unit: &str| {
                    about.split(',').find_map(|w| {
                        w.trim()
                            .split(" (")
                            .next()?
                            .strip_suffix(unit)?
                            .parse()
                            .ok()
                    })
                };
                if let Some((w, h)) = size {
                    picture = Some((w, h, rate(number(" fps"), number(" tbr"))));
                    within = true;
                }
            }
        } else if within && line.starts_with("displaymatrix: rotation of ") {
            turned = line
                .split_whitespace()
                .nth(3)
                .and_then(|d| d.parse::<f64>().ok())
                .is_some_and(|d| (d.abs() - 90.0).abs() < 1.0);
        }
    }
    let (w, h, r) = picture?;
    let (w, h) = if turned { (h, w) } else { (w, h) };
    Some((seconds?, w, h, r, sound))
}

static SEEN: Mutex<Vec<Arc<Film>>> = Mutex::new(Vec::new());

/// Forgets every video and its pieces, and stops who makes them: the vault is locked, and one of them may be from there.
pub fn forget() {
    SEEN.lock().unwrap_or_else(PoisonError::into_inner).clear();
    let mut h = hall();
    let ids: Vec<u64> = h.runs.iter().map(|r| r.id).collect();
    for id in ids {
        h.stop(id);
    }
    h.kept.clear();
    h.failed.clear();
    h.size = 0;
    drop(h);
    NEWS.notify_all();
}

/// Look at a video: `stamp` tells one state of its file from another.
fn film(ffmpeg: &str, src: &str, stamp: &str) -> Result<Arc<Film>> {
    let key = format!("{stamp} {src}");
    let seen = || SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(f) = seen().iter().find(|f| f.key == key) {
        return Ok(f.clone());
    }
    let served = crate::vault::served(src)?;
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner"])
        .args(crate::watching::stall_limit(served.source()))
        .arg("-i")
        .arg(served.source())
        .env("PATH", crate::tools::path());
    let (_, _, said) = crate::watching::run_for(&mut cmd, PATIENCE).map_err(db::value_error)?;
    let said = String::from_utf8_lossy(&said);
    let Some((seconds, wide, high, rate, sound)) = told(&said).filter(|t| fits(Some(t.0))) else {
        return Err(db::value_error(
            "this video can't be sent in pieces: its length or its picture can't be read",
        ));
    };
    let f = Arc::new(Film {
        src: src.to_string(),
        key,
        seconds,
        wide,
        high,
        rate,
        sound,
    });
    let mut l = seen();
    if l.len() >= KNOWN {
        l.remove(0);
    }
    l.push(f.clone());
    Ok(f)
}

/// The list of qualities. `to` gives the address of each of the other parts.
fn qualities(f: &Film, to: &dyn Fn(&str) -> String) -> String {
    let mut out = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    let mut all: Vec<&Level> = f.levels().iter().collect();
    // (a player begins with the first and changes from there: the middle one starts soon on most connections)
    all.sort_by_key(|l| l.name.abs_diff(480));
    for l in all {
        let (w, h) = f.size(l);
        let most = (l.picture + if f.sound { l.sound } else { 0 }) * 1100;
        let codecs = if f.sound {
            "avc1.4d4028,mp4a.40.2"
        } else {
            "avc1.4d4028"
        };
        out.push_str(&format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={most},RESOLUTION={w}x{h},CODECS=\"{codecs}\"\n{}\n",
            to(&format!("{}.m3u8", l.name))
        ));
    }
    out
}

/// The list of one quality's pieces.
fn list(f: &Film, l: &Level, to: &dyn Fn(&str) -> String) -> String {
    let mut out = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n\
         #EXT-X-INDEPENDENT-SEGMENTS\n",
        LONG.ceil() as u32 + 1
    );
    for n in 0..f.count() {
        out.push_str(&format!(
            "#EXTINF:{:.3},\n{}\n",
            f.length(n),
            to(&format!("{}-{n}.ts", l.name))
        ));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

/// What was asked for: `index.m3u8`, `720.m3u8` or `720-12.ts`.
#[derive(Debug, PartialEq)]
enum Part {
    Qualities,
    List(u32),
    Piece(u32, usize),
}

fn part(name: &str) -> Option<Part> {
    if name == "index.m3u8" {
        return Some(Part::Qualities);
    }
    if let Some(l) = name.strip_suffix(".m3u8") {
        return l.parse().ok().map(Part::List);
    }
    let (l, n) = name.strip_suffix(".ts")?.split_once('-')?;
    Some(Part::Piece(l.parse().ok()?, n.parse().ok()?))
}

/// The answer to a request for a part of the video at `src` (a path, or an address on this computer): `to` gives the
/// address of a part, as the playlists should say it.
pub fn answer(
    ffmpeg_setting: &str,
    src: &str,
    stamp: &str,
    name: &str,
    to: &dyn Fn(&str) -> String,
) -> Result<Reply> {
    let gone = || crate::api::fail("there's no such part of this video", 404);
    let Some(what) = part(name) else {
        return Ok(gone());
    };
    let ff = crate::tools::need_ffmpeg(ffmpeg_setting)?;
    let f = film(&ff, src, stamp)?;
    let level = |name: u32| f.levels().iter().find(|l| l.name == name);
    let (kind, body) = match what {
        Part::Qualities => (
            "application/vnd.apple.mpegurl",
            qualities(&f, to).into_bytes(),
        ),
        Part::List(l) => match level(l) {
            Some(l) => (
                "application/vnd.apple.mpegurl",
                list(&f, l, to).into_bytes(),
            ),
            None => return Ok(gone()),
        },
        Part::Piece(l, n) => match level(l) {
            Some(l) if n < f.count() => ("video/mp2t", piece(&ff, &f, l, n)?.to_vec()),
            _ => return Ok(gone()),
        },
    };
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), kind.into()),
            // (a browser would write them to the disk)
            ("Cache-Control".into(), "private, no-store".into()),
        ],
        body,
    })
}

// ---- the pieces, and who makes them ----

/// A piece of a film, in a quality.
type Which = (String, u32, usize);

struct Run {
    id: u64,
    film: String,
    level: u32,
    /// The piece it makes now.
    next: usize,
    /// The last one asked for.
    wanted: usize,
    asked: Instant,
    /// How many wait for a piece of it.
    waiting: usize,
    child: Child,
}

#[derive(Default)]
struct Hall {
    /// The one asked for longest ago first.
    kept: Vec<(Which, Arc<[u8]>)>,
    size: usize,
    runs: Vec<Run>,
    failed: HashMap<(String, u32), (String, Instant)>,
    ids: u64,
}

static HALL: LazyLock<Mutex<Hall>> = LazyLock::new(Mutex::default);
static NEWS: Condvar = Condvar::new();

fn hall() -> MutexGuard<'static, Hall> {
    HALL.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wait(h: MutexGuard<'static, Hall>, long: Duration) -> MutexGuard<'static, Hall> {
    NEWS.wait_timeout(h, long)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

impl Hall {
    fn take(&mut self, w: &Which) -> Option<Arc<[u8]>> {
        let at = self.kept.iter().position(|(k, _)| k == w)?;
        let it = self.kept.remove(at);
        let b = it.1.clone();
        self.kept.push(it);
        Some(b)
    }

    fn keep(&mut self, w: Which, b: Vec<u8>) {
        if let Some(at) = self.kept.iter().position(|(k, _)| *k == w) {
            self.size -= self.kept.remove(at).1.len();
        }
        self.size += b.len();
        self.kept.push((w, b.into()));
        while self.size > ROOM && self.kept.len() > 1 {
            self.size -= self.kept.remove(0).1.len();
        }
    }

    fn run(&mut self, id: u64) -> Option<&mut Run> {
        self.runs.iter_mut().find(|r| r.id == id)
    }

    fn stop(&mut self, id: u64) {
        if let Some(at) = self.runs.iter().position(|r| r.id == id) {
            let mut r = self.runs.remove(at);
            let _ = r.child.kill();
            let _ = r.child.wait();
        }
    }
}

/// The piece: kept, or made now by the run that is about to come to it, or by a new one.
fn piece(ff: &str, f: &Arc<Film>, l: &'static Level, n: usize) -> Result<Arc<[u8]>> {
    let which = (f.key.clone(), l.name, n);
    let until = Instant::now() + PATIENCE;
    let mut h = hall();
    loop {
        if let Some(b) = h.take(&which) {
            if let Some(r) = h.runs.iter_mut().find(|r| {
                r.film == f.key && r.level == l.name && r.next > n && r.next <= n + AHEAD + 1
            }) {
                r.wanted = r.wanted.max(n);
                r.asked = Instant::now();
                NEWS.notify_all();
            }
            return Ok(b);
        }
        let mine = (f.key.clone(), l.name);
        if let Some((why, at)) = h.failed.get(&mine) {
            if at.elapsed() < SORE {
                return Err(db::value_error(format!("this video can't be shown: {why}")));
            }
            h.failed.remove(&mine);
        }
        if Instant::now() >= until {
            return Err(db::value_error(
                "this part of the video took too long to make: try again",
            ));
        }
        let coming =
            |r: &Run| r.film == f.key && r.level == l.name && (r.next..=r.next + NEAR).contains(&n);
        let id = match h.runs.iter().find(|r| coming(r)).map(|r| r.id) {
            Some(id) => id,
            None => {
                if h.runs.len() >= RUNS {
                    // the one asked longest ago makes room, unless somebody waits for it
                    let old = h
                        .runs
                        .iter()
                        .filter(|r| r.waiting == 0)
                        .min_by_key(|r| r.asked)
                        .map(|r| r.id);
                    let Some(old) = old else {
                        h = wait(h, Duration::from_millis(500));
                        continue;
                    };
                    h.stop(old);
                }
                start(&mut h, ff, f, l, n)?
            }
        };
        if let Some(r) = h.run(id) {
            r.wanted = r.wanted.max(n);
            r.asked = Instant::now();
            r.waiting += 1;
        }
        NEWS.notify_all();
        h = wait(h, Duration::from_millis(500));
        if let Some(r) = h.run(id) {
            r.waiting -= 1;
        }
    }
}

/// FFmpeg, from piece `n` to the end of the video.
fn command(ff: &str, src: &str, f: &Film, l: &Level, n: usize) -> Command {
    let from = n as f64 * LONG;
    let (w, h) = (l.wide, l.high);
    let (a, b) = f.rate;
    let mut c = Command::new(ff);
    c.args(["-nostdin", "-v", "error", "-ss", &format!("{from:.3}")])
        .args(crate::watching::stall_limit(src))
        .arg("-i")
        .arg(src)
        .args(["-map", "0:V:0", "-map", "0:a:0?", "-sn", "-dn"])
        // the picture and the sound both go on to the end, held or silent where the file has none: no piece is missing
        .args(["-t", &format!("{:.3}", f.seconds - from)])
        .args([
            "-vf",
            &format!(
                "scale=w='min({w},iw)':h='min({h},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2,\
                 fps={a}/{b}:start_time=0,tpad=stop=-1:stop_mode=clone"
            ),
        ])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "24"])
        .args(["-maxrate", &format!("{}k", l.picture)])
        .args(["-bufsize", &format!("{}k", l.picture * 2)])
        .args(["-profile:v", "main", "-pix_fmt", "yuv420p"])
        // a picture that needs no other at the start of each piece, and nowhere else
        .args([
            "-force_key_frames",
            &format!("expr:gte(t,n_forced*{LONG})"),
        ])
        .args(["-sc_threshold", "0", "-g", "9999"])
        .args(["-af", "aresample=async=1:first_pts=0,apad"])
        .args(["-c:a", "aac", "-b:a", &format!("{}k", l.sound)])
        .args(["-ac", "2", "-ar", "48000"])
        .args(["-max_muxing_queue_size", "1024"])
        .args(["-output_ts_offset", &format!("{:.3}", from + BASE)])
        .args(["-muxdelay", "0", "-muxpreload", "0"])
        .args(["-mpegts_start_pid", &PICTURE_PID.to_string()])
        .args(["-f", "mpegts", "pipe:1"])
        .env("PATH", crate::tools::path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn start(h: &mut Hall, ff: &str, f: &Arc<Film>, l: &'static Level, n: usize) -> Result<u64> {
    let served = crate::vault::served(&f.src)?;
    let mut child = command(ff, served.source(), f, l, n)
        .spawn()
        .map_err(|e| fusion_config::path::os_error(&e, ff))?;
    let (out, errors) = (
        child.stdout.take(),
        crate::watching::drain(child.stderr.take()),
    );
    h.ids += 1;
    let id = h.ids;
    h.runs.push(Run {
        id,
        film: f.key.clone(),
        level: l.name,
        next: n,
        wanted: n,
        asked: Instant::now(),
        waiting: 0,
        child,
    });
    let f = f.clone();
    let made = std::thread::Builder::new()
        .name("video pieces".into())
        .spawn(move || {
            let _served = served; // (a locked file's address works while this runs)
            let whole = out.is_some_and(|o| read(o, id, &f, l, n));
            let mut h = hall();
            // (gone already: it was stopped, for another or because nobody watches)
            if h.run(id).is_some() {
                h.stop(id);
                if !whole {
                    drop(h);
                    let said = errors.and_then(|t| t.join().ok()).unwrap_or_default();
                    let said = match crate::watching::tail(&said, 300) {
                        t if t.is_empty() => "FFmpeg stopped before its end".to_string(),
                        t => t,
                    };
                    crate::logs::info(&format!("video pieces: {said}"));
                    h = hall();
                    h.failed
                        .insert((f.key.clone(), l.name), (said, Instant::now()));
                }
            }
            drop(h);
            NEWS.notify_all();
        });
    if let Err(e) = made {
        h.stop(id);
        return Err(db::value_error(format!("can't start making it: {e}")));
    }
    Ok(id)
}

/// Read a run's pieces as they come, each kept, and wait when it's far enough ahead. True when it made the last one.
fn read(out: impl Read, id: u64, f: &Film, l: &Level, first: usize) -> bool {
    let mut from = BufReader::with_capacity(PACKET * 64, out);
    let mut cut = Cutter::new(first);
    let mut one = [0u8; PACKET];
    let last = f.count() - 1;
    let keep = |n: usize, b: Vec<u8>| {
        let mut h = hall();
        if h.run(id).is_none() {
            return false;
        }
        h.keep((f.key.clone(), l.name, n), b);
        if let Some(r) = h.run(id) {
            r.next = n + 1;
        }
        NEWS.notify_all();
        loop {
            let Some(r) = h.run(id) else {
                return false;
            };
            if n >= last || r.next <= r.wanted + AHEAD {
                return true;
            }
            if r.asked.elapsed() > IDLE {
                h.stop(id);
                return false;
            }
            h = wait(h, Duration::from_secs(5));
        }
    };
    while from.read_exact(&mut one).is_ok() {
        if one[0] != 0x47 {
            return false;
        }
        if let Some((n, b)) = cut.push(&one)
            && !keep(n.min(last), b)
        {
            return false;
        }
    }
    if cut.at < last {
        return false;
    }
    !cut.piece.is_empty() && keep(last, cut.piece)
}

/// Cuts FFmpeg's stream where a piece begins: at the pictures that need no other, which it was told to put there.
struct Cutter {
    /// What says where the picture and the sound are: every piece begins with it.
    head: Vec<u8>,
    piece: Vec<u8>,
    at: usize,
    begun: bool,
}

impl Cutter {
    fn new(first: usize) -> Cutter {
        Cutter {
            head: Vec::new(),
            piece: Vec::new(),
            at: first,
            begun: false,
        }
    }

    /// The next packet; the piece before it, when it begins another.
    fn push(&mut self, p: &[u8; PACKET]) -> Option<(usize, Vec<u8>)> {
        let pid = u16::from(p[1] & 0x1f) << 8 | u16::from(p[2]);
        if !self.begun && pid < PICTURE_PID {
            if pid == 0 {
                self.head.clear();
                self.head.extend_from_slice(p);
            }
            return None;
        }
        // (the map of the streams, which FFmpeg puts at 0x1000)
        if !self.begun && pid == 0x1000 {
            self.head.truncate(PACKET);
            self.head.extend_from_slice(p);
            return None;
        }
        if !self.begun {
            self.begun = true;
            self.piece.extend_from_slice(&self.head);
        }
        let mut done = None;
        if pid == PICTURE_PID
            && let Some(t) = begins(p)
        {
            // (a picture may come a moment after its piece's own time, never before)
            let n = ((t - BASE + 0.001) / LONG).floor().max(0.0) as usize;
            if n > self.at {
                let mut next = Vec::with_capacity(self.piece.len());
                next.extend_from_slice(&self.head);
                done = Some((self.at, std::mem::replace(&mut self.piece, next)));
                self.at = n;
            }
        }
        self.piece.extend_from_slice(p);
        done
    }
}

/// When this packet begins a picture that needs no other: the time it's shown at.
fn begins(p: &[u8; PACKET]) -> Option<f64> {
    let (start, extra) = (p[1] & 0x40 != 0, p[3] & 0x20 != 0);
    if !start || !extra || p[4] == 0 || p[5] & 0x40 == 0 {
        return None;
    }
    let b = p.get(5 + usize::from(p[4])..)?;
    if b.len() < 14 || b[..3] != [0, 0, 1] || b[7] & 0x80 == 0 {
        return None;
    }
    let t = u64::from(b[9] >> 1 & 7) << 30
        | u64::from(b[10]) << 22
        | u64::from(b[11] >> 1) << 15
        | u64::from(b[12]) << 7
        | u64::from(b[13] >> 1);
    Some(t as f64 / 90_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: &str = "Input #0, matroska,webm, from 'a.mkv':\n  Metadata:\n    title : 1x1\n  Duration: 01:00:01.50, start: 0.000000, bitrate: 900 kb/s\n  Stream #0:0: Video: png, rgba(pc), 300x300, 90k tbr, 90k tbn (attached pic)\n  Stream #0:1(eng): Video: hevc (Main 10) (hvc1 / 0x31637668), yuv420p10le(tv), 3840x2160 [SAR 1:1 DAR 16:9], 59.94 fps, 59.94 tbr, 1k tbn (default)\n    Side data:\n      displaymatrix: rotation of -90.00 degrees\n  Stream #0:2(eng): Audio: ac3, 48000 Hz, 5.1(side), fltp, 384 kb/s\nAt least one output file must be specified\n";

    fn long() -> Film {
        let (seconds, wide, high, rate, sound) = told(SAID).unwrap();
        Film {
            src: "a.mkv".into(),
            key: "1 a.mkv".into(),
            seconds,
            wide,
            high,
            rate,
            sound,
        }
    }

    #[test]
    fn what_ffmpeg_says_of_a_video() {
        assert_eq!(told(SAID), Some((3601.5, 2160, 3840, (30_000, 1001), true)));
        assert_eq!(told("Duration: N/A, start: 0"), None);
        assert_eq!(rate(Some(14.3), Some(30.0)), (3000, 100));
        assert_eq!(rate(Some(25.0), Some(90_000.0)), (2500, 100));
        assert_eq!(rate(None, None), (3000, 100));
        assert_eq!(rate(Some(23.98), Some(23.98)), (24_000, 1001));
        assert!(!fits(None) && !fits(Some(0.0)) && !fits(Some(1e6)) && fits(Some(9.0)));
    }

    #[test]
    fn the_lists_say_every_piece() {
        let f = long();
        let to = |p: &str| format!("{p}?p=a%20b");
        let q = qualities(&f, &to);
        assert!(
            q.contains("RESOLUTION=270x480") && q.contains("RESOLUTION=606x1080"),
            "{q}"
        );
        assert!(q.lines().nth(4) == Some("480.m3u8?p=a%20b"), "{q}");
        let l = list(&f, &LEVELS[2], &to);
        assert_eq!(l.matches("#EXTINF:6.000,").count(), 600);
        assert!(
            l.ends_with("#EXTINF:1.500,\n720-600.ts?p=a%20b\n#EXT-X-ENDLIST\n"),
            "{l}"
        );
        // never bigger than the video, and a tail too short to be a piece goes with the one before
        let small = Film {
            wide: 640,
            high: 360,
            seconds: 12.1,
            ..f
        };
        assert_eq!(small.levels().len(), 2);
        assert_eq!(small.size(&LEVELS[1]), (640, 360));
        assert_eq!(small.count(), 2);
        assert!((small.length(1) - 6.1).abs() < 1e-9);
        assert_eq!(part("index.m3u8"), Some(Part::Qualities));
        assert_eq!(part("720.m3u8"), Some(Part::List(720)));
        assert_eq!(part("720-12.ts"), Some(Part::Piece(720, 12)));
        for no in ["", "..", "a.ts", "720.ts", "720--1.ts", "x.m3u8"] {
            assert_eq!(part(no), None, "{no}");
        }
    }

    #[test]
    fn the_oldest_pieces_go_first() {
        let mut h = Hall::default();
        let w = |n: usize| ("a".to_string(), 720, n);
        for n in 0..5 {
            h.keep(w(n), vec![0; ROOM / 4]);
            h.take(&w(0));
        }
        assert!(h.size <= ROOM);
        assert!(h.take(&w(0)).is_some() && h.take(&w(1)).is_none() && h.take(&w(4)).is_some());
    }

    #[test]
    fn locking_the_vault_forgets_them() {
        let w = ("one of the vault's".to_string(), 720, 0);
        hall().keep(w.clone(), vec![0; 100]);
        forget();
        assert!(hall().take(&w).is_none());
    }

    /// The times of the pictures (or the sound) in a piece.
    fn times(probe: &str, piece: &std::path::Path, stream: &str) -> Vec<(f64, bool)> {
        let out = Command::new(probe)
            .args(["-v", "error", "-select_streams", stream])
            .args(["-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"])
            .arg(piece)
            .output()
            .unwrap();
        assert!(
            out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut all: Vec<_> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let (t, flags) = l.split_once(',')?;
                Some((t.parse().ok()?, flags.starts_with('K')))
            })
            .collect();
        all.sort_by(|a: &(f64, bool), b| a.0.total_cmp(&b.0));
        all
    }

    /// Real pieces of a video no browser plays, whose sound ends before its picture: each begins on time with a
    /// picture that needs no other, and the next goes on where it ends, also after a jump and in another quality.
    #[test]
    fn pieces_follow_each_other() {
        let (Some(ff), Some(fp)) = (
            crate::tools::find("ffmpeg", ""),
            crate::tools::find("ffprobe", ""),
        ) else {
            eprintln!("skipped: no ffmpeg or ffprobe");
            return;
        };
        let dir = crate::files_api::mkdtemp("pieces_").unwrap();
        let src = dir.join("a b.mkv");
        let ok = Command::new(&ff)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=640x360:rate=30000/1001:duration=50")
            .args(["-f", "lavfi", "-i", "sine=f=440:d=38"])
            .args(["-c:v", "mpeg4", "-c:a", "flac"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(ok.success());
        let path = src.to_string_lossy().into_owned();
        let ask = |name: &str| match answer("", &path, "1", name, &|p| p.to_string()).unwrap() {
            Reply::Raw { status, body, .. } => (status, body),
            Reply::Json { status, .. } => (status, Vec::new()),
            _ => panic!("another kind of answer"),
        };
        assert_eq!(ask("1080.m3u8").0, 404, "bigger than the video");
        assert_eq!(ask("480-9.ts").0, 404, "after its end");
        let list = String::from_utf8(ask("480.m3u8").1).unwrap();
        assert_eq!(list.matches("#EXTINF").count(), 9, "{list}");
        let mut ends: Option<f64> = None;
        // straight through, back to the start in another quality, then a jump to the end
        for (level, n) in [
            (480, 0),
            (480, 1),
            (480, 2),
            (240, 0),
            (240, 1),
            (480, 6),
            (480, 7),
            (480, 8),
        ] {
            let (status, b) = ask(&format!("{level}-{n}.ts"));
            assert_eq!(status, 200);
            let at = dir.join("one.ts");
            std::fs::write(&at, &b).unwrap();
            let v = times(&fp, &at, "v");
            let a = times(&fp, &at, "a");
            let begins = BASE + f64::from(n) * LONG;
            assert!(v[0].1, "{level}-{n} begins with a whole picture");
            assert!(
                (0.0..0.04).contains(&(v[0].0 - begins + 0.0005)),
                "{level}-{n} begins at {} not {begins}",
                v[0].0
            );
            assert_eq!(v.iter().filter(|t| t.1).count(), 1);
            assert!(!a.is_empty(), "{level}-{n} has its sound");
            if ![0, 6].contains(&n)
                && let Some(e) = ends
            {
                assert!(
                    (v[0].0 - e - 1001.0 / 30_000.0).abs() < 0.002,
                    "{level}-{n}"
                );
            }
            ends = v.last().map(|t| t.0);
        }
        assert!((ends.unwrap() - (BASE + 50.0)).abs() < 0.1, "{ends:?}");
        assert!(hall().size > 0);
        // a run that's no longer asked waits, at most a few pieces ahead
        assert!(hall().runs.len() <= RUNS);
        std::fs::remove_dir_all(dir).unwrap();
        // what isn't a video says so
        assert!(answer("", "/nowhere/a.mkv", "1", "index.m3u8", &|p| p.to_string()).is_err());
    }
}
