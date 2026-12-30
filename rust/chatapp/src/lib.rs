//! What talking to Fusion from a chat app needs, whichever app it is (ADR-207). A bot crate (`fusion-telegram`,
//! `fusion-mattermost`) brings only its app's own protocol and who it lets in; from here it takes:
//!
//! - [`app_api`]: Fusion's own API on this machine;
//! - [`ask`]: a question asked, waited for, and its answer with its sources;
//! - [`words`]: commands read, and what a search, a status and an error say;
//! - [`format`]: text cut to a message's length, and the HTML some apps take;
//! - [`plain`]: answers as Markdown that can't make a chat app fetch or shout anything;
//! - [`keep`]: secrets, pairing codes, files written whole;
//! - [`Strangers`]: the one short reply an hour that somebody who isn't let in gets.

#![deny(unsafe_code)]

pub mod app_api;
pub mod ask;
pub mod format;
pub mod keep;
pub mod plain;
pub mod words;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Who isn't let in, and when each was last told so.
pub struct Strangers {
    quiet: Duration,
    seen: Mutex<HashMap<String, Instant>>,
}

/// Told within the hour, at most: a crowd isn't answered.
const MOST: usize = 1000;

impl Strangers {
    pub fn new(quiet: Duration) -> Strangers {
        Strangers {
            quiet,
            seen: Mutex::new(HashMap::new()),
        }
    }

    /// Whether to answer `who` now (then not again for a while).
    pub fn answer(&self, who: &str) -> bool {
        let now = Instant::now();
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() >= MOST {
            seen.retain(|_, at| now.duration_since(*at) < self.quiet);
        }
        match seen.get(who) {
            Some(at) if now.duration_since(*at) < self.quiet => false,
            None if seen.len() >= MOST => false,
            _ => {
                seen.insert(who.to_string(), now);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stranger_is_answered_once() {
        let s = Strangers::new(Duration::from_secs(60));
        assert!(s.answer("a") && !s.answer("a") && s.answer("b"));
        let s = Strangers::new(Duration::ZERO);
        assert!(s.answer("a") && s.answer("a"));
    }
}
