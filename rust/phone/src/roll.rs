//! The camera roll that sends itself (ADR-195): each new photo and video of this device goes to the owner's Fusion, once,
//! as it was taken, when the app is open and when iOS gives it time in the background. Off until the owner turns it on.
//! Nothing on the device is ever changed or deleted.
//!
//! What's in the camera roll is the device's to say ([`Camera`]). Here is which of them go, in what order, and that one
//! Fusion has already isn't sent again.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::client::{Client, Problem};
use crate::outbox;
use crate::sent;
use crate::store::Folder;
use crate::when::Clock;

/// What the owner chose, and how far it is.
pub const FILE: &str = "roll.json";
/// The ones that went, a line for each.
const WENT: &str = "roll-went.txt";
/// How many may wait in the outbox at once: a device without room for its photos twice.
const MOST: usize = 5;
/// After so many that can't be read, one after another, something else is wrong.
const PATIENCE: usize = 10;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Roll {
    pub on: bool,
    /// Videos too.
    pub videos: bool,
    /// Over mobile data too, not only Wi-Fi.
    pub mobile: bool,
    /// Only what was taken since then (seconds); 0: everything.
    pub since: f64,
    /// How many are still to go, when it was last looked.
    pub left: Option<usize>,
    /// How many went from this device.
    pub went: usize,
    /// Why it stopped the last time; "": it didn't.
    pub why: String,
}

impl Default for Roll {
    fn default() -> Roll {
        Roll {
            on: false,
            videos: true,
            mobile: false,
            since: 0.0,
            left: None,
            went: 0,
            why: String::new(),
        }
    }
}

impl Roll {
    pub fn of(folder: &Folder) -> Roll {
        folder.read(FILE).unwrap_or_default()
    }

    pub fn change(folder: &Folder, f: impl FnOnce(&mut Roll)) -> Result<(), String> {
        folder.edit(FILE, f)
    }

    /// How it's going, in a line.
    pub fn say(&self) -> String {
        if !self.on {
            return "Off".into();
        }
        let n = |x: usize| crate::when::count(x as u64, "photo");
        match (self.left, self.why.as_str()) {
            (_, why) if !why.is_empty() => why.into(),
            (Some(0), _) if self.went > 0 => format!("All sent, {} from this device", n(self.went)),
            (Some(0), _) => "Your Fusion has them all".into(),
            (Some(left), _) => format!("{} to go", n(left)),
            (None, _) => "On".into(),
        }
    }
}

/// One photo or video of the camera roll.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// The device's own name for it, which never changes.
    pub id: String,
    /// When it was taken, in seconds.
    pub at: f64,
}

/// Its files, copied out of the camera roll.
#[derive(Clone, Debug, PartialEq)]
pub struct Copied {
    /// `IMG_0412.HEIC`.
    pub name: String,
    pub file: PathBuf,
    /// The moving part of a Live Photo.
    pub live: Option<PathBuf>,
}

pub trait Camera {
    /// What's there since then, newest first.
    fn shots(&self, since: f64, videos: bool) -> Result<Vec<Shot>, String>;
    /// Copy one into this folder, from iCloud when only that has it.
    fn copy(&self, id: &str, into: &Path) -> Result<Copied, String>;
}

/// `2026-01-31 10.10.10 IMG_0412.HEIC`: its day is there even where the file itself doesn't say it (a screenshot), and two
/// devices' IMG_0412 are two photos.
fn named(clock: &Clock, at: f64, name: &str) -> String {
    if at > 0.0 {
        format!("{} {name}", clock.second(at))
    } else {
        name.into()
    }
}

/// The name its moving part goes under: Fusion keeps it beside the photo.
fn moving(name: &str, live: &Path) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let ext = live.extension().unwrap_or_default().to_string_lossy();
    let ext = if ext.is_empty() { "MOV".into() } else { ext };
    format!("{stem}.live.{ext}")
}

