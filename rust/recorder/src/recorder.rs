//! The recorder as the app sees it: what can be recorded, looking at it, one recording at a time, the ones being
//! saved, and the owner's sets (`<home>/recorder.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::finish::{Made, put_together};
use crate::source::{Allowed, Backend, Found, Goal, Kind, Meter, Quality, Running, Source, ffmpeg};
use crate::take::{self, Journal, Room, Shared, Track, Want};
use crate::{check, lock, wall};

const FILE: &str = "recorder.json";
/// Previews nobody looks at any more are turned off after this.
const UNSEEN: Duration = Duration::from_secs(10);

/// Sources picked together under a name: "Meeting", "Interview".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Set {
    pub name: String,
    pub sources: Vec<Source>,
    /// The source whose picture leads.
    #[serde(default)]
    pub main: Option<String>,
    #[serde(default)]
    pub quality: Quality,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    sets: Vec<Set>,
    /// What was picked last.
    last: Option<Set>,
    /// ffmpeg inputs of the owner's own.
    sources: Vec<Source>,
}

/// Puts a finished file in the archive: the file, its recording, and where it went.
pub type Keep = Arc<dyn Fn(&Made, &Journal) -> Result<PathBuf, String> + Send + Sync>;

/// Which of these windows to leave out of a screen's picture, by number.
pub type Hide = Arc<dyn Fn(&[Window]) -> Vec<u32> + Send + Sync>;

pub struct Hooks {
    /// ffmpeg's path (it may be downloaded the first time).
    pub ffmpeg: Arc<dyn Fn() -> Result<String, String> + Send + Sync>,
    pub keep: Keep,
    /// The state changed: open pages look again.
    pub changed: Arc<dyn Fn() + Send + Sync>,
    pub room: Room,
    pub hide: Hide,
}

/// A window as the system lists it.
#[derive(Debug, Clone, Default)]
pub struct Window {
    pub id: u32,
    pub app: String,
    pub title: String,
}

struct Look {
    source: Source,
    meter: Arc<Meter>,
    running: Option<Box<dyn Running>>,
}

#[derive(Debug, Clone, Default)]
struct Saving {
    name: String,
    far: f64,
    error: Option<String>,
}

#[derive(Default)]
struct Inner {
    looks: BTreeMap<String, Look>,
    asked: Option<Instant>,
    take: Option<Arc<Shared>>,
    saving: BTreeMap<PathBuf, Saving>,
    /// The last thing that went wrong, or what was saved, until the next start.
    said: Option<Value>,
}

pub struct Recorder {
    home: PathBuf,
    hooks: Hooks,
    backend: OnceLock<Arc<dyn Backend>>,
    inner: Mutex<Inner>,
    speeds: Mutex<BTreeMap<String, Option<f64>>>,
}

impl Recorder {
    pub fn new(home: &Path, hooks: Hooks) -> Arc<Recorder> {
        Arc::new(Recorder {
            home: home.to_path_buf(),
            hooks,
            backend: OnceLock::new(),
            inner: Mutex::default(),
            speeds: Mutex::default(),
        })
    }

    /// Where recordings are while they go.
    pub fn folder(&self) -> PathBuf {
        self.home.join("capture").join("now")
    }

    fn kept(&self) -> Kept {
        std::fs::read(self.home.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn keep(&self, k: &Kept) -> Result<(), String> {
        let to = self.home.join(FILE);
        let tmp = self.home.join(".recorder.json");
        serde_json::to_vec_pretty(k)
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, &to))
            .map_err(|e| format!("{}: {e}", to.display()))
    }

    fn backend(&self) -> Result<Arc<dyn Backend>, String> {
        if let Some(b) = self.backend.get() {
            return Ok(b.clone());
        }
        let exe = (self.hooks.ffmpeg)()?;
        let other = ffmpeg::Ffmpeg::new(&exe, self.kept().sources);
        #[cfg(target_os = "macos")]
        let made: Arc<dyn Backend> =
            Arc::new(crate::source::mac::Mac::new(other, self.hooks.hide.clone()));
        #[cfg(not(target_os = "macos"))]
        let made: Arc<dyn Backend> = Arc::new(other);
        Ok(self.backend.get_or_init(|| made).clone())
    }

