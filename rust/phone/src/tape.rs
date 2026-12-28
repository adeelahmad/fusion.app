//! A recording being made, and one that waits (ADR-157). It only ever grows: sound as ADTS frames, video as MP4
//! fragments, each of use without what comes after. So a crash, a flat battery or a phone call costs what wasn't
//! written yet, seconds at most, and the start of it can be sent while the end is still being recorded.
//!
//! A tape is a folder in the outbox, `.tape-<id>/`:
//!
//! - `about.json`: [`About`];
//! - `0001.aac`, `0002.aac`…: its parts, one more after each interruption. One after the other they're the file;
//! - `at`: how much of it Fusion has;
//! - `beat`: touched as long as somebody records into it.
//!
//! Who records into it: the app, or iOS's screen recording, which is a program of its own ([`Maker`]). Only the one
//! that records sends it meanwhile, and the app sends every one that's over.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::client::{Client, Last, Problem};
use crate::store::Folder;
use crate::when::length;

const BEFORE: &str = ".tape-";
const ABOUT: &str = "about.json";
const AT: &str = "at";
const BEAT: &str = "beat";
/// With no beat for this long, whoever recorded the screen is gone.
const GONE: Duration = Duration::from_secs(45);
/// Recording stops with this much room left on the device, so there's room to end it well.
pub const ROOM: u64 = 200 * 1024 * 1024;

/// How it's recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    #[default]
    Sound,
    Camera,
    Screen,
}

impl How {
    /// Its file's ending, and its parts'.
    pub fn ending(self) -> &'static str {
        match self {
            How::Sound => "aac",
            How::Camera | How::Screen => "mp4",
        }
    }

    /// `Recording`, `Video`, `Screen`: what its name starts with.
    pub fn named(self) -> &'static str {
        match self {
            How::Sound => "Recording",
            How::Camera => "Video",
            How::Screen => "Screen",
        }
    }

    /// About how many bytes a second of it takes, to say how much longer there's room for.
    pub fn rate(self) -> u64 {
        match self {
            How::Sound => 12_500,
            How::Camera => 1_000_000,
            How::Screen => 520_000,
        }
    }
}

/// Which program records into it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Maker {
    #[default]
    App,
    Screen,
}

/// A stretch that isn't in the recording, or not all of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    /// Seconds into the recording.
    pub at: f64,
    /// How long it lasted.
    pub lasted: f64,
    pub why: Why,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// The person pressed Pause.
    #[default]
    Paused,
    /// A call, Siri or another app took the microphone.
    Interrupted,
    /// The screen was black, as iOS leaves protected video: its sound was left out too.
    Protected,
    /// The app was closed in the middle of it.
    Cut,
}

/// What's known of a recording besides itself. Fusion gets it with the end of the file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    pub name: String,
    /// What it was recorded on: `iPhone`, `iPad`, `Apple Watch`.
    pub on: String,
    pub how: How,
    pub maker: Maker,
    /// When it began, in seconds since 1970.
    pub began: f64,
    /// Who agreed to be recorded, as the person wrote it.
    pub agreed: Vec<String>,
    pub gaps: Vec<Gap>,
    /// Nothing more comes.
    pub over: bool,
}

/// A recording into which something is written now.
#[derive(Clone, Debug)]
pub struct Tape {
    pub id: String,
    dir: PathBuf,
}

/// The recordings this process makes now.
static MINE: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn mine<T>(f: impl FnOnce(&mut HashSet<String>) -> T) -> T {
    let mut all = MINE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(all.get_or_insert_default())
}

fn failed(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::StorageFull {
        return "There's no room left on this device.".into();
    }
    format!("This wasn't kept on the device: {e}")
}

impl Tape {
    /// Begin one. `id`: letters and digits.
    pub fn begin(folder: &Folder, id: &str, about: &About) -> Result<Tape, String> {
        let id: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
        let t = Tape {
            dir: folder.outbox().join(format!("{BEFORE}{id}")),
            id,
        };
        fs::create_dir_all(&t.dir).map_err(|e| failed(&e))?;
        mine(|m| m.insert(t.id.clone()));
        t.write(about)
            .and_then(|()| t.beat())
            .inspect_err(|_| t.throw_away())?;
        Ok(t)
    }

