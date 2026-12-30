//! Talking with Fusion from the phone (ADR-155): it hears you, shows your words, asks, and reads the answer while it's
//! written; talking over it stops it. The iOS code brings the sound in, reads aloud and draws; the rest is here.
//!
//! Who hears is settled by [`fusion_voice::turn`], as on the computer: this device by itself for a language it knows,
//! and your own computer for every other one (Urdu, Punjabi) or an older device. Nothing goes to Apple.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use fusion_voice::apple::Languages;
use fusion_voice::turn::{Hearer, Turn, plan};
use serde::Deserialize;
use serde_json::json;

use crate::client::{Client, Problem};
use crate::text::encode;

/// Sound comes in at this many samples a second.
pub const RATE: usize = 16_000;

/// The answer so far.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SoFar {
    pub text: String,
    pub over: bool,
    pub wrong: String,
    pub doing: String,
}

impl Client<'_> {
    /// Ask, in a conversation or a new one: the question's id and the conversation's.
    pub fn talk(&self, words: &str, chat: Option<i64>) -> Result<(String, Option<i64>), Problem> {
        let v = self.json(
            "POST",
            "talk",
            Some(&json!({"question": words, "chat_id": chat})),
        )?;
        Ok((
            v["id"].as_str().unwrap_or_default().to_string(),
            v["chat_id"].as_i64().filter(|c| *c > 0),
        ))
    }

    /// The answer, once it's no longer `have` letters long or a moment has passed.
    pub fn answer_so_far(&self, id: &str, have: usize) -> Result<SoFar, Problem> {
        let v = self.json("GET", &format!("talk?id={}&have={have}", encode(id)), None)?;
        serde_json::from_value(v).map_err(|e| Problem::Said(format!("The answer: {e}")))
    }

    pub fn stop_talk(&self, id: &str) -> Result<(), Problem> {
        self.json("DELETE", &format!("talk?id={}", encode(id)), None)
            .map(|_| ())
    }

    /// What was said, heard by the computer.
    pub fn heard(&self, samples: &[f32], language: &str) -> Result<String, Problem> {
        let at = format!("heard?language={}", encode(language));
        let v = self.sound(&at, samples)?;
        Ok(v["text"].as_str().unwrap_or_default().trim().to_string())
    }

    /// Which languages it could be, likeliest first.
    pub fn language(&self, samples: &[f32]) -> Result<Vec<(String, f32)>, Problem> {
        let v = self.sound("language", samples)?;
        Ok(serde_json::from_value(v["odds"].clone()).unwrap_or_default())
    }
}