    /// `{sources, camera, microphone, screen, notes, sets, last, quality}`
    pub fn choices(&self) -> Result<Value, String> {
        let found = self.backend()?.found();
        let k = self.kept();
        let sets: Vec<Value> = k
            .sets
            .iter()
            .chain(usual(&found, &k.sets).iter())
            .map(|s| shown(s, &found))
            .collect();
        Ok(json!({
            "sources": found.sources, "camera": found.camera, "microphone": found.microphone, "screen": found.screen,
            "notes": found.notes, "sets": sets, "last": k.last.as_ref().map(|s| shown(s, &found)),
        }))
    }

    /// The system asks the owner whether Fusion may use this kind.
    pub fn ask(&self, kind: Kind) -> Result<(), String> {
        self.backend()?.ask(kind)
    }

    pub fn save_set(&self, set: Set) -> Result<(), String> {
        let name = set.name.trim().to_string();
        if name.is_empty() || set.sources.is_empty() {
            return Err("Give the set a name, and pick at least one thing to record.".into());
        }
        let mut k = self.kept();
        let set = Set { name, ..set };
        match k
            .sets
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(&set.name))
        {
            Some(s) => *s = set,
            None => k.sets.push(set),
        }
        self.keep(&k)
    }

    pub fn delete_set(&self, name: &str) -> Result<(), String> {
        let mut k = self.kept();
        k.sets.retain(|s| s.name != name);
        self.keep(&k)
    }

    /// The picked sources as they're called now: by number, else by kind and name (windows, and devices plugged into
    /// another port, get new numbers).
    fn resolve(&self, picked: &[Source]) -> Result<Vec<Source>, String> {
        let here = self.backend()?.found().sources;
        picked
            .iter()
            .map(|p| {
                find(&here, p)
                    .cloned()
                    .ok_or_else(|| format!("{} isn't connected.", p.name))
            })
            .collect()
    }

    /// Turns on what's picked, to be seen and heard but not kept, and turns off the rest. Called again and again while
    /// the page is open.
    pub fn look(self: &Arc<Self>, picked: &[Source]) -> Result<(), String> {
        let (gone, new) = {
            let mut i = lock(&self.inner);
            i.asked = Some(Instant::now());
            if i.take.is_some() {
                return Ok(());
            }
            let off: Vec<String> = i
                .looks
                .keys()
                .filter(|id| !picked.iter().any(|p| p.id == **id))
                .cloned()
                .collect();
            let gone: Vec<Look> = off.iter().filter_map(|id| i.looks.remove(id)).collect();
            let new: Vec<Source> = picked
                .iter()
                .filter(|p| !i.looks.contains_key(&p.id))
                .cloned()
                .collect();
            for s in &new {
                i.looks.insert(
                    s.id.clone(),
                    Look {
                        source: s.clone(),
                        meter: Arc::default(),
                        running: None,
                    },
                );
            }
            (gone, new)
        };
        std::thread::spawn(move || end_all(gone));
        if new.is_empty() {
            return Ok(());
        }
        let backend = self.backend()?;
        for s in new {
            let (me, backend) = (self.clone(), backend.clone());
            std::thread::spawn(move || {
                let meter = match lock(&me.inner).looks.get(&s.id) {
                    Some(l) => l.meter.clone(),
                    None => return,
                };
                match me
                    .resolve(std::slice::from_ref(&s))
                    .and_then(|r| backend.open(&r[0], Goal::Look, meter.clone()))
                {
                    Ok(running) => {
                        let mut i = lock(&me.inner);
                        match i.looks.get_mut(&s.id) {
                            Some(l) if Arc::ptr_eq(&l.meter, &meter) => l.running = Some(running),
                            _ => {
                                drop(i);
                                running.stop(); // (unticked while it started)
                            }
                        }
                    }
                    Err(e) => meter.ended(e),
                }
            });
        }
        let me = self.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let gone = {
                    let mut i = lock(&me.inner);
                    if i.looks.is_empty() {
                        return;
                    }
                    if i.asked.is_some_and(|t| t.elapsed() < UNSEEN) {
                        continue;
                    }
                    std::mem::take(&mut i.looks)
                };
                end_all(gone.into_values().collect());
                return;
            }
        });
        Ok(())
    }

    /// The newest small picture of a source that's on.
    pub fn picture(&self, id: &str) -> Option<Arc<Vec<u8>>> {
        let i = lock(&self.inner);
        if let Some(t) = &i.take {
            return lock(&t.live)
                .iter()
                .find(|l| l.source.id == id)
                .and_then(|l| l.seen.picture.clone());
        }
        i.looks.get(id).and_then(|l| l.meter.seen().picture)
    }

    /// Whether the disk and the computer can keep up with these.
    pub fn check(&self, picked: &[Source], q: Quality) -> Result<Value, String> {
        let sources = self.resolve(picked)?;
        std::fs::create_dir_all(self.folder()).map_err(|e| e.to_string())?;
        let shape: Vec<String> = sources
            .iter()
            .filter(|s| s.kind.is_picture())
            .map(|s| format!("{}{:?}", s.kind.as_str(), s.size))
            .collect();
        let shape = format!("{q:?} {}", shape.join(" "));
        let known = lock(&self.speeds).get(&shape).copied();
        let speed = match known {
            Some(s) => s,
            None => {
                let exe = (self.hooks.ffmpeg)()?;
                let enc = ffmpeg::Ffmpeg::new(&exe, Vec::new()).encoder();
                let s = check::speed(&exe, enc, &sources, q);
                lock(&self.speeds).insert(shape, s);
                s
            }
        };
        Ok(check::answer(
            (self.hooks.room)(&self.folder()),
            check::per_hour(&sources, q),
            speed,
        ))
    }

    /// Starts everything in the set at once. Only a press of the owner's reaches this.
    /// `title`: what the recording is called (the page's own words and time); empty: the set's name.
    pub fn start(
        self: &Arc<Self>,
        set: &Set,
        title: &str,
        agreed: Vec<String>,
    ) -> Result<(), String> {
        if set.sources.is_empty() {
            return Err("Pick at least one thing to record.".into());
        }
        let backend = self.backend()?;
        let sources = self.resolve(&set.sources)?;
        let folder = self.folder().join(format!("{:.0}", wall() * 1000.0));
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        if (self.hooks.room)(&folder).is_some_and(|f| f < 2 * take::LEAST_ROOM) {
            let _ = std::fs::remove_dir(&folder);
            return Err("The disk is nearly full. Make room before you record.".into());
        }
        // (the picked one may have a new number now)
        let main = set.main.as_ref().and_then(|m| {
            let n = set.sources.iter().position(|s| s.id == *m)?;
            Some(sources[n].id.clone())
        });
        let shared = Shared::new(Journal {
            name: Some(title.trim())
                .filter(|t| !t.is_empty())
                .unwrap_or(set.name.trim())
                .to_string(),
            began: wall(),
            quality: set.quality,
            main,
            agreed,
            tracks: sources
                .into_iter()
                .map(|source| Track {
                    source,
                    pieces: Vec::new(),
                })
                .collect(),
            gaps: Vec::new(),
            seconds: 0.0,
            stopped: false,
        });
        let looks = {
            let mut i = lock(&self.inner);
            if i.take.is_some() {
                let _ = std::fs::remove_dir(&folder);
                return Err("A recording is going already.".into());
            }
            i.take = Some(shared.clone());
            i.said = None;
            std::mem::take(&mut i.looks)
        };
        let mut k = self.kept();
        k.last = Some(set.clone());
        let _ = self.keep(&k); // (only what's ticked next time)
        (self.hooks.changed)();
        let me = self.clone();
        std::thread::Builder::new()
            .name("fusion-recorder".into())
            .spawn(move || {
                // most cameras can be open once: the previews go first
                end_all(looks.into_values().collect());
                let got = take::run(&backend, &folder, &shared, &me.hooks.room);
                lock(&me.inner).take = None;
                match got {
                    Ok(Want::Drop) => {
                        let _ = std::fs::remove_dir_all(&folder);
                    }
                    Ok(_) => me.finish(&folder),
                    Err(e) => {
                        let _ = std::fs::remove_dir_all(&folder);
                        lock(&me.inner).said = Some(json!({"error": e}));
                    }
                }
                (me.hooks.changed)();
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Pause, go on, stop, or throw away. False: nothing is being recorded.
    pub fn want(&self, w: Want) -> bool {
        let t = lock(&self.inner).take.clone();
        if let Some(t) = &t {
            t.ask(w);
        }
        (self.hooks.changed)();
        t.is_some()
    }

    /// Stops, and waits until everything is on the disk (Fusion is ending). It's put together at the next start.
    pub fn end(&self, wait: Duration) {
        self.want(Want::Stop);
        let t = Instant::now();
        while lock(&self.inner).take.is_some() && t.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Recordings a crash (or an end of Fusion) left, put together now, in the background.
    pub fn recover(self: &Arc<Self>) {
        let now = lock(&self.inner).take.is_some();
        let left = take::unfinished(&self.folder());
        if now || left.is_empty() {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            for f in left {
                me.finish(&f);
                (me.hooks.changed)();
            }
        });
    }

    /// Tries again the ones that couldn't be saved.
    pub fn again(self: &Arc<Self>) {
        self.recover();
    }

    fn finish(&self, folder: &Path) {
        let Some(j) = Journal::load(folder) else {
            return;
        };
        {
            let mut i = lock(&self.inner);
            if i.saving.get(folder).is_some_and(|s| s.error.is_none()) {
                return; // (being saved already)
            }
            i.saving.insert(
                folder.to_path_buf(),
                Saving {
                    name: j.name.clone(),
                    ..Saving::default()
                },
            );
        }
        (self.hooks.changed)();
        let far = |x: f64| {
            if let Some(s) = lock(&self.inner).saving.get_mut(folder) {
                s.far = x;
            }
        };
        let made = (self.hooks.ffmpeg)()
            .and_then(|exe| put_together(&exe, folder, &j, &far))
            .and_then(|m| (self.hooks.keep)(&m, &j).map(|to| (m, to)));
        let mut i = lock(&self.inner);
        match made {
            Ok((m, to)) => {
                i.saving.remove(folder);
                let name = to.file_name().map(|n| n.to_string_lossy().into_owned());
                i.said = Some(json!({"saved": name, "path": to, "seconds": m.seconds,
                    "cut": !j.stopped}));
                drop(i);
                let _ = std::fs::remove_dir_all(folder);
            }
            Err(e) if e == "Nothing was recorded." => {
                i.saving.remove(folder);
                i.said = Some(json!({"error": e}));
                drop(i);
                let _ = std::fs::remove_dir_all(folder);
            }
            Err(e) => {
                if let Some(s) = i.saving.get_mut(folder) {
                    s.error = Some(e);
                }
            }
        }
    }

    /// Whether something is being recorded now (paused doesn't count).
    pub fn recording(&self) -> bool {
        let take = lock(&self.inner).take.clone();
        take.is_some_and(|t| !t.paused())
    }

    /// `{state, seconds, tracks, looks, saving, said, warning}`; `state` is off, starting, recording or paused.
    pub fn status(&self) -> Value {
        let i = lock(&self.inner);
        let mut v = json!({"state": "off", "seconds": 0.0, "tracks": [], "warning": null});
        if let Some(t) = &i.take {
            let state = if !*lock(&t.started) {
                "starting"
            } else if t.paused() {
                "paused"
            } else {
                "recording"
            };
            let live: Vec<Value> = lock(&t.live)
                .iter()
                .map(|l| {
                    json!({"id": l.source.id, "kind": l.source.kind, "name": l.source.name, "app": l.source.app,
                        "level": l.seen.level, "pictures": l.seen.pictures, "missed": l.seen.missed, "lost": l.lost})
                })
                .collect();
            let name = lock(&t.journal).name.clone();
            v = json!({"state": state, "name": name, "seconds": t.seconds(), "tracks": live,
                "warning": *lock(&t.warning)});
        }
        let looks: Vec<Value> = i
            .looks
            .values()
            .map(|l| {
                let s = l.meter.seen();
                json!({"id": l.source.id, "kind": l.source.kind, "level": s.level, "pictures": s.pictures,
                    "live": s.live, "error": s.ended})
            })
            .collect();
        let saving: Vec<Value> = i
            .saving
            .values()
            .map(|s| json!({"name": s.name, "far": s.far, "error": s.error}))
            .collect();
        v["looks"] = Value::Array(looks);
        v["saving"] = Value::Array(saving);
        v["said"] = i.said.clone().unwrap_or(Value::Null);
        v
    }
}

fn end_all(looks: Vec<Look>) {
    std::thread::scope(|s| {
        for l in looks {
            if let Some(r) = l.running {
                s.spawn(move || r.stop());
            }
        }
    });
}

fn find<'a>(here: &'a [Source], p: &Source) -> Option<&'a Source> {
    here.iter()
        .find(|s| s.id == p.id && s.kind == p.kind && (s.kind != Kind::Window || s.app == p.app))
        .or_else(|| {
            here.iter()
                .find(|s| s.kind == p.kind && s.name == p.name && s.app == p.app)
        })
}