    fn write(&self, about: &About) -> Result<(), String> {
        let part = self.dir.join("about.part");
        let text = serde_json::to_vec(about).map_err(|e| e.to_string())?;
        fs::write(&part, text)
            .and_then(|()| fs::rename(&part, self.dir.join(ABOUT)))
            .map_err(|e| failed(&e))
    }

    pub fn about(&self) -> Option<About> {
        serde_json::from_slice(&fs::read(self.dir.join(ABOUT)).ok()?).ok()
    }

    /// Change what's known of it.
    pub fn say(&self, f: impl FnOnce(&mut About)) -> Result<(), String> {
        let mut a = self
            .about()
            .ok_or("What this recording is can't be read on this device.")?;
        f(&mut a);
        self.write(&a)
    }

    /// It's still being recorded.
    pub fn beat(&self) -> Result<(), String> {
        fs::write(self.dir.join(BEAT), "").map_err(|e| failed(&e))
    }

    fn parts(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.path())
            .filter(|p| {
                p.file_stem().is_some_and(|s| {
                    let s = s.to_string_lossy();
                    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .collect();
        all.sort();
        all
    }

    /// Where the next part goes: one more each time the sound starts again.
    pub fn next_part(&self, how: How) -> PathBuf {
        let n = self.parts().len() + 1;
        self.dir.join(format!("{n:04}.{}", how.ending()))
    }

    /// The part a video's pieces are added to.
    pub fn film(&self) -> Result<File, String> {
        File::options()
            .create_new(true)
            .append(true)
            .open(self.next_part(How::Camera))
            .map_err(|e| failed(&e))
    }

    /// How many bytes there are so far.
    pub fn size(&self) -> u64 {
        self.parts()
            .iter()
            .filter_map(|p| fs::metadata(p).ok())
            .map(|m| m.len())
            .sum()
    }

    /// Nothing more comes: it waits for Fusion like anything else.
    pub fn end(&self) -> Result<(), String> {
        for p in self.parts() {
            // (on the disk before anything is said to be kept)
            let _ = File::open(p).and_then(|f| f.sync_all());
        }
        let r = self.say(|a| a.over = true);
        mine(|m| m.remove(&self.id));
        r
    }

    /// Take it away, sent or not wanted.
    pub fn throw_away(&self) {
        let _ = fs::remove_dir_all(&self.dir);
        mine(|m| m.remove(&self.id));
    }
}

/// Add a piece of video, whole or not at all: half a piece at the end would spoil what's added after it.
pub fn add(film: &mut File, piece: &[u8]) -> Result<(), String> {
    let before = film.metadata().map_err(|e| failed(&e))?.len();
    film.write_all(piece)
        .and_then(|()| film.sync_data())
        .map_err(|e| {
            let _ = film.set_len(before);
            failed(&e)
        })
}

/// A recording made elsewhere, whole: the Apple Watch's, which reaches this device as a file. It's moved when it can be,
/// so a full device still takes it.
pub fn take(folder: &Folder, id: &str, about: &About, file: &Path) -> Result<(), String> {
    let t = Tape::begin(folder, id, about)?;
    let to = t.next_part(about.how);
    fs::rename(file, &to)
        .or_else(|_| fs::copy(file, &to).map(|_| ()))
        .map_err(|e| failed(&e))
        .and_then(|()| t.end())
        .inspect_err(|_| t.throw_away())
}

/// Every tape in the outbox, oldest first.
pub fn all(folder: &Folder) -> Vec<(Tape, About)> {
    let mut all: Vec<(Tape, About)> = fs::read_dir(folder.outbox())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let id = f.file_name().to_str()?.strip_prefix(BEFORE)?.to_string();
            let t = Tape { id, dir: f.path() };
            let a = t.about()?;
            Some((t, a))
        })
        .collect();
    all.sort_by(|a, b| a.1.began.total_cmp(&b.1.began));
    all
}

/// Those whose recorder is gone without a word are over: what there is of them is kept. As the app opens, and each time
/// it comes back. In the app only: it knows which it's recording itself.
pub fn recover(folder: &Folder) -> usize {
    let mut found = 0;
    for (t, a) in all(folder) {
        if a.over {
            continue;
        }
        let gone = match a.maker {
            Maker::App => !mine(|m| m.contains(&t.id)),
            Maker::Screen => fs::metadata(t.dir.join(BEAT))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| SystemTime::now().duration_since(m).ok())
                .is_none_or(|d| d > GONE),
        };
        if !gone {
            continue;
        }
        if t.size() == 0 {
            t.throw_away();
            continue;
        }
        // (how long it is isn't known without reading it: Fusion sees where it ends)
        let ended = t.say(|a| {
            a.gaps.push(Gap {
                why: Why::Cut,
                ..Gap::default()
            });
            a.over = true;
        });
        found += usize::from(ended.is_ok());
    }
    found
}

