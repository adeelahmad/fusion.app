//! One recording while it goes: a folder with a file for each track, and `take.json`, which says what they are. A
//! source that stops ends its own piece and nothing else; one that comes back starts another piece of the same track.
//! A pause turns every camera and microphone off, and the recording's time stands still.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::source::{Backend, Goal, Kind, Meter, Quality, Running, Seen, Source, Zero};
use crate::{lock, wall};

pub const JOURNAL: &str = "take.json";
/// A lost source is looked for this often.
const AGAIN: Duration = Duration::from_secs(3);
/// Less room than this on the disk ends the recording, with what there is saved.
pub const LEAST_ROOM: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    /// In the take's folder.
    pub file: String,
    /// The recording's second it starts; None: the file's own times say.
    pub at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub source: Source,
    pub pieces: Vec<Piece>,
}

/// A stretch when a track (or all of them) wasn't recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    /// The track's source; None: all, a pause.
    pub source: Option<String>,
    /// The recording's second.
    pub at: f64,
    /// How long, by the wall's clock (a pause takes no time in the recording itself).
    pub lasted: f64,
    /// `paused`, `interrupted`
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Journal {
    /// The recording's name, empty for "Recording".
    pub name: String,
    /// Seconds since 1970.
    pub began: f64,
    pub quality: Quality,
    /// The source whose picture leads; None: the first.
    pub main: Option<String>,
    /// Who agreed to be recorded, as typed.
    #[serde(default)]
    pub agreed: Vec<String>,
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub gaps: Vec<Gap>,
    /// How long it is so far.
    pub seconds: f64,
    /// It was stopped, not cut off.
    pub stopped: bool,
}

impl Journal {
    pub fn load(folder: &Path) -> Option<Journal> {
        serde_json::from_slice(&std::fs::read(folder.join(JOURNAL)).ok()?).ok()
    }

    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        let tmp = folder.join(".take.json");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, folder.join(JOURNAL))
    }
}

/// How a track does now.
#[derive(Debug, Clone)]
pub struct Live {
    pub source: Source,
    pub seen: Seen,
    /// It isn't being recorded now, and why.
    pub lost: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Go,
    Pause,
    Stop,
    /// Stop, and keep nothing.
    Drop,
}

/// What the rest of the app sees of a take, and what it asks of it.
pub struct Shared {
    pub want: Mutex<Want>,
    pub live: Mutex<Vec<Live>>,
    /// The recording's seconds, and whether time is running since that instant.
    clock: Mutex<(f64, Option<Instant>)>,
    pub started: Mutex<bool>,
    pub journal: Mutex<Journal>,
    /// Said to the owner: the disk is nearly full.
    pub warning: Mutex<Option<String>>,
}

impl Shared {
    pub fn new(journal: Journal) -> Arc<Shared> {
        let live = journal
            .tracks
            .iter()
            .map(|t| Live {
                source: t.source.clone(),
                seen: Seen::default(),
                lost: None,
            })
            .collect();
        Arc::new(Shared {
            want: Mutex::new(Want::Go),
            live: Mutex::new(live),
            clock: Mutex::new((0.0, None)),
            started: Mutex::new(false),
            journal: Mutex::new(journal),
            warning: Mutex::new(None),
        })
    }

    pub fn seconds(&self) -> f64 {
        let c = lock(&self.clock);
        c.0 + c.1.map_or(0.0, |t| t.elapsed().as_secs_f64())
    }

    pub fn paused(&self) -> bool {
        lock(&self.clock).1.is_none() && *lock(&self.started)
    }

    pub fn ask(&self, w: Want) {
        let mut want = lock(&self.want);
        if !matches!(*want, Want::Stop | Want::Drop) {
            *want = w;
        }
    }
}

struct On {
    running: Box<dyn Running>,
    meter: Arc<Meter>,
    opened: Instant,
}

