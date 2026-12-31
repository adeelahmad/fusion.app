//! What a small model makes of the names the rules find by their capitals (graph_build): the words that aren't a name
//! are left out ("Coming", a German noun), everyday words at a name's ends are cut off, names the rules can't see (one
//! word that starts a sentence) are added when the model is sure, and each gets what it is (a person, a place, an
//! organisation).
//!
//! The model is `fusion_ml::names`, registered by the app. Without it (or when it can't be downloaded) names are found
//! by the rules alone, as before.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// How sure the model is that a character is part of a person's, an organisation's, a place's or another name.
pub type Sure = [f32; 4];
/// Reads texts in a language (a BCP-47 tag, when known): one [`Sure`] for each character.
pub type Reads = fn(&[String], Option<&str>) -> Result<Vec<Vec<Sure>>, Missing>;

/// Why the model didn't read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    /// It's being downloaded.
    Coming,
    /// It can't be had now, or can't run, and why.
    Away(String),
}

static MODEL: OnceLock<Reads> = OnceLock::new();
/// The model has read something since Fusion started.
static HERE: AtomicBool = AtomicBool::new(false);
/// It couldn't be had at least once.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);

/// Read names with `f` from now on (the first registration stays).
pub fn set_model(f: Reads) {
    let _ = MODEL.set(f);
}

/// Which reading of names this is, kept with each recording's graph: one without it is read again.
pub(crate) const READING: &str = "names@1";

pub(crate) fn on() -> bool {
    MODEL.get().is_some()
}

/// Whether to go on reading names in many files now: not while the model is on its way, since what the rules alone find
/// meanwhile would be read twice. With no model to be had (no network), the rules go on.
pub fn go_on() -> bool {
    let Some(model) = MODEL.get() else {
        return true;
    };
    if HERE.load(Ordering::Relaxed) {
        return true;
    }
    match model(&["Anna Bell".to_string()], Some("en")) {
        Ok(_) => {
            HERE.store(true, Ordering::Relaxed);
            true
        }
        Err(Missing::Away(_)) => {
            GIVEN_UP.store(true, Ordering::Relaxed);
            true
        }
        // (tried again later, after it once couldn't be had: nothing waits for that)
        Err(Missing::Coming) => GIVEN_UP.load(Ordering::Relaxed),
    }
}

/// The model has read something since Fusion started.
pub fn here() -> bool {
    HERE.load(Ordering::Relaxed)
}

/// There's a model, and it can't be had now: names are found by the rules alone, and read again once it's here.
pub fn away() -> bool {
    on() && !here()
}

/// The languages the models were taught. In any other (Roman Urdu among them) they are less sure of true names too.
const TAUGHT: [&str; 11] = [
    "ar", "de", "en", "es", "fr", "it", "lv", "nl", "pt", "tr", "zh",
];
/// Measured on open texts it wasn't chosen on: `docs/models.md` has the numbers.
const LEAST: f32 = 0.5;
const LEAST_OTHERS: f32 = 0.35;
/// How sure it must be of a name the rules didn't see.
const ALONE: f32 = 0.85;

/// A text as the model read it.
pub(crate) struct Read {
    least: f32,
    lines: Vec<Vec<Sure>>,
}

/// The texts read, or None: there's no model, or it can't run now (said in the log).
pub(crate) fn read(texts: &[String]) -> Option<Read> {
    let model = MODEL.get()?;
    let tag = crate::lang::detect(&texts.join("\n")).map(|d| d.tag);
    // (a line with no capital has no name the rules would find: nothing to ask)
    let asked: Vec<usize> = (0..texts.len())
        .filter(|&k| texts[k].chars().any(char::is_uppercase))
        .collect();
    let given: Vec<String> = asked.iter().map(|&k| texts[k].clone()).collect();
    let got = if given.is_empty() {
        Vec::new()
    } else {
        match model(&given, tag.as_deref()) {
            Ok(v) => {
                HERE.store(true, Ordering::Relaxed);
                v
            }
            Err(Missing::Coming) => return None,
            Err(Missing::Away(e)) => {
                crate::logs::info(&format!("names are found by rules alone: {e}"));
                return None;
            }
        }
    };
    let taught = tag
        .as_deref()
        .is_none_or(|t| !t.contains('-') && TAUGHT.contains(&t));
    let mut lines = vec![Vec::new(); texts.len()];
    for (k, v) in asked.into_iter().zip(got) {
        lines[k] = v;
    }
    Some(Read {
        least: if taught { LEAST } else { LEAST_OTHERS },
        lines,
    })
}