/// The parts of a tape, read as the one file they are.
struct Whole {
    parts: Vec<PathBuf>,
}

impl Whole {
    /// `most` bytes from `from`, or as many as there are.
    fn read(&self, mut from: u64, most: usize) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        for p in &self.parts {
            let mut f = File::open(p)?;
            let len = f.metadata()?.len();
            if from >= len {
                from -= len;
                continue;
            }
            f.seek(SeekFrom::Start(from))?;
            from = 0;
            f.take((most - out.len()) as u64).read_to_end(&mut out)?;
            if out.len() >= most {
                break;
            }
        }
        Ok(out)
    }

    fn sum(&self) -> std::io::Result<String> {
        let mut h = Sha256::new();
        for p in &self.parts {
            std::io::copy(&mut File::open(p)?, &mut h)?;
        }
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
}

impl Tape {
    /// Where the count of what's sent is kept.
    fn mark(&self) -> PathBuf {
        self.dir.join(AT)
    }

    /// Send what Fusion hasn't of it, `piece` bytes at a time. True: that was the whole of it, and it's gone from here.
    /// The sound's recorder writes on meanwhile: what comes later is sent the next time.
    pub fn give(
        &self,
        client: &Client<'_>,
        piece: usize,
        how_far: &dyn Fn(f64),
    ) -> Result<bool, Problem> {
        let from = fs::read_to_string(self.mark())
            .ok()
            .and_then(|t| t.parse().ok())
            .unwrap_or(0);
        match self.give_from(from, client, piece, how_far) {
            // (Fusion hasn't the start, or not as this device has it: the whole of it again)
            Err(Problem::Said(_)) if from > 0 => {
                let _ = fs::remove_file(self.mark());
                self.give_from(0, client, piece, how_far)
            }
            r => r,
        }
    }

    fn give_from(
        &self,
        mut from: u64,
        client: &Client<'_>,
        piece: usize,
        how_far: &dyn Fn(f64),
    ) -> Result<bool, Problem> {
        // (whether it's over is asked before how much there is: nothing comes between the two)
        let about = self
            .about()
            .ok_or_else(|| Problem::Said("A recording on this device can't be read.".into()))?;
        let said = |e: std::io::Error| Problem::Said(format!("{} can't be read: {e}", about.name));
        let whole = Whole {
            parts: self.parts(),
        };
        let size = self.size();
        if from > size {
            return Err(Problem::Said("What was sent isn't what's here.".into()));
        }
        while from < size {
            let most = usize::try_from(size - from).unwrap_or(piece).min(piece);
            let bytes = whole.read(from, most).map_err(said)?;
            if bytes.is_empty() {
                break;
            }
            let next = from + bytes.len() as u64;
            let last = about.over && next >= size;
            let end = if last {
                Some(Last {
                    sum: whole.sum().map_err(said)?,
                    began: about.began,
                    about: serde_json::to_string(&about).unwrap_or_default(),
                })
            } else {
                None
            };
            client.add_part(&self.id, &about.name, from, &bytes, end.as_ref())?;
            if last {
                // Fusion has it all, and says it's the same: only now it goes from here
                self.throw_away();
                return Ok(true);
            }
            from = next;
            how_far(from as f64 / size.max(1) as f64);
            // (without it, it starts over: slower, nothing lost)
            let _ = fs::write(self.mark(), from.to_string());
        }
        if about.over {
            // everything was sent while it was recorded: Fusion only has to hear that it's the end
            let end = Last {
                sum: whole.sum().map_err(said)?,
                began: about.began,
                about: serde_json::to_string(&about).unwrap_or_default(),
            };
            client.add_part(&self.id, &about.name, from, &[], Some(&end))?;
            self.throw_away();
            return Ok(true);
        }
        Ok(false)
    }