/// Bytes free where `folder` is.
pub type Room = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// Records until it's asked to stop; Err: nothing could be started (nothing is kept).
pub fn run(
    backend: &Arc<dyn Backend>,
    folder: &Path,
    shared: &Arc<Shared>,
    room: &Room,
) -> Result<Want, String> {
    let sources: Vec<Source> = lock(&shared.live)
        .iter()
        .map(|l| l.source.clone())
        .collect();
    let quality = lock(&shared.journal).quality;
    let _awake = backend.awake();
    let mut on: Vec<Option<On>> = sources.iter().map(|_| None).collect();
    let mut lost: Vec<Option<(f64, Instant)>> = sources.iter().map(|_| None).collect();
    let mut looked = Instant::now();
    let mut checked = Instant::now();
    let zero_at = |base: f64| Zero {
        wall: wall(),
        host: backend.host(),
        base,
    };
    let mut zero = zero_at(0.0);
    *lock(&shared.clock) = (0.0, Some(Instant::now()));
    save(shared, folder)?;

    // all at once: each device takes its own time to start, and says when its first picture or sound came
    let opened = open_all(backend, folder, shared, &sources, quality, zero);
    let mut why = Vec::new();
    for (i, o) in opened.into_iter().enumerate() {
        match o {
            Ok(o) => on[i] = Some(o),
            Err(e) => {
                lose(shared, i, &e);
                lost[i] = Some((0.0, Instant::now()));
                why.push(e);
            }
        }
    }
    let wait = Instant::now();
    while on.iter().any(Option::is_some) && *lock(&shared.want) == Want::Go {
        collect(shared, folder, &mut on, &mut lost, &mut why);
        let ready = on.iter().flatten().all(|o| o.meter.seen().live);
        if ready || wait.elapsed() > Duration::from_secs(10) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if on.iter().all(Option::is_none) {
        return Err(why.join(" "));
    }
    *lock(&shared.started) = true;

    let mut paused: Option<Instant> = None;
    loop {
        let want = *lock(&shared.want);
        match want {
            Want::Stop | Want::Drop => {
                // the time stops with the button, not with the last device to answer
                hold_clock(shared);
                stop_all(&mut on);
                collect(shared, folder, &mut on, &mut lost, &mut why);
                back(shared, &lost);
                let mut j = lock(&shared.journal);
                if let (Some(t), at) = (paused, j.seconds) {
                    j.gaps.push(pause_gap(at, t));
                }
                j.stopped = true;
                let _ = j.save(folder);
                return Ok(want);
            }
            Want::Pause if paused.is_none() => {
                hold_clock(shared);
                paused = Some(Instant::now());
                stop_all(&mut on);
                collect(shared, folder, &mut on, &mut lost, &mut why);
            }
            Want::Go if paused.is_some() => {
                let base = shared.seconds();
                if let Some(t) = paused.take() {
                    lock(&shared.journal).gaps.push(pause_gap(base, t));
                }
                zero = zero_at(base);
                *lock(&shared.clock) = (base, Some(Instant::now()));
                for (i, o) in open_all(backend, folder, shared, &sources, quality, zero)
                    .into_iter()
                    .enumerate()
                {
                    match o {
                        Ok(o) => {
                            on[i] = Some(o);
                            found(shared, i, &mut lost, base);
                        }
                        Err(e) => {
                            lose(shared, i, &e);
                            lost[i].get_or_insert((base, Instant::now()));
                        }
                    }
                }
            }
            _ => {}
        }
        if paused.is_none() {
            collect(shared, folder, &mut on, &mut lost, &mut why);
            if lost.iter().any(Option::is_some) && looked.elapsed() > AGAIN {
                looked = Instant::now();
                let here = backend.found().sources;
                for i in 0..sources.len() {
                    if lost[i].is_none() || !here.iter().any(|s| s.id == sources[i].id) {
                        continue;
                    }
                    if let Ok(o) = open(backend, folder, shared, i, &sources[i], quality, zero) {
                        on[i] = Some(o);
                    }
                }
            }
            for i in 0..on.len() {
                if lost[i].is_some() && on[i].as_ref().is_some_and(|o| o.meter.seen().live) {
                    found(shared, i, &mut lost, shared.seconds());
                }
            }
        }
        if checked.elapsed() > Duration::from_secs(2) {
            checked = Instant::now();
            save(shared, folder)?;
            if let Some(free) = room(folder) {
                *lock(&shared.warning) = (free < 4 * LEAST_ROOM).then(|| {
                    "The disk is nearly full. The recording stops by itself, and is saved, when 1 GB is left."
                        .to_string()
                });
                if free < LEAST_ROOM {
                    shared.ask(Want::Stop);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn pause_gap(at: f64, since: Instant) -> Gap {
    Gap {
        source: None,
        at,
        lasted: since.elapsed().as_secs_f64(),
        why: "paused".into(),
    }
}

fn hold_clock(shared: &Shared) {
    let now = shared.seconds();
    *lock(&shared.clock) = (now, None);
    lock(&shared.journal).seconds = now;
}

fn save(shared: &Shared, folder: &Path) -> Result<(), String> {
    let now = shared.seconds();
    let mut j = lock(&shared.journal);
    j.seconds = now;
    j.save(folder)
        .map_err(|e| format!("The recording can't be saved in {}: {e}", folder.display()))
}

/// Every running source stopped, all at once.
fn stop_all(on: &mut [Option<On>]) {
    std::thread::scope(|s| {
        for o in on.iter_mut() {
            if let Some(On { running, meter, .. }) = o.take() {
                s.spawn(move || {
                    running.stop();
                    drop(meter);
                });
            }
        }
    });
}

fn open_all(
    backend: &Arc<dyn Backend>,
    folder: &Path,
    shared: &Arc<Shared>,
    sources: &[Source],
    quality: Quality,
    zero: Zero,
) -> Vec<Result<On, String>> {
    std::thread::scope(|s| {
        let all: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(i, src)| s.spawn(move || open(backend, folder, shared, i, src, quality, zero)))
            .collect();
        all.into_iter()
            .map(|t| {
                t.join()
                    .unwrap_or_else(|_| Err("it stopped while starting".into()))
            })
            .collect()
    })
}

/// Opens track `i`'s source as the next piece of its track.
fn open(
    backend: &Arc<dyn Backend>,
    folder: &Path,
    shared: &Shared,
    i: usize,
    source: &Source,
    quality: Quality,
    zero: Zero,
) -> Result<On, String> {
    let n = lock(&shared.journal).tracks[i].pieces.len() + 1;
    let stem = folder.join(format!("{}-{:02}-{n:03}", source.kind.as_str(), i + 1));
    let meter = Arc::new(Meter::default());
    let goal = Goal::Record {
        stem: stem.clone(),
        zero,
        quality,
    };
    let running = backend.open(source, goal, meter.clone())?;
    let file = meter.seen().file.unwrap_or(stem);
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut j = lock(&shared.journal);
    j.tracks[i].pieces.push(Piece {
        file: name,
        at: None,
    });
    let _ = j.save(folder);
    Ok(On {
        running,
        meter,
        opened: Instant::now(),
    })
}

/// What each running source shows, and the ones that stopped by themselves closed.
fn collect(
    shared: &Shared,
    folder: &Path,
    on: &mut [Option<On>],
    lost: &mut [Option<(f64, Instant)>],
    why: &mut Vec<String>,
) {
    for i in 0..on.len() {
        let Some(o) = &on[i] else { continue };
        let mut seen = o.meter.seen();
        if seen.ended.is_none() && !seen.live && o.opened.elapsed() > Duration::from_secs(15) {
            seen.ended = Some(format!(
                "Nothing comes from {}.",
                lock(&shared.live)[i].source.name
            ));
        }
        {
            let mut j = lock(&shared.journal);
            if let (Some(p), Some(at)) = (j.tracks[i].pieces.last_mut(), seen.first)
                && p.at.is_none()
            {
                p.at = Some(at);
                let _ = j.save(folder);
            }
        }
        let ended = seen.ended.clone();
        lock(&shared.live)[i].seen = seen;
        if let Some(e) = ended {
            if let Some(o) = on[i].take() {
                o.running.stop();
            }
            lose(shared, i, &e);
            lost[i].get_or_insert((shared.seconds(), Instant::now()));
            why.push(e);
        }
    }
}

fn lose(shared: &Shared, i: usize, why: &str) {
    let mut live = lock(&shared.live);
    live[i].lost = Some(why.to_string());
    live[i].seen.level = 0.0;
}

/// Track `i` is recorded again.
fn found(shared: &Shared, i: usize, lost: &mut [Option<(f64, Instant)>], now: f64) {
    if let Some((at, since)) = lost[i].take() {
        let source = {
            let mut live = lock(&shared.live);
            live[i].lost = None;
            live[i].source.id.clone()
        };
        let _ = now;
        lock(&shared.journal).gaps.push(Gap {
            source: Some(source),
            at,
            lasted: since.elapsed().as_secs_f64(),
            why: "interrupted".into(),
        });
    }
}

/// The tracks still lost when it stopped: their gap goes to the end.
fn back(shared: &Shared, lost: &[Option<(f64, Instant)>]) {
    let live = lock(&shared.live);
    let mut j = lock(&shared.journal);
    for (i, l) in lost.iter().enumerate() {
        if let Some((at, since)) = l {
            j.gaps.push(Gap {
                source: Some(live[i].source.id.clone()),
                at: *at,
                lasted: since.elapsed().as_secs_f64(),
                why: "interrupted".into(),
            });
        }
    }
}

/// The track that leads the picture: the chosen one, else a screen, else a window, else a camera.
pub fn main_picture(j: &Journal) -> Option<usize> {
    let has = |i: &usize| j.tracks[*i].source.kind.is_picture() && !j.tracks[*i].pieces.is_empty();
    let all: Vec<usize> = (0..j.tracks.len()).filter(|i| has(i)).collect();
    all.iter()
        .copied()
        .find(|i| Some(&j.tracks[*i].source.id) == j.main.as_ref())
        .or_else(|| {
            [Kind::Screen, Kind::Window, Kind::Camera]
                .iter()
                .find_map(|k| all.iter().copied().find(|i| j.tracks[*i].source.kind == *k))
        })
}

/// Folders of recordings that weren't finished, oldest first.
pub fn unfinished(root: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.join(JOURNAL).is_file())
                .collect()
        })
        .unwrap_or_default();
    all.sort();
    all
}