impl Read {
    #[cfg(test)]
    pub(crate) fn of_lines(least: f32, lines: Vec<Vec<Sure>>) -> Read {
        Read { least, lines }
    }

    pub(crate) fn line(&self, k: usize) -> Line<'_> {
        Line {
            least: self.least,
            sure: self.lines.get(k).map_or(&[], Vec::as_slice),
        }
    }
}

/// One line as the model read it.
#[derive(Clone, Copy)]
pub(crate) struct Line<'a> {
    least: f32,
    sure: &'a [Sure],
}

impl Line<'_> {
    /// How sure the model is of the characters `a..b`, by kind.
    pub(crate) fn of(&self, a: usize, b: usize) -> Sure {
        let b = b.min(self.sure.len());
        let mut out = [0.0; 4];
        if a >= b {
            return out;
        }
        for s in &self.sure[a..b] {
            for (o, x) in out.iter_mut().zip(s) {
                *o += x / (b - a) as f32;
            }
        }
        out
    }

    fn all(&self, a: usize, b: usize) -> f32 {
        self.of(a, b).iter().sum()
    }

    /// A name the graph has from other files, said here too: less is asked of the model.
    pub(crate) fn again(&self, a: usize, b: usize) -> bool {
        self.all(a, b) >= self.least / 2.0
    }

    /// The part of what the rules found (its words given) that is a name, if any.
    pub(crate) fn cut(&self, words: &[(usize, usize)]) -> Option<(usize, usize)> {
        let named = |w: &&(usize, usize)| self.all(w.0, w.1) >= self.least;
        let a = words.iter().find(named)?.0;
        let b = words.iter().rfind(named)?.1;
        (self.all(a, b) >= self.least).then_some((a, b))
    }

    /// Names the rules didn't see: capitalised words next to each other the model is sure of. `words`: the line's, each
    /// with whether it has a capital and whether only a space stands before it.
    pub(crate) fn alone(&self, words: &[(usize, usize, bool, bool)]) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut open = false;
        for &(a, b, capital, joined) in words {
            let named = capital && self.all(a, b) >= ALONE;
            match out.last_mut() {
                Some(last) if named && open && joined => last.1 = b,
                _ if named => out.push((a, b)),
                _ => {}
            }
            open = named;
        }
        out.retain(|&(a, b)| b - a > 2);
        out
    }
}

/// What a name is, from how sure the model was each time it is said.
pub(crate) fn kind(s: &Sure) -> &'static str {
    let top = (0..4).max_by(|&a, &b| s[a].total_cmp(&s[b])).unwrap_or(3);
    ["Person", "Organization", "Location", "Other"][top]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "We met Kal Anna Bell. Sara Coming" with a model sure of Anna Bell (a person) and Sara.
    fn sure() -> Vec<Sure> {
        let mut v = vec![[0.02, 0.0, 0.01, 0.0]; 33];
        v[11..15].fill([0.9, 0.05, 0.0, 0.0]);
        v[16..20].fill([0.6, 0.2, 0.0, 0.0]);
        v[22..26].fill([0.95, 0.0, 0.0, 0.0]);
        v
    }

    #[test]
    fn what_is_not_a_name_is_cut_off_or_left_out() {
        let sure = sure();
        let line = Line {
            least: 0.5,
            sure: &sure,
        };
        assert_eq!(line.cut(&[(7, 10), (11, 15), (16, 20)]), Some((11, 20)));
        assert_eq!(line.cut(&[(27, 33)]), None);
        assert!(line.again(11, 20) && !line.again(27, 33));
        assert_eq!(kind(&line.of(11, 20)), "Person");
        // past the end of what was read there is nothing to be sure of
        assert_eq!(line.of(40, 50), [0.0; 4]);
    }

    #[test]
    fn a_name_that_starts_a_sentence_is_found() {
        let sure = sure();
        let line = Line {
            least: 0.5,
            sure: &sure,
        };
        let words = [
            (0, 2, true, false),
            (3, 6, false, true),
            (7, 10, true, true),
            (11, 15, true, true),
            (16, 20, true, true),
            (22, 26, true, false),
            (27, 33, true, true),
        ];
        assert_eq!(line.alone(&words), [(11, 15), (22, 26)]);
    }
}