/// The outbox's id for one: the same each time, so that one that's sent twice is there once.
fn id_of(shot: &str, part: char) -> String {
    let sum = Sha1::digest(shot.as_bytes());
    let hex: String = sum.iter().take(12).map(|b| format!("{b:02x}")).collect();
    format!("roll{part}{hex}")
}

fn went(folder: &Folder) -> HashSet<String> {
    fs::read_to_string(folder.at(WENT))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn note(folder: &Folder, id: &str) -> Result<(), String> {
    File::options()
        .create(true)
        .append(true)
        .open(folder.at(WENT))
        .and_then(|mut f| writeln!(f, "{id}"))
        .map_err(|e| format!("What was sent wasn't kept on this device: {e}"))
}

/// Forget what went: paired with another Fusion, it all goes there too.
pub(crate) fn start_over(folder: &Folder) -> Result<(), String> {
    folder.remove(WENT)?;
    folder.remove(FILE)
}

/// Send what's new, newest first, until all of it went or `enough`. How many went now. Blocking; only one at a time.
pub fn turn(
    folder: &Folder,
    camera: &dyn Camera,
    client: &Client<'_>,
    clock: &Clock,
    enough: &dyn Fn() -> bool,
) -> Result<usize, Problem> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = match ONE.try_lock() {
        Ok(one) => one,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return Ok(0),
    };
    if !Roll::of(folder).on {
        return Ok(0);
    }
    let mut count = 0;
    let done = go(folder, camera, client, clock, enough, &mut count);
    let why = match &done {
        Err(Problem::Unreachable) => "Waiting for your Fusion to answer".to_string(),
        Err(e) => e.to_string(),
        Ok(()) => String::new(),
    };
    Roll::change(folder, |r| r.why = why).map_err(Problem::Said)?;
    done.map(|()| count)
}

fn go(
    folder: &Folder,
    camera: &dyn Camera,
    client: &Client<'_>,
    clock: &Clock,
    enough: &dyn Fn() -> bool,
    count: &mut usize,
) -> Result<(), Problem> {
    let r = Roll::of(folder);
    let had = went(folder);
    let mut todo = camera.shots(r.since, r.videos).map_err(Problem::Said)?;
    todo.retain(|s| !had.contains(&s.id));
    let mut left = todo.len();
    let say = |left: usize, went: usize| {
        Roll::change(folder, |r| {
            r.left = Some(left);
            r.went += went;
        })
        .map_err(Problem::Said)
    };
    say(left, 0)?;
    // (before anything is copied: there may be nobody to send it to)
    if left > 0 {
        client.json("GET", "hello", None)?;
    }
    let desk = folder.at("roll");
    let mut unread = (0, String::new());
    for shot in &todo {
        if enough() || !Roll::of(folder).on {
            return Ok(());
        }
        let waits = outbox::waiting(folder);
        if waits.iter().filter(|w| w.id.starts_with("roll")).count() >= MOST {
            return Err(Problem::Said(
                "Some photos wait to be sent. Look under Capture.".into(),
            ));
        }
        // (what was left there by an app that was stopped)
        let _ = fs::remove_dir_all(&desk);
        fs::create_dir_all(&desk)
            .map_err(|e| Problem::Said(format!("There's no room on this device: {e}")))?;
        let copied = match camera.copy(&shot.id, &desk) {
            Ok(c) => c,
            Err(why) => {
                unread = (unread.0 + 1, why);
                if unread.0 >= PATIENCE {
                    break;
                }
                continue;
            }
        };
        let sent = one(folder, client, clock, shot, &copied);
        let _ = fs::remove_dir_all(&desk);
        let new = sent?;
        left -= 1;
        *count += usize::from(new);
        say(left, usize::from(new))?;
        unread.0 = 0;
    }
    match unread {
        (_, why) if !why.is_empty() => Err(Problem::Said(format!(
            "Some photos couldn't be read, and are tried again: {why}"
        ))),
        _ => Ok(()),
    }
}