/// The owner's Fusion, whichever way it's reached. Blocking.
pub trait Fusion: Send + Sync {
    fn with(&self, work: &mut dyn FnMut(&Client<'_>) -> Result<(), Problem>)
    -> Result<(), Problem>;
}

fn asked<T>(
    of: &dyn Fusion,
    work: impl Fn(&Client<'_>) -> Result<T, Problem>,
) -> Result<T, Problem> {
    let mut out = None;
    of.with(&mut |c| {
        out = Some(work(c)?);
        Ok(())
    })?;
    out.ok_or(Problem::Unreachable)
}

/// The computer's speech model, for what this device doesn't hear itself.
struct Computer(Arc<dyn Fusion>);

impl Hearer for Computer {
    fn hear(&self, samples: &[f32], language: &str, _partial: bool) -> Result<String, String> {
        asked(&*self.0, |c| c.heard(samples, language)).map_err(|e| e.to_string())
    }
    fn tell(&self, samples: &[f32]) -> Result<Vec<(String, f32)>, String> {
        // (its first seconds are enough, and little to send)
        let some = &samples[..samples.len().min(RATE * 4)];
        asked(&*self.0, |c| c.language(some)).map_err(|e| e.to_string())
    }
    fn hurry(&self) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    You,
    Fusion,
    /// Why something didn't work.
    Trouble,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub who: Who,
    pub text: String,
}

/// What the screen shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub lines: Vec<Line>,
    /// Your words, while you say them.
    pub now: String,
    pub microphone: bool,
    /// What's going on, in words.
    pub doing: String,
}

/// What the device does for a conversation. Called from any thread.
pub trait Stage: Send + Sync {
    /// Something changed: ask [`Talk::shown`].
    fn changed(&self);
    /// Read this after what's being read.
    fn say(&self, words: &str);
    /// Stop reading.
    fn hush(&self);
    /// It's reading now.
    fn speaking(&self) -> bool;
}

/// When talk starts and ends, by how loud it is.
#[derive(Debug)]
struct Loudness {
    floor: f32,
    above: f32,
    below: f32,
}

const START_MS: f32 = 130.0;
const PAUSE_MS: f32 = 900.0;
/// Over an answer it takes more: what's left of the answer in the microphone mustn't count.
const OVER: f32 = 2.5;
const OVER_MS: f32 = 260.0;

impl Default for Loudness {
    fn default() -> Loudness {
        Loudness {
            floor: 0.01,
            above: 0.0,
            below: 0.0,
        }
    }
}

impl Loudness {
    /// Whether talk began (while `talking` is false) or ended (while it's true) with this sound.
    fn turned(&mut self, samples: &[f32], talking: bool, speaking: bool) -> bool {
        if samples.is_empty() {
            return false;
        }
        let ms = samples.len() as f32 * 1000.0 / RATE as f32;
        let loud = (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt();
        let most = (self.floor * 3.0).max(0.012) * if speaking { OVER } else { 1.0 };
        if talking {
            self.above = 0.0;
            self.below = if loud > most { 0.0 } else { self.below + ms };
            let over = self.below >= PAUSE_MS;
            if over {
                self.below = 0.0;
            }
            return over;
        }
        self.below = 0.0;
        if loud > most {
            self.above += ms;
        } else {
            self.above = 0.0;
            if !speaking {
                self.floor = self.floor * 0.95 + loud * 0.05;
            }
        }
        let began = self.above >= if speaking { OVER_MS } else { START_MS };
        if began {
            self.above = 0.0;
        }
        began
    }
}

/// How much of what came before talk was noticed is heard too.
const BEFORE: usize = RATE * 6 / 10;
/// The longest one thing said.
const LONGEST: f64 = 110.0;

#[derive(Default)]
struct State {
    shown: Shown,
    chat: Option<i64>,
    turn: Option<Arc<Turn>>,
    loudness: Loudness,
    before: VecDeque<f32>,
    /// The question being answered, on the computer.
    run: Option<String>,
    thinking: bool,
    /// Dictation: how many things said are still being worked out.
    waits: usize,
}

/// What was dictated so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dictated {
    pub text: String,
    /// The words being said now.
    pub now: String,
    /// How many things said are still being worked out.
    pub waits: usize,
    /// The last thing that went wrong, or "".
    pub why: String,
}

/// One conversation.
pub struct Talk {
    fusion: Arc<dyn Fusion>,
    stage: Arc<dyn Stage>,
    system: String,
    /// What's said is written down, not asked.
    dictates: bool,
    apple: Mutex<Languages>,
    state: Mutex<State>,
    /// Each question's number: an answer whose number has passed is nobody's any more.
    number: AtomicU64,
}

impl State {
    /// A free line for what was just said, when it's dictated.
    fn slot(&mut self, dictates: bool) -> Option<usize> {
        if !dictates {
            return None;
        }
        // (its words so far stand there until the whole is worked out)
        let text = std::mem::take(&mut self.shown.now);
        self.waits += 1;
        self.shown.lines.push(Line {
            who: Who::You,
            text,
        });
        Some(self.shown.lines.len() - 1)
    }
}

impl Talk {
    /// `system`: this device's language (BCP-47).
    pub fn new(fusion: Arc<dyn Fusion>, stage: Arc<dyn Stage>, system: &str) -> Arc<Talk> {
        Talk::made(fusion, stage, system, false)
    }

    /// One that writes down what's said and asks nothing: [`Talk::dictated`] has it.
    pub fn dictation(fusion: Arc<dyn Fusion>, stage: Arc<dyn Stage>, system: &str) -> Arc<Talk> {
        Talk::made(fusion, stage, system, true)
    }

    fn made(
        fusion: Arc<dyn Fusion>,
        stage: Arc<dyn Stage>,
        system: &str,
        dictates: bool,
    ) -> Arc<Talk> {
        Arc::new(Talk {
            dictates,
            fusion,
            stage,
            system: system.into(),
            apple: Mutex::default(),
            state: Mutex::default(),
            number: AtomicU64::new(0),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn shown(&self) -> Shown {
        self.state().shown.clone()
    }

    /// What this device hears by itself, once it's known.
    pub fn hears(&self, languages: Languages) {
        *self.apple.lock().unwrap_or_else(PoisonError::into_inner) = languages;
    }

    pub fn dictated(&self) -> Dictated {
        let st = self.state();
        let (mut parts, mut why) = (Vec::new(), "");
        for l in &st.shown.lines {
            match l.who {
                Who::Trouble => why = &l.text,
                _ if l.text.is_empty() => {}
                _ => parts.push(l.text.as_str()),
            }
        }
        Dictated {
            text: parts.join(" "),
            now: st.shown.now.clone(),
            waits: st.waits,
            why: why.into(),
        }
    }

    /// Nothing more is said: the last words are worked out. The microphone is the caller's to turn off.
    pub fn no_more(self: &Arc<Self>) {
        let turn = {
            let mut st = self.state();
            st.shown.microphone = false;
            st.shown.doing.clear();
            let turn = st.turn.take();
            turn.map(|t| (t, st.slot(self.dictates)))
        };
        self.stage.changed();
        if let Some((turn, slot)) = turn {
            let me = self.clone();
            std::thread::spawn(move || me.finish(&turn, slot));
        }
    }

    fn change(&self, how: impl FnOnce(&mut State)) {
        how(&mut self.state());
        self.stage.changed();
    }

    fn with_change<T>(&self, how: impl FnOnce(&mut State) -> T) -> T {
        let out = how(&mut self.state());
        self.stage.changed();
        out
    }

    /// The microphone was turned on or off.
    pub fn microphone(&self, on: bool) {
        self.change(|s| {
            s.shown.microphone = on;
            s.shown.now.clear();
            s.turn = None;
            s.before.clear();
            s.loudness = Loudness::default();
            if !s.thinking {
                s.shown.doing = idle(on);
            }
        });
    }

    /// A new conversation.
    pub fn start_over(&self) {
        self.quiet();
        self.change(|s| {
            s.chat = None;
            s.shown.lines.clear();
            s.shown.now.clear();
        });
    }

    /// Something that went wrong on this device.
    pub fn trouble(&self, why: &str) {
        let line = Line {
            who: Who::Trouble,
            text: why.into(),
        };
        self.change(|s| {
            // (the same trouble twice in a row is said once)
            if s.shown.lines.last() != Some(&line) {
                s.shown.lines.push(line);
            }
        });
    }

    /// More sound from the microphone (16 kHz mono). Never waits.
    pub fn sound(self: &Arc<Self>, samples: &[f32]) {
        let speaking = self.stage.speaking();
        let mut st = self.state();
        if !st.shown.microphone {
            return;
        }
        let talking = st.turn.is_some();
        let turned = st.loudness.turned(samples, talking, speaking);
        let Some(turn) = st.turn.clone() else {
            st.before.extend(samples);
            let extra = st.before.len().saturating_sub(BEFORE);
            st.before.drain(..extra);
            // (an answer that's being worked out isn't stopped by a noise, only one that's being read)
            if turned && (speaking || !st.thinking) {
                let first: Vec<f32> = st.before.drain(..).collect();
                drop(st);
                self.begin(&first);
            }
            return;
        };
        let now = turn.add(samples);
        let ended = turned || turn.seconds() > LONGEST;
        let new = st.shown.now != now.text;
        if new {
            st.shown.now = now.text;
        }
        let mut slot = None;
        if ended {
            st.turn = None;
            st.shown.doing = "Working out the last words.".into();
            slot = st.slot(self.dictates);
        }
        drop(st);
        if new || ended {
            self.stage.changed();
        }
        if ended {
            let me = self.clone();
            std::thread::spawn(move || me.finish(&turn, slot));
        }
    }

    fn begin(self: &Arc<Self>, first: &[f32]) {
        self.quiet();
        let p = plan(
            "auto",
            "",
            &self.system,
            &self.apple.lock().unwrap_or_else(PoisonError::into_inner),
        );
        let turn = Turn::new(p, Arc::new(Computer(self.fusion.clone())));
        turn.add(first);
        self.change(|s| {
            s.turn = Some(turn);
            s.shown.now.clear();
            s.shown.doing = if self.dictates {
                "Listening."
            } else {
                "Listening. Pause to send."
            }
            .into();
        });
    }

    /// `slot`: the line it goes in when it's dictated, kept free while later ones may be done sooner.
    fn finish(self: &Arc<Self>, turn: &Turn, slot: Option<usize>) {
        let got = turn.finish();
        if let Some(n) = slot {
            let on = self.state().shown.microphone;
            let why = self.with_change(|s| {
                s.waits = s.waits.saturating_sub(1);
                if s.turn.is_none() {
                    s.shown.now.clear();
                    s.shown.doing = idle(on);
                }
                let line = s.shown.lines.get_mut(n)?;
                match got {
                    Ok(now) => {
                        line.text = now.text.trim().into();
                        None
                    }
                    Err(why) => Some(why),
                }
            });
            if let Some(why) = why {
                self.trouble(&why);
            }
            return;
        }
        let on = self.state().shown.microphone;
        self.change(|s| {
            s.shown.now.clear();
            s.shown.doing = idle(on);
        });
        match got {
            Ok(n) if n.text.trim().is_empty() => {}
            // (turned off while the last words were worked out: they were still said)
            Ok(n) => self.ask(n.text.trim(), true),
            Err(why) => self.trouble(&why),
        }
    }

    /// Stop the answer that's being written or read.
    pub fn quiet(&self) {
        self.number.fetch_add(1, Ordering::SeqCst);
        self.stage.hush();
        let run = {
            let mut st = self.state();
            st.thinking = false;
            st.shown.doing = idle(st.shown.microphone);
            st.run.take()
        };
        self.stage.changed();
        if let Some(id) = run {
            let of = self.fusion.clone();
            std::thread::spawn(move || {
                // (it ends by itself too)
                let _ = asked(&*of, |c| c.stop_talk(&id));
            });
        }
    }

    /// Ask something, said or typed. An answer to what was said is read aloud. Never waits.
    pub fn ask(self: &Arc<Self>, words: &str, aloud: bool) {
        let words = words.trim().to_string();
        if words.is_empty() {
            return;
        }
        self.quiet();
        let number = self.number.load(Ordering::SeqCst);
        self.change(|s| {
            s.thinking = true;
            s.shown.doing = "Thinking.".into();
            s.shown.lines.push(Line {
                who: Who::You,
                text: words.clone(),
            });
        });
        let me = self.clone();
        std::thread::spawn(move || {
            let done = me.answer(&words, aloud, number);
            if me.number.load(Ordering::SeqCst) != number {
                return;
            }
            me.change(|s| {
                s.thinking = false;
                s.run = None;
                s.shown.doing = idle(s.shown.microphone);
            });
            if let Err(why) = done {
                me.trouble(&why.to_string());
            }
        });
    }

    fn answer(&self, words: &str, aloud: bool, number: u64) -> Result<(), Problem> {
        let passed = || self.number.load(Ordering::SeqCst) != number;
        let chat = self.state().chat;
        let (id, chat) = asked(&*self.fusion, |c| c.talk(words, chat))?;
        {
            let mut st = self.state();
            st.chat = chat.or(st.chat);
            if !passed() {
                st.run = Some(id.clone());
            }
        }
        if passed() {
            // talked over before it had begun
            return asked(&*self.fusion, |c| c.stop_talk(&id));
        }
        let mut reader = Reader::default();
        let (mut have, mut line, mut misses) = (0, None, 0);
        loop {
            let a = match asked(&*self.fusion, |c| c.answer_so_far(&id, have)) {
                Ok(a) => a,
                // (a phone loses its connection for a moment all the time)
                Err(Problem::Unreachable) if misses < 5 => {
                    misses += 1;
                    std::thread::sleep(Duration::from_millis(400));
                    if passed() {
                        return Ok(());
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            misses = 0;
            if passed() {
                return Ok(());
            }
            let long = a.text.chars().count();
            if long != have || a.over {
                have = long;
                let text = shown(&a.text);
                self.change(|s| {
                    let at = *line.get_or_insert_with(|| {
                        s.shown.lines.push(Line {
                            who: Who::Fusion,
                            text: String::new(),
                        });
                        s.shown.lines.len() - 1
                    });
                    if let Some(l) = s.shown.lines.get_mut(at) {
                        l.text = text;
                    }
                });
                if aloud && let Some(more) = reader.more(&a.text, a.over) {
                    self.stage.say(&more);
                }
            } else if !a.doing.is_empty() && have == 0 {
                self.change(|s| s.shown.doing = format!("{}.", a.doing));
            }
            if a.over {
                return if a.wrong.is_empty() {
                    Ok(())
                } else {
                    Err(Problem::Said(a.wrong))
                };
            }
        }
    }
}

fn idle(on: bool) -> String {
    if on {
        "Listening. Say something.".into()
    } else {
        String::new()
    }
}

/// An answer's Markdown as plain lines, without its marks and the places it points at.
fn shown(md: &str) -> String {
    let mut out = String::new();
    for l in md.lines() {
        let said = fusion_voice::speakable(l);
        if said.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        if l.trim_start().starts_with(['-', '*', '+']) && !l.trim_start().starts_with("**") {
            out.push_str("• ");
        }
        out.push_str(&said);
    }
    out
}

/// Reads one answer from its first sentence, while the rest is written.
#[derive(Default)]
pub struct Reader {
    said: String,
}

impl Reader {
    /// What to read next, of an answer that's this long now.
    pub fn more(&mut self, md: &str, over: bool) -> Option<String> {
        let words = fusion_voice::speakable(if over { md } else { finished(md) });
        if self.said.starts_with(&words) {
            return None;
        }
        // (written again another way: all of it is read)
        let new = words.strip_prefix(&self.said).unwrap_or(&words).trim();
        let new = new.to_string();
        self.said = words;
        (!new.is_empty()).then_some(new)
    }
}

/// The part of a growing answer that's whole sentences: never into code, a link or a number.
fn finished(md: &str) -> &str {
    let open = if md.matches("```").count() % 2 == 1 {
        md.rfind("```").unwrap_or(md.len())
    } else {
        md.len()
    };
    let t = &md[..open];
    let mut end = 0;
    let mut all = t.char_indices().peekable();
    while let Some((at, c)) = all.next() {
        let after = at + c.len_utf8();
        match c {
            '\n' | '。' | '！' | '？' | '۔' | '।' => end = after,
            '.' | '!' | '?' => {
                let mut to = after;
                while let Some((i, q)) = all.peek().copied()
                    && "\"”’)]*_".contains(q)
                {
                    to = i + q.len_utf8();
                    all.next();
                }
                let space = all.peek().is_some_and(|(_, n)| n.is_whitespace());
                if space && !(c == '.' && short(&t[..at])) {
                    end = to;
                }
            }
            _ => {}
        }
    }
    let part = &t[..end];
    match part.rfind('[') {
        Some(half) if !part[half..].contains(']') => &part[..half],
        _ => part,
    }
}

/// "Dr" and "3" before a full stop end nothing.
fn short(before: &str) -> bool {
    let word = before
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or_default();
    (!word.is_empty() && word.len() <= 3 && word.bytes().all(|b| b.is_ascii_digit()))
        || (word.len() == 1 && word.bytes().all(|b| b.is_ascii_uppercase()))
        || ["Mr", "Mrs", "Ms", "Dr", "St", "vs", "e.g", "i.e", "etc"].contains(&word)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::client::Http;
    use crate::client::tests::{account, fake, say};
    use std::time::Instant;

    #[test]
    fn only_whole_sentences_are_read_and_each_once() {
        let mut r = Reader::default();
        assert_eq!(r.more("Sara called on Tue", false), None);
        assert_eq!(
            r.more("Sara called on Tuesday. She paid 3.5", false)
                .as_deref(),
            Some("Sara called on Tuesday.")
        );
        assert_eq!(r.more("Sara called on Tuesday. She paid 3.5", false), None);
        assert_eq!(
            r.more("Sara called on Tuesday. She paid 3.5 dollars", true)
                .as_deref(),
            Some("She paid 3.5 dollars.")
        );
        assert_eq!(finished("I saw Dr. Khan"), "");
        assert_eq!(finished("Look:\n```\na. b. c\n"), "Look:\n");
        assert_eq!(finished("It is so [#1 @ 00"), "");
        assert_eq!(finished("آپ کا خط آیا۔ پھر"), "آپ کا خط آیا۔");
    }

    #[test]
    fn an_answer_shows_without_its_marks() {
        assert_eq!(
            shown("**Two** things:\n\n- one\n- two"),
            "Two things:\n• one.\n• two."
        );
    }

    fn tone(ms: usize, how: f32) -> Vec<f32> {
        (0..RATE * ms / 1000)
            .map(|i| (i as f32 * 0.2).sin() * how)
            .collect()
    }

    #[test]
    fn talk_starts_with_sound_and_ends_with_a_pause() {
        let mut l = Loudness::default();
        assert!(!l.turned(&tone(100, 0.3), false, false));
        assert!(l.turned(&tone(100, 0.3), false, false));
        assert!(!l.turned(&tone(100, 0.0), true, false));
        assert!(!l.turned(&tone(700, 0.0), true, false));
        assert!(l.turned(&tone(200, 0.0), true, false));
        // the answer's own echo, quieter than a voice, starts nothing
        for _ in 0..20 {
            assert!(!l.turned(&tone(100, 0.03), false, true));
        }
    }

    /// A phone that writes down what it's told to read.
    #[derive(Default)]
    struct Paper {
        said: Mutex<Vec<String>>,
        reading: Mutex<bool>,
        hushed: Mutex<usize>,
    }
    impl Stage for Paper {
        fn changed(&self) {}
        fn say(&self, words: &str) {
            self.said.lock().unwrap().push(words.into());
            *self.reading.lock().unwrap() = true;
        }
        fn hush(&self) {
            *self.hushed.lock().unwrap() += 1;
            *self.reading.lock().unwrap() = false;
        }
        fn speaking(&self) -> bool {
            *self.reading.lock().unwrap()
        }
    }

    struct Near<H>(H);
    impl<H: Http> Fusion for Near<H> {
        fn with(
            &self,
            work: &mut dyn FnMut(&Client<'_>) -> Result<(), Problem>,
        ) -> Result<(), Problem> {
            work(&Client::new(&self.0, &account(), "t"))
        }
    }

    pub(crate) fn hears_nothing() -> Arc<Talk> {
        let http = fake(|_| say(500, &serde_json::json!({})));
        Talk::dictation(Arc::new(Near(http)), Arc::new(Paper::default()), "en-AU")
    }

    #[test]
    fn what_is_dictated_is_written_down_in_order_and_asks_nothing() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = calls.clone();
        let http = fake(move |c| {
            let at = c.url.rsplit("/v1/").next().unwrap_or_default().to_string();
            let mut all = seen.lock().unwrap();
            all.push(at.clone());
            let nth = all.iter().filter(|a| a.starts_with("heard")).count();
            drop(all);
            if !at.starts_with("heard") {
                return say(200, &serde_json::json!({"odds":[["pa",0.9]]}));
            }
            if nth == 1 {
                // the first takes longer than the second
                std::thread::sleep(Duration::from_millis(300));
                return say(200, &serde_json::json!({"text":"Kal milte hain."}));
            }
            say(200, &serde_json::json!({"text":"Theek hai?"}))
        });
        let t = Talk::dictation(Arc::new(Near(http)), Arc::new(Paper::default()), "pa");
        t.microphone(true);
        let asked = || {
            let all = calls.lock().unwrap();
            all.iter().filter(|a| a.starts_with("heard")).count()
        };
        for n in 1..=2 {
            t.sound(&tone(200, 0.3));
            t.sound(&tone(200, 0.3));
            for _ in 0..10 {
                t.sound(&tone(100, 0.0));
            }
            // (each is sent by a thread of its own: the first has to be there before the second is said)
            until("sent", || asked() >= n);
        }
        assert!(t.dictated().waits > 0);
        until("both", || t.dictated().waits == 0);
        assert_eq!(t.dictated().text, "Kal milte hain. Theek hai?");
        t.sound(&tone(400, 0.3));
        t.no_more();
        until("the last", || t.dictated().waits == 0);
        assert_eq!(t.dictated().text, "Kal milte hain. Theek hai? Theek hai?");
        let all = calls.lock().unwrap();
        assert!(all.iter().all(|a| !a.starts_with("talk")), "{all:?}");
    }

    fn until(what: &str, ok: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ok() {
            assert!(Instant::now() < end, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_whole_conversation() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = calls.clone();
        let http = fake(move |c| {
            let at = c.url.rsplit("/v1/").next().unwrap_or_default().to_string();
            let body = c
                .body
                .as_deref()
                .filter(|_| c.kind.contains("json"))
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            seen.lock()
                .unwrap()
                .push(format!("{} {at} {body}", c.method));
            if at.starts_with("heard") {
                return say(200, &json!({"text": " Who called on Tuesday? "}));
            }
            if c.method == "POST" {
                return say(200, &json!({"id": "a1", "chat_id": 9}));
            }
            if at.contains("have=0") {
                return say(200, &json!({"text": "Sara called. She wan", "over": false}));
            }
            // (the rest never comes while nobody talks over it)
            std::thread::sleep(Duration::from_millis(20));
            say(200, &json!({"text": "Sara called. She wan", "over": false}))
        });
        let paper = Arc::new(Paper::default());
        let t = Talk::new(Arc::new(Near(http)), paper.clone(), "en-AU");
        t.sound(&tone(500, 0.3));
        assert!(t.shown().now.is_empty(), "deaf while the microphone is off");
        t.microphone(true);
        assert_eq!(t.shown().doing, "Listening. Say something.");
        for _ in 0..8 {
            t.sound(&tone(100, 0.3));
        }
        assert_eq!(t.shown().doing, "Listening. Pause to send.");
        for _ in 0..10 {
            t.sound(&tone(100, 0.0));
        }
        until("the first sentence is read", || {
            *paper.said.lock().unwrap() == ["Sara called."]
        });
        let s = t.shown();
        assert_eq!(s.lines[0].text, "Who called on Tuesday?");
        assert_eq!(s.lines[1].who, Who::Fusion);
        // talking over it stops the reading, and the question on the computer
        for _ in 0..4 {
            t.sound(&tone(100, 0.3));
        }
        assert!(!paper.speaking());
        until("it's stopped", || {
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.starts_with("DELETE talk?id=a1"))
        });
        // the next one goes on with the same conversation, and a typed one isn't read
        t.microphone(false);
        t.ask("And why?", false);
        until("it's asked", || {
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.contains("And why?") && c.contains("\"chat_id\":9"))
        });
        until("its answer shows", || t.shown().lines.len() == 4);
        assert_eq!(paper.said.lock().unwrap().len(), 1);
        t.quiet();
    }

    #[test]
    fn what_goes_wrong_is_said() {
        let http = fake(|_| {
            say(
                403,
                &json!({"error": "This device can't open your library."}),
            )
        });
        let t = Talk::new(Arc::new(Near(http)), Arc::new(Paper::default()), "en");
        t.ask("Hello?", true);
        until("it's shown", || t.shown().lines.len() == 2);
        let last = t.shown().lines[1].clone();
        assert_eq!(last.who, Who::Trouble);
        assert_eq!(last.text, "This device can't open your library.");
    }
}
