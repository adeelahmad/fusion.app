//! Dictating with the keyboard (ADR-175). iOS lets no keyboard use the microphone, so the keyboard asks the app, which
//! listens, also from behind the app that's being typed in, until the person says it's enough. The two talk through two
//! small files in the folder they share: what the keyboard asked for, and what the app heard so far.
//!
//! The app listens only for a wish of the keyboard's that's a few seconds old: a link alone turns no microphone on.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::store::Folder;
use crate::talk::Talk;

const ASKED: &str = "dictate-asked.json";
const SAID: &str = "dictate.json";
/// How long the app has to open after the keyboard asked, in ms.
const FRESH: i64 = 60_000;
/// The app says at least this often that it still listens.
const BEAT: i64 = 1000;
/// Not a word from it for this long: it was closed.
const GONE: i64 = 6000;
/// What was heard goes in by itself when the keyboard comes back within this time.
const KEPT: i64 = 120_000;
/// The app is slow to open, or didn't: say what to do.
const SLOW: i64 = 4000;
/// It stops by itself after this long without a new word, and after this long in all.
const SILENCE: i64 = 60_000;
const LONGEST: i64 = 15 * 60_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    #[default]
    No,
    /// That was all: give the words.
    Enough,
    /// Throw them away.
    Drop,
}

/// What the keyboard asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asked {
    /// When it was asked, in ms: its name too. 0: nothing is asked for.
    pub id: i64,
    pub end: End,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    #[default]
    Listening,
    /// The last words are being worked out.
    Finishing,
    Done,
}

/// What the app heard.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Said {
    pub id: i64,
    pub how: How,
    pub text: String,
    /// The words being said now.
    pub now: String,
    /// What went wrong.
    pub why: String,
    pub at: i64,
}

impl Folder {
    /// The keyboard wants the app to listen. The wish's id.
    pub fn ask_to_listen(&self, now: i64) -> Result<i64, String> {
        self.remove(SAID)?;
        self.write(
            ASKED,
            &Asked {
                id: now,
                end: End::No,
            },
        )?;
        Ok(now)
    }

    pub fn stop_listening(&self, id: i64, end: End) -> Result<(), String> {
        let now = crate::now_ms();
        // (nobody is there to throw the words away: it's done here)
        if end == End::Drop
            && self
                .said()
                .is_none_or(|s| s.how == How::Done || gone(&s, now))
        {
            return self.forget_said();
        }
        self.write(ASKED, &Asked { id, end })
    }

    fn asked(&self) -> Asked {
        self.read(ASKED).unwrap_or_default()
    }

    /// The wish the app should listen for now; None: nobody asked just now, or it's being done.
    pub fn wants_to_dictate(&self, now: i64) -> Option<i64> {
        let a = self.asked();
        let fresh = a.id > 0 && (0..FRESH).contains(&(now - a.id)) && a.end == End::No;
        (fresh && self.said().is_none_or(|s| s.id != a.id)).then_some(a.id)
    }

    /// The app can't listen now: the keyboard says why.
    pub fn cannot_listen(&self, id: i64, why: &str, now: i64) {
        let said = Said {
            id,
            how: How::Done,
            why: why.into(),
            at: now,
            ..Said::default()
        };
        let _ = self.write(SAID, &said);
    }

    pub fn said(&self) -> Option<Said> {
        self.read(SAID)
    }

    /// Nothing of what was said stays on the device.
    pub fn forget_said(&self) -> Result<(), String> {
        self.remove(ASKED)?;
        self.remove(SAID)
    }

    /// What the keyboard finds when it comes up: words said for it a moment ago, or being said now.
    pub fn dictating(&self, now: i64) -> Option<i64> {
        let a = self.asked();
        let s = self.said().filter(|s| s.id == a.id && a.id > 0)?;
        if a.end == End::Drop || now - s.at > KEPT {
            let _ = self.forget_said();
            return None;
        }
        Some(a.id)
    }
}

/// What the app does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Listen,
    /// Turn the microphone off; the last words are still coming.
    Quiet,
    /// It's over: close.
    Over,
}

/// The app's side: one dictation, from the first word until the keyboard has them.
pub struct Dictation {
    folder: Folder,
    talk: Arc<Talk>,
    said: Said,
    /// When there was last a new word.
    word_at: i64,
}

impl Dictation {
    /// `talk`: one made with [`Talk::dictation`].
    pub fn begin(folder: Folder, talk: Arc<Talk>, id: i64, now: i64) -> Dictation {
        let said = Said {
            id,
            at: now,
            ..Said::default()
        };
        let _ = folder.write(SAID, &said);
        Dictation {
            folder,
            talk,
            said,
            word_at: now,
        }
    }

    /// Enough, said in the app itself.
    pub fn enough(&mut self) {
        if self.said.how == How::Listening {
            self.said.how = How::Finishing;
            self.talk.no_more();
        }
    }

    /// It can't go on: what was heard is kept.
    pub fn trouble(&mut self, why: &str) {
        self.said.why = why.into();
        self.enough();
    }

    /// Something was wrong: the app says it too, for the keyboard isn't seen from there.
    pub fn failed(&self) -> bool {
        !self.said.why.is_empty()
    }

