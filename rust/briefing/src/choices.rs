//! What a person can choose about their briefings, in `<home>/briefings.json`. With no file it all works: a briefing
//! is there to be read and heard, and nothing is made or told by itself until they ask for that.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FILE: &str = "briefings.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum When {
    Morning,
    Evening,
}

impl When {
    pub const BOTH: [When; 2] = [When::Morning, When::Evening];

    pub fn name(self) -> &'static str {
        match self {
            When::Morning => "morning",
            When::Evening => "evening",
        }
    }

    pub fn parse(s: &str) -> Option<When> {
        Self::BOTH
            .into_iter()
            .find(|w| w.name() == s.trim().to_lowercase())
    }

    /// The one for an hour of the day.
    pub fn at(hour: u32) -> When {
        if (4..15).contains(&hour) {
            When::Morning
        } else {
            When::Evening
        }
    }
}

/// A part of a briefing: its id, what it's called, and what's in it.
pub const PARTS: [(&str, &str, &str); 7] = [
    (
        "calendar",
        "Calendar",
        "What's on today, tomorrow and in the week ahead",
    ),
    (
        "todos",
        "To-dos",
        "What's late, due or next, and in the evening what you ticked off",
    ),
    (
        "email",
        "Email",
        "Who you know that wrote, and what they ask of you",
    ),
    (
        "birthdays",
        "Birthdays",
        "Birthdays and other days of people you know",
    ),
    (
        "papers",
        "Worth knowing",
        "Documents about to run out, and what your files say together",
    ),
    (
        "news",
        "What you follow",
        "What's new from the websites and podcasts you follow",
    ),
    (
        "day",
        "Your day",
        "In the evening: what you recorded and what came in",
    ),
];

/// When one is made ready by itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ready {
    pub on: bool,
    /// `07:00`.
    pub at: String,
    /// 0 Monday to 6 Sunday.
    pub days: Vec<u32>,
}

impl Default for Ready {
    fn default() -> Ready {
        Ready {
            on: false,
            at: "07:00".into(),
            days: (0..7).collect(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub name: String,
    pub voice: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub morning: Ready,
    pub evening: Ready,
    /// The parts left out.
    pub without: Vec<String>,
    /// short | usual | long
    pub length: String,
    /// one: one voice; two: two voices taking turns; talk: a conversation the owner's AI writes from it.
    pub voices: String,
    /// Who reads it; an empty voice is one Fusion picks.
    pub hosts: Vec<Host>,
    /// How fast, 1 being as people speak.
    pub pace: f64,
    /// Days one is kept; 0 for good.
    pub keep: u32,
}

impl Default for Choices {
    fn default() -> Choices {
        Choices {
            morning: Ready::default(),
            evening: Ready {
                at: "19:00".into(),
                ..Ready::default()
            },
            without: Vec::new(),
            length: "usual".into(),
            voices: "one".into(),
            hosts: Vec::new(),
            pace: 1.0,
            keep: 14,
        }
    }
}

/// `7:05` as minutes after midnight.
pub fn minutes(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

impl Choices {
    pub fn load(home: &Path) -> Result<Choices, String> {
        match std::fs::read_to_string(home.join(FILE)) {
            Ok(s) => serde_json::from_str(&s)
                .map_err(|e| format!("{FILE} in Fusion's folder can't be read: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Choices::default()),
            Err(e) => Err(format!("{FILE} in Fusion's folder can't be read: {e}")),
        }
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fusion_reads::sidecars::write_atomic(&home.join(FILE), &text)
            .map_err(|e| format!("Your choices weren't saved: {e}"))
    }

    pub fn ready(&self, w: When) -> &Ready {
        match w {
            When::Morning => &self.morning,
            When::Evening => &self.evening,
        }
    }

    pub fn has(&self, part: &str) -> bool {
        !self.without.iter().any(|p| p == part)
    }

    /// How many of a kind are said.
    pub fn most(&self) -> usize {
        match self.length.as_str() {
            "short" => 2,
            "long" => 12,
            _ => 5,
        }
    }

    /// What's asked for, over what's chosen; what isn't said stays. What's wrong with it, in words.
    pub fn with(mut self, b: &Value) -> Result<Choices, String> {
        for (k, r) in [
            ("morning", &mut self.morning),
            ("evening", &mut self.evening),
        ] {
            let v = &b[k];
            if let Some(on) = v["on"].as_bool() {
                r.on = on;
            }
            if let Some(t) = v["at"].as_str() {
                let m = minutes(t).ok_or("at: a time like 07:00")?;
                r.at = format!("{:02}:{:02}", m / 60, m % 60);
            }
            if let Some(d) = v["days"].as_array() {
                let mut days: Vec<u32> = d
                    .iter()
                    .filter_map(Value::as_u64)
                    .filter(|n| *n < 7)
                    .map(|n| n as u32)
                    .collect();
                days.sort_unstable();
                days.dedup();
                if days.is_empty() {
                    return Err("days: at least one, 0 for Monday to 6 for Sunday. Turn it off to have none.".into());
                }
                r.days = days;
            }
        }
        if let Some(p) = b["parts"].as_object() {
            for (id, _, _) in PARTS {
                match p.get(id).and_then(Value::as_bool) {
                    Some(true) => self.without.retain(|x| x != id),
                    Some(false) if self.has(id) => self.without.push(id.into()),
                    _ => {}
                }
            }
        }
        let one_of = |k: &str, of: &[&str]| -> Result<Option<String>, String> {
            match b[k].as_str() {
                None => Ok(None),
                Some(v) if of.contains(&v) => Ok(Some(v.to_string())),
                Some(_) => Err(format!("{k}: one of {}", of.join(", "))),
            }
        };
        if let Some(v) = one_of("length", &["short", "usual", "long"])? {
            self.length = v;
        }
        if let Some(v) = one_of("voices", &["one", "two", "talk"])? {
            self.voices = v;
        }
        if let Some(h) = b["hosts"].as_array() {
            self.hosts = h
                .iter()
                .take(2)
                .map(|h| {
                    let s = |k: &str| {
                        h[k].as_str()
                            .unwrap_or("")
                            .trim()
                            .chars()
                            .take(40)
                            .collect::<String>()
                    };
                    Host {
                        name: s("name"),
                        voice: s("voice"),
                    }
                })
                .collect();
        }
        if let Some(p) = b["pace"].as_f64() {
            self.pace = p.clamp(0.5, 2.0);
        }
        if let Some(k) = b["keep"].as_u64() {
            self.keep = u32::try_from(k.min(3650)).unwrap_or(3650);
        }
        Ok(self)
    }
}