/// Hand one to the outbox, and send it. False: Fusion has it already.
fn one(
    folder: &Folder,
    client: &Client<'_>,
    clock: &Clock,
    shot: &Shot,
    c: &Copied,
) -> Result<bool, Problem> {
    let mine = sent::mine(&c.file).map_err(Problem::Said)?;
    let has = match sent::known(client, &mine) {
        Ok(k) => k.is_some(),
        // (this device may add, but not look)
        Err(Problem::Said(_)) => false,
        Err(e) => return Err(e),
    };
    if has {
        note(folder, &shot.id).map_err(Problem::Said)?;
        return Ok(false);
    }
    let name = named(clock, shot.at, &c.name);
    let mut ids = vec![give(folder, &id_of(&shot.id, 'p'), &name, &c.file)?];
    if let Some(live) = &c.live {
        ids.push(give(
            folder,
            &id_of(&shot.id, 'v'),
            &moving(&name, live),
            live,
        )?);
    }
    // (from here on it's the outbox's to send, whatever happens to this app)
    note(folder, &shot.id).map_err(Problem::Said)?;
    for id in ids {
        outbox::send_one(folder, client, &id)?;
    }
    Ok(true)
}

fn give(folder: &Folder, id: &str, name: &str, from: &Path) -> Result<String, Problem> {
    let to = outbox::place(folder, id, name).map_err(Problem::Said)?;
    fs::rename(from, &to)
        .map_err(|e| Problem::Said(format!("This wasn't kept on the device: {e}")))?;
    outbox::keep(&to).map_err(Problem::Said)?;
    Ok(id.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Answer;
    use crate::client::tests::{account, fake, say};
    use serde_json::json;
    use std::cell::RefCell;
    use std::sync::Arc;

    const CLOCK: Clock = Clock {
        now: 1_800_000_000,
        offset: |_| 3600,
    };

    /// (one turn at a time is the whole process's rule: these two would keep each other out)
    static ALONE: Mutex<()> = Mutex::new(());

    /// `(id, when, name, contents, moves)`.
    type Taken = (&'static str, f64, &'static str, &'static str, bool);
    struct Fake(RefCell<Vec<Taken>>);

    impl Camera for Fake {
        fn shots(&self, since: f64, videos: bool) -> Result<Vec<Shot>, String> {
            let mut all: Vec<Shot> = self
                .0
                .borrow()
                .iter()
                .filter(|s| s.1 >= since && (videos || !s.2.ends_with("MOV")))
                .map(|s| Shot {
                    id: s.0.into(),
                    at: s.1,
                })
                .collect();
            all.sort_by(|a, b| b.at.total_cmp(&a.at));
            Ok(all)
        }

        fn copy(&self, id: &str, into: &Path) -> Result<Copied, String> {
            let all = self.0.borrow();
            let s = all.iter().find(|s| s.0 == id).ok_or("gone")?;
            if s.3.is_empty() {
                return Err("iCloud doesn't answer".into());
            }
            let file = into.join(s.2);
            fs::write(&file, s.3).map_err(|e| e.to_string())?;
            let live = s.4.then(|| into.join("moves.MOV"));
            if let Some(l) = &live {
                fs::write(l, "moves").map_err(|e| e.to_string())?;
            }
            Ok(Copied {
                name: s.2.into(),
                file,
                live,
            })
        }
    }

    fn at(url: &str) -> String {
        url.rsplit_once("/phone/v1/").unwrap().1.to_string()
    }

    #[test]
    fn each_photo_goes_once_and_not_when_fusion_has_it() {
        let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let camera = Fake(RefCell::new(vec![
            ("A/1", 1_700_000_000.0, "IMG_1.HEIC", "one", true),
            ("B/2", 1_700_100_000.0, "IMG_2.PNG", "two", false),
            ("C/3", 1_700_200_000.0, "IMG_3.MOV", "film", false),
        ]));
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let heard = calls.clone();
        let two = sent::Mine {
            name: String::new(),
            size: 3,
            key: String::new(),
        };
        let h = fake(move |c| {
            let p = at(&c.url);
            if !p.starts_with("known") && p != "hello" {
                heard.lock().unwrap().push(p.clone());
            }
            let has = p.starts_with("known") && p.ends_with(&format!("size={}", two.size));
            // ("one" and "two" are as long: Fusion has the second, by its key)
            let key = Sha1::digest(b"3two");
            let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
            if has && p.contains(&key) {
                say(200, &json!({"ref": "x9", "name": "two.png"}))
            } else {
                say(200, &json!({"kept": "2026-01-01/x"}))
            }
        });
        let a = account();
        let c = Client::new(&h, &a, "t");
        let go = || turn(&f, &camera, &c, &CLOCK, &|| false);
        // off until it's turned on
        assert_eq!(go(), Ok(0));
        Roll::change(&f, |r| r.on = true).unwrap();
        assert_eq!(go(), Ok(2));
        let said = calls.lock().unwrap().clone();
        let names: Vec<&str> = said
            .iter()
            .map(|p| p.split("name=").nth(1).unwrap().split('&').next().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "2023-11-17%2006.46.40%20IMG_3.MOV",
                "2023-11-14%2023.13.20%20IMG_1.HEIC",
                "2023-11-14%2023.13.20%20IMG_1.live.MOV"
            ],
            "newest first, with its moving part"
        );
        let r = Roll::of(&f);
        assert_eq!((r.left, r.went, r.why.as_str()), (Some(0), 2, ""));
        assert_eq!(r.say(), "All sent, 2 photos from this device");
        assert!(outbox::waiting(&f).is_empty());
        // nothing twice, and only the new one the next time
        camera
            .0
            .borrow_mut()
            .push(("D/4", 1_700_300_000.0, "IMG_4.JPG", "four", false));
        assert_eq!(go(), Ok(1));
        assert_eq!(go(), Ok(0));
        assert_eq!(calls.lock().unwrap().len(), 4);
    }

    #[test]
    fn waits_for_fusion_and_goes_around_one_that_cant_be_read() {
        let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let camera = Fake(RefCell::new(vec![
            ("A", 1_700_000_000.0, "IMG_1.JPG", "one", false),
            ("B", 1_700_100_000.0, "IMG_2.JPG", "", false),
        ]));
        Roll::change(&f, |r| r.on = true).unwrap();
        let a = account();
        let h = fake(|_| Err("asleep".into()));
        let away = turn(&f, &camera, &Client::new(&h, &a, "t"), &CLOCK, &|| false);
        assert_eq!(away, Err(Problem::Unreachable));
        assert_eq!(Roll::of(&f).left, Some(2));
        assert_eq!(Roll::of(&f).say(), "Waiting for your Fusion to answer");
        assert!(
            outbox::waiting(&f).is_empty(),
            "nothing is copied for nobody"
        );
        let h = fake(|_| -> Result<Answer, String> { say(200, &json!({})) });
        let c = Client::new(&h, &a, "t");
        assert!(matches!(
            turn(&f, &camera, &c, &CLOCK, &|| false),
            Err(Problem::Said(why)) if why.contains("iCloud doesn't answer")
        ));
        assert_eq!(Roll::of(&f).left, Some(1));
        // it's there now
        camera.0.borrow_mut()[1].3 = "two";
        assert_eq!(turn(&f, &camera, &c, &CLOCK, &|| false), Ok(1));
        // only what's new from now on
        Roll::change(&f, |r| r.since = 1_750_000_000.0).unwrap();
        camera
            .0
            .borrow_mut()
            .push(("Z", 1_600_000_000.0, "IMG_0.JPG", "old", false));
        assert_eq!(turn(&f, &camera, &c, &CLOCK, &|| false), Ok(0));
        // stopped halfway, it goes on the next time
        Roll::change(&f, |r| r.since = 0.0).unwrap();
        assert_eq!(turn(&f, &camera, &c, &CLOCK, &|| true), Ok(0));
        assert_eq!(turn(&f, &camera, &c, &CLOCK, &|| false), Ok(1));
    }
}
