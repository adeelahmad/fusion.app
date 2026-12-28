//! What can be recorded, and one source running.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::lock;

pub mod ffmpeg;
#[cfg(target_os = "macos")]
pub mod mac;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Camera,
    Microphone,
    /// What the computer plays: the other side of a call.
    Sound,
    Screen,
    Window,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Camera => "camera",
            Kind::Microphone => "microphone",
            Kind::Sound => "sound",
            Kind::Screen => "screen",
            Kind::Window => "window",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        [
            Kind::Camera,
            Kind::Microphone,
            Kind::Sound,
            Kind::Screen,
            Kind::Window,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }

    pub fn is_picture(self) -> bool {
        matches!(self, Kind::Camera | Kind::Screen | Kind::Window)
    }
}

/// Something that can be recorded here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    /// The app a window belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Its picture's size, when it's known before it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(u32, u32)>,
    /// The one the system would pick.
    #[serde(default)]
    pub usual: bool,
    /// The owner's own ffmpeg input (`recorder.json`): `<format>:<input>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    /// 1080p at most: cameras at 30 pictures a second, screens at 15.
    #[default]
    Good,
    /// As the camera or the screen gives it, 30 pictures a second.
    Best,
}

impl Quality {
    pub fn fps(self, kind: Kind) -> u32 {
        match (self, kind) {
            (Quality::Good, Kind::Screen | Kind::Window) => 15,
            _ => 30,
        }
    }

    /// The size a picture is recorded in: even, and no longer than the quality allows.
    pub fn size(self, (w, h): (u32, u32)) -> (u32, u32) {
        let most = match self {
            Quality::Good => 1920,
            Quality::Best => 4096, // (what H.264 hardware takes)
        };
        let long = w.max(h).max(1);
        let f = if long > most {
            f64::from(most) / f64::from(long)
        } else {
            1.0
        };
        let even = |x: u32| ((f64::from(x) * f).round() as u32).max(2) & !1;
        (even(w), even(h))
    }

    /// Bits a second for a picture: what the encoders are asked for, and what the room on the disk is told by.
    pub fn bits(self, kind: Kind, size: (u32, u32)) -> u32 {
        let (w, h) = self.size(size);
        let each = if kind == Kind::Camera { 0.09 } else { 0.06 };
        let bits = f64::from(w) * f64::from(h) * f64::from(self.fps(kind)) * each;
        (bits as u32).clamp(300_000, 30_000_000)
    }
}

/// When a recording's second `base` was, by the two clocks the sources go by.
#[derive(Debug, Clone, Copy)]
pub struct Zero {
    /// Seconds since 1970.
    pub wall: f64,
    /// The system's own steady clock ([`Backend::host`]).
    pub host: f64,
    pub base: f64,
}

pub enum Goal {
    /// Only shown.
    Look,
    /// Written to `<stem>.<ext>`: a picture as a video readable when cut short, sound as [`crate::sound::Writer`]'s.
    Record {
        stem: PathBuf,
        zero: Zero,
        quality: Quality,
    },
}

/// What a running source shows of itself.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// A small JPEG, a few a second.
    pub picture: Option<Arc<Vec<u8>>>,
    /// How many of them so far.
    pub pictures: u64,
    /// Now, 0 to 1.
    pub level: f32,
    /// Something came from it.
    pub live: bool,
    /// The recording's second its first picture or sound was written; None: the file says it itself.
    pub first: Option<f64>,
    /// Pictures that couldn't be written in time.
    pub missed: u64,
    pub file: Option<PathBuf>,
    /// It stopped by itself, and why.
    pub ended: Option<String>,
}

#[derive(Debug, Default)]
pub struct Meter(Mutex<Seen>);

impl Meter {
    pub fn seen(&self) -> Seen {
        lock(&self.0).clone()
    }

    pub fn picture(&self, jpeg: Vec<u8>) {
        let mut s = lock(&self.0);
        s.picture = Some(Arc::new(jpeg));
        s.pictures += 1;
        s.live = true;
    }

    pub fn heard(&self, level: f32) {
        let mut s = lock(&self.0);
        // up at once, down slowly: what an eye can follow
        s.level = level.max(s.level * 0.85);
        s.live = true;
    }

    pub fn wrote(&self, at: f64) {
        let mut s = lock(&self.0);
        s.live = true;
        s.first.get_or_insert(at);
    }

    pub fn missed(&self) {
        lock(&self.0).missed += 1;
    }

    pub fn file(&self, p: &Path) {
        lock(&self.0).file = Some(p.to_path_buf());
    }

    /// (the first reason is the one that counts)
    pub fn ended(&self, why: impl Into<String>) {
        lock(&self.0).ended.get_or_insert(why.into());
    }
}

/// A source that is on.
pub trait Running: Send {
    /// Turns it off, its file finished.
    fn stop(self: Box<Self>);
}

/// Whether the system lets Fusion use something: `yes`, `no`, or `ask` (it hasn't been asked).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Allowed {
    Yes,
    No,
    Ask,
}

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub sources: Vec<Source>,
    pub camera: Allowed,
    pub microphone: Allowed,
    pub screen: Allowed,
    /// What can't be recorded on this system, in plain words.
    pub notes: Vec<String>,
}

pub trait Backend: Send + Sync {
    fn found(&self) -> Found;
    /// Asks the system's permission for this kind; it answers on the screen, in its own time.
    fn ask(&self, _kind: Kind) -> Result<(), String> {
        Ok(())
    }
    fn open(
        &self,
        source: &Source,
        goal: Goal,
        meter: Arc<Meter>,
    ) -> Result<Box<dyn Running>, String>;
    /// Keeps the computer from falling asleep until what it gives back is dropped.
    fn awake(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }
    /// The steady clock, in seconds.
    fn host(&self) -> f64 {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_even_and_no_longer_than_asked() {
        assert_eq!(Quality::Good.size((3024, 1964)), (1920, 1246));
        assert_eq!(Quality::Good.size((1280, 721)), (1280, 720));
        assert_eq!(Quality::Best.size((5120, 2880)), (4096, 2304));
        assert_eq!(Quality::Good.size((1080, 1920)), (1080, 1920));
    }
}