    /// Several times a second: give the keyboard what's new, and hear whether it's enough.
    pub fn beat(&mut self, now: i64) -> Next {
        if self.said.how == How::Done {
            return Next::Over;
        }
        let asked = self.folder.asked();
        if asked.id != self.said.id || asked.end == End::Drop {
            // (another wish, or none any more: nobody waits for these words)
            self.said.how = How::Done;
            self.talk.no_more();
            if asked.id == self.said.id {
                let _ = self.folder.forget_said();
            }
            return Next::Over;
        }
        let d = self.talk.dictated();
        let new = d.text != self.said.text || d.now != self.said.now;
        if new {
            self.word_at = now;
        }
        if asked.end == End::Enough || now - self.word_at > SILENCE || now - asked.id > LONGEST {
            self.enough();
        }
        let was = self.said.how;
        if was == How::Finishing && d.waits == 0 {
            self.said.how = How::Done;
        }
        if self.said.why.is_empty() {
            self.said.why = d.why;
        }
        if new || self.said.how != was || was == How::Finishing || now - self.said.at >= BEAT {
            (self.said.text, self.said.now, self.said.at) = (d.text, d.now, now);
            // (not written this once: the next beat is a moment away)
            if self.folder.write(SAID, &self.said).is_err() && self.said.how == How::Done {
                self.said.how = How::Finishing;
            }
        }
        match self.said.how {
            How::Listening => Next::Listen,
            How::Finishing => Next::Quiet,
            How::Done => Next::Over,
        }
    }
}

/// Whether the app that wrote this is still there.
pub fn gone(s: &Said, now: i64) -> bool {
    s.how != How::Done && now - s.at > GONE
}

/// What the keyboard makes of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// The app isn't open yet. `slow`: it should have been.
    Opening {
        slow: bool,
    },
    /// The words so far.
    So(String),
    Finishing(String),
    /// All of them, to put in.
    All(String),
    /// Nothing came of it.
    Nothing(String),
}

/// `said`: what the app wrote for the wish `id`.
pub fn heard(id: i64, said: Option<&Said>, now: i64) -> Heard {
    let Some(s) = said.filter(|s| s.id == id) else {
        return if now - id < FRESH {
            Heard::Opening {
                slow: now - id > SLOW,
            }
        } else {
            Heard::Nothing("Fusion didn't open, so nothing was heard.".into())
        };
    };
    // (words still being worked out when the app was closed are the nearest there is)
    let so = [s.text.trim(), s.now.trim()];
    let so = so.join(" ").trim().to_string();
    if s.how == How::Done || gone(s, now) {
        return match (so.is_empty(), s.why.is_empty()) {
            (false, _) => Heard::All(so),
            (_, false) => Heard::Nothing(s.why.clone()),
            _ => Heard::Nothing(
                "Fusion heard no words. Tap Try again and speak a little louder.".into(),
            ),
        };
    }
    if s.how == How::Finishing {
        Heard::Finishing(so)
    } else {
        Heard::So(so)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> (tempfile::TempDir, Folder) {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        (d, f)
    }

    #[test]
    fn the_app_listens_only_when_the_keyboard_just_asked() {
        let (_d, f) = folder();
        assert_eq!(f.wants_to_dictate(5_000), None, "a link by itself");
        f.ask_to_listen(10_000).unwrap();
        assert_eq!(f.wants_to_dictate(12_000), Some(10_000));
        assert_eq!(f.wants_to_dictate(10_000 + FRESH), None, "long ago");
        assert_eq!(f.wants_to_dictate(9_000), None, "a clock set back");
        let talk = crate::talk::tests::hears_nothing();
        let mut d = Dictation::begin(f.clone(), talk, 10_000, 12_000);
        assert_eq!(f.wants_to_dictate(12_500), None, "once");
        assert_eq!(d.beat(12_600), Next::Listen);
        assert_eq!(f.dictating(13_000), Some(10_000));
        f.stop_listening(10_000, End::Drop).unwrap();
        assert_eq!(d.beat(13_000), Next::Over);
        assert!(f.said().is_none(), "thrown away");
        assert_eq!(f.wants_to_dictate(13_100), None);
    }

    #[test]
    fn it_ends_when_nobody_speaks_and_words_nobody_took_go() {
        let (_d, f) = folder();
        f.ask_to_listen(1000).unwrap();
        let talk = crate::talk::tests::hears_nothing();
        let mut d = Dictation::begin(f.clone(), talk, 1000, 1000);
        assert_eq!(d.beat(2000), Next::Listen);
        assert_eq!(d.beat(1000 + SILENCE + 1), Next::Over);
        let s = f.said().unwrap();
        assert_eq!((s.how, s.text.as_str()), (How::Done, ""));
        assert_eq!(f.dictating(s.at + KEPT + 1), None);
        assert!(f.said().is_none());
    }

    #[test]
    fn a_closed_app_is_noticed() {
        let s = Said {
            at: 1000,
            ..Said::default()
        };
        assert!(!gone(&s, 1000 + GONE) && gone(&s, 1001 + GONE));
        let done = Said {
            how: How::Done,
            ..s
        };
        assert!(!gone(&done, 1_000_000));
    }
}