    /// How much of it Fusion has, from 0 to 1.
    pub fn sent(&self) -> f64 {
        let at: u64 = fs::read_to_string(self.mark())
            .ok()
            .and_then(|t| t.parse().ok())
            .unwrap_or(0);
        at as f64 / self.size().max(1) as f64
    }
}

/// How much longer there's room to record, in seconds, with this many bytes free.
pub fn room_for(free: u64, how: How) -> u64 {
    free.saturating_sub(ROOM) / how.rate()
}

/// `room for 3 more hours`, `room for 12 more minutes`.
pub fn room_words(seconds: u64) -> String {
    match seconds / 60 {
        0 => "almost no room left".into(),
        1 => "room for 1 more minute".into(),
        m if m < 120 => format!("room for {m} more minutes"),
        m if m < 100 * 60 => format!("room for {} more hours", m / 60),
        _ => "room for over 100 hours".into(),
    }
}

/// What to do before a recording, said on every screen that records.
pub const CONSENT: &str = "Tell everyone you're recording, and make sure they agree.";
/// The same in one line to show the others.
pub const TO_SHOW: &str = "This is being recorded. Is that all right with you?";

/// The people named in one line: `Sana, Bilal and Ayesha`.
pub fn names(line: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for n in line
        .split([',', ';', '\n'])
        .flat_map(|n| n.split(" and "))
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if !all.iter().any(|a| a.eq_ignore_ascii_case(n)) {
            all.push(n.into());
        }
    }
    all
}

/// How long a recording is, across its parts and its breaks. Times in seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Length {
    /// All parts but the one being recorded.
    before: f64,
    broke: Option<(Why, f64)>,
}

impl Length {
    /// With the part being recorded this long.
    pub fn at(&self, part: f64) -> f64 {
        self.before + part
    }

    /// Why nothing is recorded at the moment.
    pub fn broke(&self) -> Option<Why> {
        self.broke.map(|(why, _)| why)
    }

    /// It stops here, `part` into the part that ends with it. A break in a break is the first one.
    pub fn stop(&mut self, why: Why, part: f64, now: f64) {
        if self.broke.is_none() {
            self.before += part;
            self.broke = Some((why, now));
        }
    }

    /// A new part begins: what isn't in the recording.
    pub fn go_on(&mut self, now: f64) -> Option<Gap> {
        let (why, since) = self.broke.take()?;
        Some(Gap {
            at: self.before,
            lasted: (now - since).max(0.0),
            why,
        })
    }
}

/// How loud it is, from 0 to 1, for decibels below the loudest there is: speech is in the middle.
pub fn loud(decibels: f32) -> f32 {
    ((decibels + 55.0) / 50.0).clamp(0.0, 1.0)
}

/// How a recording was made, as Fusion keeps it (`recorded` in its metadata): on what, who agreed, and what isn't in it.
/// The computer says the same in web/src/resources/Recorded.tsx.
pub fn told(recorded: &serde_json::Value) -> Vec<String> {
    let word = |k: &str| recorded[k].as_str().unwrap_or_default();
    let mut all = Vec::new();
    if !word("on").is_empty() {
        let on = word("on");
        // ("This Mac", as a computer says of itself)
        let on = if let Some(here) = on.strip_prefix("This ") {
            format!("this {here}")
        } else if on.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) {
            format!("an {on}")
        } else {
            format!("a {on}")
        };
        all.push(match word("how") {
            "screen" => format!("The screen of {on}"),
            "camera" => format!("Filmed on {on}"),
            _ => format!("Recorded on {on}"),
        });
    }
    let agreed: Vec<&str> = recorded["agreed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect();
    if !agreed.is_empty() {
        all.push(format!("Agreed to be recorded: {}", agreed.join(", ")));
    }
    for g in recorded["gaps"].as_array().into_iter().flatten() {
        let at = length(g["at"].as_f64().unwrap_or(0.0));
        let lasted = length(g["lasted"].as_f64().unwrap_or(0.0));
        all.push(match g["why"].as_str().unwrap_or_default() {
            // (one of several cameras, microphones or screens: the others went on)
            "interrupted" if g["track"].is_string() => {
                let track = g["track"].as_str().unwrap_or_default();
                format!("{track} stopped at {at}, for {lasted}")
            }
            "paused" => format!("Paused at {at}, for {lasted}"),
            "interrupted" => format!("Stopped at {at} by a call or another app, for {lasted}"),
            "protected" => {
                format!("Protected video at {at}, for {lasted}: its picture and sound are left out")
            }
            "cut" => "It ended without being stopped: the last moment may be missing".into(),
            _ => continue,
        });
    }
    all
}

