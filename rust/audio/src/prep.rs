//! prep.py: what's done to a recording's sound before it's transcribed, as a set of options a watched
//! folder keeps as its default and Reprocess › Transcribe again takes for one run: the repairs (enhance,
//! denoiser), the light noise filter, how far quiet voices are lifted, how eagerly pauses are cut and how
//! sure the speech finder must be. Presets fill them in for the usual cases (quiet voices, whispers, a
//! noisy room, as recorded). They reach a run as its flags.

use fusion_config::{PyError, Result};
use fusion_reads::py::s;
use pycompat::{Dict, Py};

/// The options, in the order a run's command line gets them.
pub const KEYS: [&str; 8] = [
    "prepare",
    "denoise",
    "enhance",
    "denoiser",
    "level",
    "silence",
    "vad",
    "vad_threshold",
];

/// The options that are one of a few words, and those words.
pub const CHOICES: [(&str, &[&str]); 4] = [
    ("denoise", &["light", "off"]),
    ("denoiser", &["gtcrn", "isolate"]),
    ("level", &["auto", "normal", "strong", "whisper", "off"]),
    ("silence", &["auto", "normal", "gentle", "off"]),
];

/// The presets' names, in order.
pub const PRESET_NAMES: [&str; 5] = ["standard", "quiet", "whispers", "noisy", "as_recorded"];

fn b(v: bool) -> Py {
    Py::Bool(v)
}

/// `PRESETS[name]`: a preset's values.
pub fn preset(name: &str) -> Option<Dict> {
    let pairs: Vec<(&str, Py)> = match name {
        "standard" => vec![
            ("prepare", b(true)),
            ("denoise", s("light")),
            ("enhance", s("off")),
            ("level", s("auto")),
            ("silence", s("auto")),
            ("vad", b(true)),
            ("vad_threshold", Py::Float(0.5)),
        ],
        "quiet" => vec![
            ("enhance", s("gtcrn")),
            ("level", s("strong")),
            ("silence", s("gentle")),
            ("vad_threshold", Py::Float(0.4)),
        ],
        "whispers" => vec![
            ("enhance", s("gtcrn")),
            ("level", s("whisper")),
            ("silence", s("gentle")),
            ("vad_threshold", Py::Float(0.3)),
        ],
        "noisy" => vec![("enhance", s("auto")), ("level", s("normal"))],
        "as_recorded" => vec![("prepare", b(false)), ("enhance", s("off"))],
        _ => return None,
    };
    let mut d = Dict::new();
    for (k, v) in pairs {
        d.insert(s(k), v);
    }
    Some(d)
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

/// `clean(prep)`: the options checked (ValueError says what's wrong): a preset's name and the values set
/// over it (the preset's own values are filled in by `values`, so a folder keeps following its preset).
pub fn clean(prep: &Py) -> Result<Dict> {
    if matches!(prep, Py::None) || *prep == Py::Str(String::new()) {
        return Ok(Dict::new());
    }
    let Py::Dict(given) = prep else {
        return Err(value_error("before transcribing: a set of options"));
    };
    let mut out = Dict::new();
    let named = given.get_str("preset").cloned().unwrap_or(Py::None);
    let name = if named.truthy() {
        pycompat::lower(pycompat::strip(&named.to_str()))
    } else {
        String::new()
    };
    if !name.is_empty() {
        if preset(&name).is_none() && name != "custom" {
            return Err(value_error(format!(
                "before transcribing: no preset called {name} ({}, custom)",
                PRESET_NAMES.join(", ")
            )));
        }
        out.insert(s("preset"), s(name));
    }
    for k in KEYS {
        let Some(v) = given.get_str(k) else {
            continue;
        };
        if matches!(v, Py::None) || *v == Py::Str(String::new()) {
            continue;
        }
        match k {
            "prepare" | "vad" => out.insert(s(k), Py::Bool(v.truthy())),
            "vad_threshold" => {
                let bad = || value_error("speech detection: a number between 0.05 and 0.95");
                let x = fusion_reads::py::py_float(v).map_err(|_| bad())?;
                if !(0.05..=0.95).contains(&x) {
                    return Err(bad());
                }
                out.insert(s(k), Py::Float(pycompat::round_float(x, 3)));
            }
            "enhance" => {
                let spec = pycompat::strip(&v.to_str()).to_string();
                let low = pycompat::lower(&spec);
                if low != "off" && low != "auto" {
                    crate::steps::parse_steps(&spec)?;
                }
                out.insert(s(k), s(spec));
            }
            _ => {
                let word = pycompat::lower(pycompat::strip(&v.to_str()));
                let choices = CHOICES
                    .iter()
                    .find(|(c, _)| *c == k)
                    .map_or(&[][..], |(_, w)| *w);
                if !choices.contains(&word.as_str()) {
                    return Err(value_error(format!("{k}: one of {}", choices.join(", "))));
                }
                out.insert(s(k), s(word));
            }
        }
    }
    Ok(out)
}

/// `values(prep)`: what a set of options comes to: its preset's values, with the ones set over them
/// (checked).
pub fn values(prep: &Py) -> Result<Dict> {
    let p = clean(prep)?;
    let name = p.get_str("preset").map(Py::to_str).unwrap_or_default();
    let mut out = preset(&name).unwrap_or_default();
    for (k, v) in p.iter() {
        if k.str_value() != Some("preset") {
            out.insert(k.clone(), v.clone());
        }
    }
    Ok(out)
}

/// `flags(prep)`: the run's flags for these options (none for an empty set, or one that doesn't check
/// out: the settings' own then).
pub fn flags(prep: &Py) -> Vec<String> {
    let Ok(p) = values(prep) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for k in KEYS {
        let Some(v) = p.get_str(k) else {
            continue;
        };
        let flag = format!("--{}", k.replace('_', "-"));
        match v {
            Py::Bool(true) => out.push(flag),
            Py::Bool(false) => out.push(format!("--no-{}", k.replace('_', "-"))),
            Py::Float(x) => {
                out.push(flag);
                out.push(pycompat::format_g(*x));
            }
            other => {
                out.push(flag);
                out.push(other.to_str());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn py(text: &str) -> Py {
        pycompat::json_loads(text).unwrap_or(Py::None)
    }

    #[test]
    fn presets_fill_in_and_yours_win() {
        let got = flags(&py(r#"{"preset": "Quiet", "level": "Whisper", "vad": 0}"#));
        assert_eq!(
            got,
            vec![
                "--enhance",
                "gtcrn",
                "--level",
                "whisper",
                "--silence",
                "gentle",
                "--no-vad",
                "--vad-threshold",
                "0.4"
            ]
        );
        assert!(flags(&py(r#"{"level": "loud"}"#)).is_empty());
        assert_eq!(
            clean(&py(r#"{"level": "loud"}"#)).err().map(|e| e.message),
            Some("level: one of auto, normal, strong, whisper, off".into())
        );
        assert_eq!(
            clean(&py(r#"{"preset": "nope"}"#)).err().map(|e| e.message),
            Some("before transcribing: no preset called nope (standard, quiet, whispers, noisy, as_recorded, custom)".into())
        );
        assert!(clean(&py(r#"{"vad_threshold": "0.99"}"#)).is_err());
        assert!(clean(&py("[]")).is_err());
        assert!(clean(&Py::None).map(|d| d.is_empty()).unwrap_or(false));
    }
}
