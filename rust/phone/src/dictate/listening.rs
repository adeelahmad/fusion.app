//! The app's side: it listens, and writes down what it heard for the keyboard. Only where there's a conversation out
//! loud to listen with (the `talk` feature), which Fusion.app on a computer leaves out.

use std::sync::Arc;

use super::{End, How, SAID, Said};
use crate::store::Folder;
use crate::talk::Talk;

/// The app says at least this often that it still listens.
const BEAT: i64 = 1000;
/// It stops by itself after this long without a new word, and after this long in all.
pub(super) const SILENCE: i64 = 60_000;
const LONGEST: i64 = 15 * 60_000;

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