/// Whether a file in the outbox is one of these.
pub(crate) fn is(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(BEFORE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use serde_json::json;

    fn about(how: How) -> About {
        About {
            name: format!("Recording 2026-12-27 14.05.{}", how.ending()),
            how,
            began: 1000.0,
            agreed: vec!["Sana".into()],
            ..About::default()
        }
    }

    #[test]
    fn it_is_sent_while_it_grows_and_goes_once_fusion_has_it() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let t = Tape::begin(&f, "T-1", &about(How::Sound)).unwrap();
        fs::write(t.next_part(How::Sound), b"one ").unwrap();
        let a = account();
        let h = fake(|_| say(200, &json!({"ok": true})));
        let c = Client::new(&h, &a, "t");
        assert_eq!(t.give(&c, 3, &|_| {}), Ok(false), "more is to come");
        // a call came, and the sound started again in a second part
        fs::write(t.next_part(How::Sound), b"two").unwrap();
        assert_eq!(t.give(&c, 100, &|_| {}), Ok(false));
        assert_eq!(t.give(&c, 100, &|_| {}), Ok(false), "nothing new");
        t.end().unwrap();
        assert_eq!(t.give(&c, 100, &|_| {}), Ok(true));
        assert!(all(&f).is_empty());
        let asked = h.1.lock().unwrap();
        let sent: Vec<u8> = asked.iter().flat_map(|c| c.body.clone().unwrap()).collect();
        assert_eq!(sent, b"one two");
        let last = &asked.last().unwrap().url;
        assert!(
            last.contains("from=7&") && last.contains("&last=1"),
            "{last}"
        );
        assert!(
            last.contains("&sha=8ab63e29a4ba14e4e1688f9c15e5af90895421358c945b0431f85d66977bd3d2&"),
            "{last}"
        );
        assert!(last.contains("&began=1000"), "{last}");
        assert_eq!(asked.iter().filter(|c| c.url.contains("last=1")).count(), 1);
    }

    #[test]
    fn it_goes_on_where_the_connection_was_lost_and_starts_over_when_fusion_lost_it() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let t = Tape::begin(&f, "T1", &about(How::Sound)).unwrap();
        fs::write(t.next_part(How::Sound), [7u8; 10]).unwrap();
        t.end().unwrap();
        let a = account();
        let h = fake(|c| {
            if c.url.contains("from=4&") {
                Err("gone".into())
            } else {
                say(200, &json!({"ok": true}))
            }
        });
        assert_eq!(
            t.give(&Client::new(&h, &a, "t"), 4, &|_| {}),
            Err(Problem::Unreachable)
        );
        assert_eq!(t.size(), 10, "it's all still here");
        let h = fake(|c| {
            if c.url.contains("from=4&") {
                say(409, &json!({"error": "A piece is missing"}))
            } else {
                say(200, &json!({"ok": true}))
            }
        });
        // (4 is refused once, then again as it starts over: it stays, and nothing is lost)
        assert!(matches!(
            t.give(&Client::new(&h, &a, "t"), 4, &|_| {}),
            Err(Problem::Said(_))
        ));
        assert_eq!(t.size(), 10);
        let h = fake(|_| say(200, &json!({"ok": true})));
        assert_eq!(t.give(&Client::new(&h, &a, "t"), 100, &|_| {}), Ok(true));
    }

    #[test]
    fn a_watchs_recording_waits_like_one_made_here() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let came = d.path().join("Recording 2026-12-27 14.05.09.aac");
        fs::write(&came, b"said").unwrap();
        let mut a = about(How::Sound);
        a.on = "Apple Watch".into();
        take(&f, "W1", &a, &came).unwrap();
        let waits = all(&f);
        assert_eq!(waits.len(), 1);
        assert!(waits[0].1.over && waits[0].1.on == "Apple Watch");
        assert_eq!(waits[0].0.size(), 4);
        assert!(!came.exists());
        assert!(take(&f, "W2", &a, &d.path().join("gone.aac")).is_err());
        assert_eq!(all(&f).len(), 1, "nothing is left of one that never came");
    }

    #[test]
    fn what_was_recorded_before_a_crash_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let cut = Tape::begin(&f, "C1", &about(How::Sound)).unwrap();
        fs::write(cut.next_part(How::Sound), b"half").unwrap();
        let empty = Tape::begin(&f, "C2", &about(How::Sound)).unwrap();
        let on = Tape::begin(&f, "C3", &about(How::Sound)).unwrap();
        // the app starts anew: it records none of these but the last
        mine(|m| {
            m.remove(&cut.id);
            m.remove(&empty.id);
        });
        assert_eq!(recover(&f), 1);
        let left = all(&f);
        assert_eq!(left.len(), 2, "the empty one is gone");
        let of = |t: &Tape| left.iter().find(|(l, _)| l.id == t.id).unwrap().1.clone();
        assert!(of(&cut).over && of(&cut).gaps[0].why == Why::Cut);
        assert!(!of(&on).over);
        on.throw_away();
    }

    #[test]
    fn a_screen_recording_is_over_when_nobody_beats() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let t = Tape::begin(
            &f,
            "S1",
            &About {
                maker: Maker::Screen,
                ..about(How::Screen)
            },
        )
        .unwrap();
        let mut film = t.film().unwrap();
        add(&mut film, b"moof").unwrap();
        assert_eq!(recover(&f), 0, "iOS may be recording still");
        let old = SystemTime::now() - GONE - Duration::from_secs(5);
        File::options()
            .write(true)
            .open(t.dir.join(BEAT))
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(recover(&f), 1);
    }

    #[test]
    fn breaks_are_told_and_not_counted() {
        let mut l = Length::default();
        assert_eq!(l.at(3.0), 3.0);
        l.stop(Why::Interrupted, 10.0, 100.0);
        l.stop(Why::Paused, 99.0, 101.0);
        assert_eq!((l.broke(), l.at(0.0)), (Some(Why::Interrupted), 10.0));
        let gap = Gap {
            at: 10.0,
            lasted: 30.0,
            why: Why::Interrupted,
        };
        assert_eq!(l.go_on(130.0), Some(gap));
        assert_eq!((l.go_on(131.0), l.at(5.0)), (None, 15.0));
    }

    #[test]
    fn a_recording_says_what_is_not_in_it() {
        let said = told(
            &json!({"on": "iPhone", "how": "screen", "agreed": ["Sana", "Bilal"], "gaps": [
            {"at": 61.0, "lasted": 5.0, "why": "paused"}, {"at": 90.0, "lasted": 30.0, "why": "protected"},
            {"at": 0, "lasted": 0, "why": "cut"}, {"why": "later"}]}),
        );
        assert_eq!(
            said,
            [
                "The screen of an iPhone",
                "Agreed to be recorded: Sana, Bilal",
                "Paused at 01:01, for 00:05",
                "Protected video at 01:30, for 00:30: its picture and sound are left out",
                "It ended without being stopped: the last moment may be missing",
            ]
        );
        assert_eq!(told(&json!({"on": "Mac"})), ["Recorded on a Mac"]);
        assert_eq!(
            told(&json!({"on": "This Mac", "how": "camera", "gaps": [
                {"at": 3.0, "lasted": 40.0, "why": "interrupted", "track": "Desk camera"}]})),
            [
                "Filmed on this Mac",
                "Desk camera stopped at 00:03, for 00:40"
            ]
        );
        assert!(told(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn who_agreed_is_one_line() {
        assert_eq!(
            names(" Sana, Bilal and Ayesha,\nsana, "),
            ["Sana", "Bilal", "Ayesha"]
        );
        assert!(names("").is_empty());
    }

    #[test]
    fn the_room_left_is_said_in_time() {
        assert_eq!(room_words(59), "almost no room left");
        assert_eq!(room_words(3 * 3600), "room for 3 more hours");
        assert_eq!(room_for(ROOM, How::Sound), 0);
        assert_eq!(room_for(ROOM + 45_000_000, How::Sound), 3600);
    }
}
