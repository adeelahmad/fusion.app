//! One thing being said to Fusion, heard while it's said (ADR-155).
//!
//! Sound comes in pieces and each piece is answered with the words so far. Who hears is settled by [`plan`]:
//! - Apple's recognition on this Mac, for a language it knows and whose model is here;
//! - Fusion's own speech model for every other language, and everywhere Apple's is missing. It hears a whole clip at a
//!   time, so the words so far come from hearing the clip again as it grows, as often as this computer manages;
//! - both when no language is set: Apple needs to be told one, so it starts in the system's while Fusion's model tells
//!   which language it is. When it's another one, Fusion's model takes over.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::apple::{Ear, Languages};

const RATE: usize = 16_000;
/// Before this much was said, a clip is too short to be worth hearing.
const FIRST: usize = RATE;
/// Enough to tell the language by.
const TELLING: usize = RATE * 2;
/// New sound before the clip is heard again.
const AGAIN: usize = RATE * 6 / 10;
/// A computer slower than this to hear a clip shows the words when you've finished, not before.
const SLOW: Duration = Duration::from_millis(3000);
/// Apple's language stays when Fusion's model finds it at least this likely.
const LIKELY: f32 = 0.3;
/// How long the last words may take.
const LAST: Duration = Duration::from_secs(6);

/// Fusion's own speech model, as the app has it.
pub trait Hearer: Send + Sync {
    /// The words in a clip (16 kHz mono); `language` "" to find out. `partial`: more is coming, and
    /// [`Hearer::hurry`] may cut it short.
    fn hear(&self, samples: &[f32], language: &str, partial: bool) -> Result<String, String>;
    /// What language a clip is in, with how likely (ISO 639-1).
    fn tell(&self, samples: &[f32]) -> Result<Vec<(String, f32)>, String>;
    /// Stop a partial hearing: the last one waits for it.
    fn hurry(&self);
}

/// Who hears.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// Apple's, in this language (BCP-47).
    pub apple: Option<String>,
    /// Fusion's model checks that it is that language.
    pub check: bool,
    /// The language to tell Fusion's model; "": it finds out.
    pub language: String,
    /// Apple hears this language, but its model isn't here yet: worth fetching for the next time.
    pub fetch: Option<String>,
}

fn base(tag: &str) -> &str {
    tag.split(['-', '_']).next().unwrap_or(tag)
}

/// The tag among `known` for a language: the system's own kind of it first (en-AU for "en" on an Australian Mac).
fn tag(language: &str, system: &str, known: &[String]) -> Option<String> {
    let same = |a: &str, b: &str| {
        a.replace('_', "-")
            .eq_ignore_ascii_case(&b.replace('_', "-"))
    };
    let alike = |t: &&String| base(t).eq_ignore_ascii_case(base(language));
    let found = known.iter().find(|t| same(t, language));
    found
        .or_else(|| known.iter().filter(alike).find(|t| same(t, system)))
        .or_else(|| {
            // the kinds a language is best known by, else whichever is first
            let usual = ["en-US", "es-ES", "fr-FR", "de-DE", "pt-BR", "zh-CN"];
            known
                .iter()
                .filter(alike)
                .find(|t| usual.iter().any(|u| same(t, u)))
        })
        .or_else(|| known.iter().find(alike))
        .cloned()
}

/// Who hears: `engine` is the setting ("auto" or "fusion"), `language` the one set ("" or "auto": none), `system` the
/// screen's language.
pub fn plan(engine: &str, language: &str, system: &str, apple: &Languages) -> Plan {
    let set = match language.trim() {
        "auto" => "",
        l => l,
    };
    let mut p = Plan {
        // (whisper knows languages, not their kinds)
        language: base(set).to_lowercase(),
        ..Plan::default()
    };
    if engine == "fusion" {
        return p;
    }
    let want = if set.is_empty() { system } else { set };
    if want.is_empty() {
        return p;
    }
    p.apple = tag(want, system, &apple.has);
    if p.apple.is_none() {
        p.fetch = tag(want, system, &apple.can);
    }
    p.check = p.apple.is_some() && set.is_empty();
    p
}

/// The words so far.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Now {
    pub text: String,
    /// "apple" or "fusion".
    pub by: &'static str,
}

#[derive(Default)]
struct State {
    samples: Vec<f32>,
    /// What Fusion's model heard, and how many samples of it that was.
    heard: String,
    heard_to: usize,
    /// How many samples the hearing that runs has.
    hearing: Option<usize>,
    took: Duration,
    telling: bool,
    /// The language Fusion's model found instead of Apple's.
    other: Option<String>,
    /// Apple's language was confirmed, or can't be checked.
    sure: bool,
    ended: bool,
}

pub struct Turn {
    plan: Plan,
    ear: Option<Ear>,
    hearer: Arc<dyn Hearer>,
    state: Mutex<State>,
    changed: Condvar,
}