/// A set as the page shows it: its sources under their present numbers, the missing ones said.
fn shown(set: &Set, found: &Found) -> Value {
    let mut main = set.main.clone();
    let mut sources = Vec::new();
    let mut missing = Vec::new();
    for s in &set.sources {
        match find(&found.sources, s) {
            Some(h) => {
                if main.as_ref() == Some(&s.id) {
                    main = Some(h.id.clone());
                }
                sources.push(h.clone());
            }
            None => missing.push(s.name.clone()),
        }
    }
    json!({"name": set.name, "sources": sources, "missing": missing, "main": main, "quality": set.quality})
}

/// Sets to start from, until the owner has their own by these names.
fn usual(found: &Found, own: &[Set]) -> Vec<Set> {
    let of = |k: Kind| {
        let all: Vec<&Source> = found.sources.iter().filter(|s| s.kind == k).collect();
        all.iter()
            .find(|s| s.usual)
            .or(all.first())
            .map(|s| (*s).clone())
    };
    let every = |k: Kind| found.sources.iter().filter(move |s| s.kind == k).cloned();
    let meeting: Vec<Source> = [Kind::Screen, Kind::Microphone, Kind::Sound]
        .into_iter()
        .filter_map(of)
        .collect();
    let interview: Vec<Source> = every(Kind::Camera).chain(every(Kind::Microphone)).collect();
    [("Meeting", meeting), ("Interview", interview)]
        .into_iter()
        .filter(|(n, s)| !s.is_empty() && !own.iter().any(|o| o.name.eq_ignore_ascii_case(n)))
        .map(|(n, sources)| Set {
            name: n.into(),
            sources,
            main: None,
            quality: Quality::Good,
        })
        .collect()
}

/// Whether any of these kinds isn't allowed yet, for the page's first line.
pub fn refused(found: &Found, kind: Kind) -> bool {
    let a = match kind {
        Kind::Camera => found.camera,
        Kind::Microphone => found.microphone,
        Kind::Sound | Kind::Screen | Kind::Window => found.screen,
    };
    a == Allowed::No
}