impl Turn {
    pub fn new(plan: Plan, hearer: Arc<dyn Hearer>) -> Arc<Turn> {
        let ear = plan.apple.as_deref().and_then(Ear::open);
        let sure = ear.is_some() && !plan.check;
        Arc::new(Turn {
            plan,
            ear,
            hearer,
            state: Mutex::new(State {
                sure,
                ..State::default()
            }),
            changed: Condvar::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Apple's hearing, while it's the one to trust.
    fn ear(&self, st: &State) -> Option<&Ear> {
        self.ear
            .as_ref()
            .filter(|e| st.other.is_none() && e.words().wrong.is_empty())
    }

    pub fn seconds(&self) -> f64 {
        self.state().samples.len() as f64 / RATE as f64
    }

    /// More sound (16 kHz mono): the words so far. Never waits.
    pub fn add(self: &Arc<Self>, samples: &[f32]) -> Now {
        let mut st = self.state();
        if st.ended {
            return Now::default();
        }
        st.samples.extend_from_slice(samples);
        if let Some(e) = &self.ear {
            e.add(samples);
        }
        if let Some(e) = self.ear(&st) {
            if !st.sure && !st.telling && st.samples.len() >= TELLING {
                st.telling = true;
                let (turn, clip) = (self.clone(), st.samples.clone());
                std::thread::spawn(move || turn.check(&clip));
            }
            return Now {
                text: e.words().all(),
                by: "apple",
            };
        }
        let new = st.samples.len() - st.heard_to;
        // as often as it manages: at most half the time is spent hearing the same words again
        let wait = AGAIN.max((st.took.as_secs_f64() * 2.0 * RATE as f64) as usize);
        if st.hearing.is_none()
            && st.samples.len() >= FIRST
            && new >= wait
            && st.took < SLOW
            && !quiet(&st.samples[st.heard_to..])
        {
            let clip = st.samples.clone();
            st.hearing = Some(clip.len());
            let turn = self.clone();
            std::thread::spawn(move || turn.partial(&clip));
        }
        Now {
            text: st.heard.clone(),
            by: "fusion",
        }
    }

    fn language(&self, st: &State) -> String {
        st.other
            .clone()
            .unwrap_or_else(|| self.plan.language.clone())
    }

    fn partial(&self, clip: &[f32]) {
        let language = self.language(&self.state());
        let from = Instant::now();
        let got = self.hearer.hear(clip, &language, true);
        let mut st = self.state();
        st.hearing = None;
        st.took = from.elapsed();
        if let Ok(text) = got {
            st.heard = text;
            st.heard_to = clip.len();
        }
        self.changed.notify_all();
    }

    /// Is it the language Apple listens for?
    fn check(&self, clip: &[f32]) {
        let mine = self
            .plan
            .apple
            .as_deref()
            .map(base)
            .unwrap_or_default()
            .to_lowercase();
        let odds = self.hearer.tell(clip);
        let mut st = self.state();
        st.telling = false;
        match odds {
            Ok(odds) if !odds.is_empty() => {
                let of = |l: &str| odds.iter().find(|(o, _)| o == l).map_or(0.0, |(_, p)| *p);
                let best = odds.iter().max_by(|a, b| a.1.total_cmp(&b.1));
                match best {
                    Some((l, _)) if *l != mine && of(&mine) < LIKELY => {
                        st.other = Some(l.clone());
                    }
                    _ => st.sure = true,
                }
            }
            // Fusion's model isn't here: Apple's words are the best there are
            _ => st.sure = true,
        }
        self.changed.notify_all();
    }

    fn wait(&self, most: Duration, until: impl Fn(&State) -> bool) {
        let end = Instant::now() + most;
        let mut st = self.state();
        while !until(&st) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            st = self
                .changed
                .wait_timeout(st, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Nothing more is said: everything that was. Waits for it.
    pub fn finish(&self) -> Result<Now, String> {
        let (clip, telling) = {
            let mut st = self.state();
            st.ended = true;
            (st.samples.clone(), st.telling)
        };
        if let Some(e) = &self.ear {
            e.end();
        }
        // too short or too quiet to be words (a speech model would make something up)
        if clip.len() < RATE * 3 / 10 || clip.iter().all(|x| x.abs() < 0.01) {
            return Ok(Now {
                text: String::new(),
                by: "fusion",
            });
        }
        if self.ear.is_some() {
            if telling {
                self.wait(LAST, |st| !st.telling);
            } else if !self.state().sure && self.state().other.is_none() {
                self.check(&clip);
            }
            if let Some(text) = self.apples() {
                return Ok(Now { text, by: "apple" });
            }
        }
        let (language, hearing) = {
            let st = self.state();
            (self.language(&st), st.hearing)
        };
        if let Some(to) = hearing {
            // the one that runs has all the words already, or it gives way
            if !quiet(&clip[to.min(clip.len())..]) {
                self.hearer.hurry();
            }
            self.wait(Duration::from_secs(60), |st| st.hearing.is_none());
        }
        {
            let st = self.state();
            if !st.heard.is_empty() && quiet(&clip[st.heard_to.min(clip.len())..]) {
                return Ok(Now {
                    text: st.heard.clone(),
                    by: "fusion",
                });
            }
        }
        let text = self.hearer.hear(&clip, &language, false)?;
        Ok(Now { text, by: "fusion" })
    }

    /// Apple's last words, when they're to be trusted and come in time.
    fn apples(&self) -> Option<String> {
        let end = Instant::now() + LAST;
        loop {
            let w = self.ear(&self.state())?.words();
            if w.over {
                let t = w.all();
                // it heard sound and no words: Fusion's model has a try
                return (w.wrong.is_empty() && !t.is_empty()).then_some(t);
            }
            if Instant::now() >= end {
                let t = w.all();
                return (!t.is_empty()).then_some(t);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

/// No speech in it: no thirtieth of a second is loud.
fn quiet(samples: &[f32]) -> bool {
    samples.chunks(RATE / 30).all(|w| {
        let sum: f32 = w.iter().map(|x| x * x).sum();
        (sum / w.len().max(1) as f32).sqrt() < 0.008
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn known(can: &[&str], has: &[&str]) -> Languages {
        let v = |x: &[&str]| x.iter().map(ToString::to_string).collect();
        Languages {
            can: v(can),
            has: v(has),
        }
    }

    #[test]
    fn apple_hears_its_languages_and_fusion_the_rest() {
        let k = known(&["en-US", "en-AU", "de-DE", "fr-FR"], &["en-US", "en-AU"]);
        let p = plan("auto", "en", "en-AU", &k);
        assert_eq!((p.apple.as_deref(), p.check), (Some("en-AU"), false));
        assert_eq!(
            plan("auto", "en", "de-DE", &k).apple.as_deref(),
            Some("en-US")
        );
        // Apple knows neither
        for l in ["ur", "pa"] {
            let p = plan("auto", l, "en-AU", &k);
            assert_eq!((p.apple, p.fetch, p.language.as_str()), (None, None, l));
        }
        // its model isn't here yet: Fusion's hears, and Apple's is fetched
        let p = plan("auto", "de", "en-AU", &k);
        assert_eq!((p.apple, p.fetch.as_deref()), (None, Some("de-DE")));
        // no language set: the system's, checked
        let p = plan("auto", "auto", "en-AU", &k);
        assert_eq!(
            (p.apple.as_deref(), p.check, p.language.as_str()),
            (Some("en-AU"), true, "")
        );
        assert_eq!(plan("fusion", "en", "en-AU", &k).apple, None);
        assert_eq!(
            plan("auto", "en-GB", "en-AU", &Languages::default()),
            Plan {
                language: "en".into(),
                ..Plan::default()
            }
        );
    }

    /// Hears one word for each second.
    #[derive(Default)]
    struct Counts(AtomicUsize);

    impl Hearer for Counts {
        fn hear(&self, s: &[f32], _: &str, _: bool) -> Result<String, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec!["word"; s.len().div_ceil(RATE)].join(" "))
        }
        fn tell(&self, _: &[f32]) -> Result<Vec<(String, f32)>, String> {
            Err("no model".into())
        }
        fn hurry(&self) {}
    }

    fn tone(seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE as f64) as usize)
            .map(|i| (i as f32 * 0.1).sin() * 0.3)
            .collect()
    }

    fn settle(t: &Turn) {
        t.wait(Duration::from_secs(5), |st| st.hearing.is_none());
    }

    #[test]
    fn words_come_while_its_said_and_arent_heard_twice() -> Result<(), String> {
        let h = Arc::new(Counts::default());
        let t = Turn::new(Plan::default(), h.clone());
        assert_eq!(t.add(&tone(0.5)).text, "", "too short to hear yet");
        t.add(&tone(1.0));
        settle(&t);
        assert_eq!(t.add(&tone(0.1)).text, "word word");
        t.add(&tone(1.4));
        settle(&t);
        let before = h.0.load(Ordering::SeqCst);
        // the pause that ends it adds no words, so what was heard stands
        t.add(&vec![0.0; RATE]);
        let now = t.finish()?;
        assert_eq!((now.text.as_str(), now.by), ("word word word", "fusion"));
        assert_eq!(h.0.load(Ordering::SeqCst), before);
        assert_eq!(t.add(&tone(1.0)), Now::default(), "it has ended");
        Ok(())
    }

    #[test]
    fn a_short_or_silent_clip_has_no_words() -> Result<(), String> {
        let h = Arc::new(Counts::default());
        for clip in [tone(0.2), vec![0.001; RATE * 2]] {
            let t = Turn::new(Plan::default(), h.clone());
            t.add(&clip);
            assert_eq!(t.finish()?.text, "");
        }
        assert_eq!(h.0.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[test]
    fn a_slow_computer_hears_it_once_at_the_end() -> Result<(), String> {
        let h = Arc::new(Counts::default());
        let t = Turn::new(Plan::default(), h.clone());
        t.state().took = SLOW;
        t.add(&tone(4.0));
        assert_eq!(h.0.load(Ordering::SeqCst), 0);
        assert_eq!(t.finish()?.text, "word word word word");
        Ok(())
    }
}
