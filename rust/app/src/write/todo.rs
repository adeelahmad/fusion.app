//! The to-dos in a text, in its own words. A small model asked to list them wrote one or two and stopped, or took an
//! example from its instructions for one. So nothing is written here: each sentence is read by itself by the search's
//! model (EmbeddingGemma 2, on this computer, in a hundred languages), and a classifier fitted to the lines in
//! `todo_lines.txt` says whether it leaves somebody something to do.

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use fusion_steps::decide::{self, Lesson};
use serde_json::Value;

use super::grounded::{Sentence, Source, sentences, without_lead};

/// How sure a line must be.
pub const SURE: f64 = 0.45;
/// How sure a text's first line, standing apart like a title, must be.
const TITLE: f64 = 0.75;

static LESSON: LazyLock<Option<Lesson>> = LazyLock::new(|| {
    let v: Value = serde_json::from_str(include_str!("todo_lesson.json")).ok()?;
    Lesson::from_json(&v).ok().map(|(l, _)| l)
});

/// A line as a to-do: without the bold words that name its part, "so" and "and", and its full stop.
fn job(s: &str) -> String {
    let mut s = without_lead(s.trim());
    for lead in ["So ", "And ", "But ", "Also ", "so ", "and ", "but "] {
        s = s.strip_prefix(lead).unwrap_or(s);
    }
    let s = if s.ends_with("...") {
        s
    } else {
        s.trim_end_matches(['.', '。', '۔', '।'])
    };
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// How likely each is to leave something to do.
pub fn likely(cache: &Path, lines: &[String]) -> Result<Vec<f64>, String> {
    let lesson = LESSON
        .as_ref()
        .ok_or("what finds to-dos is missing from this build")?;
    Ok(decide::by_lesson(cache, lesson, lines)
        .map_err(|e| e.0)?
        .into_iter()
        // (no, then yes)
        .map(|p| p.get(1).copied().unwrap_or_default())
        .collect())
}

/// Which of `written`'s sentences leave something to do. With [`likely`] of the source's, that tells what was turned
/// round: "Helen ordered the folders" of "Helen is going to order the folders".
pub struct Doing {
    source: Vec<f64>,
    written: HashMap<String, f64>,
}

impl Doing {
    pub fn of(cache: &Path, source: &Source, written: &str) -> Result<Doing, String> {
        let old: Vec<String> = source.sentences.iter().map(|s| s.text.clone()).collect();
        let new: Vec<String> = sentences(written).into_iter().map(|s| s.text).collect();
        let n = old.len();
        let all: Vec<String> = old.into_iter().chain(new.iter().cloned()).collect();
        let mut p = likely(cache, &all)?;
        let later = p.split_off(n.min(p.len()));
        Ok(Doing {
            source: p,
            written: new.into_iter().zip(later).collect(),
        })
    }

    pub fn turned(&self, s: &str, from: &[usize]) -> bool {
        let Some(new) = self.written.get(s) else {
            return false;
        };
        let old = from
            .iter()
            .filter_map(|i| self.source.get(*i))
            .copied()
            .fold(0.0, f64::max);
        !from.is_empty() && ((old >= 0.6 && *new < 0.3) || (old < 0.2 && *new >= 0.7))
    }
}

/// The to-dos, each on its line; `say` is given them as they're found. None are left out for being the same twice.
pub fn list(
    cache: &Path,
    text: &str,
    stop: &dyn Fn() -> bool,
    say: &mut dyn FnMut(&str),
) -> Result<String, String> {
    /// So many are read between two looks at whether to stop.
    const FEW: usize = 8;
    let all: Vec<Sentence> = sentences(text)
        .into_iter()
        .filter(|s| !s.heading && s.ticked != Some(true))
        // (one word in a paragraph names what follows; in a list it may be something to buy)
        .filter(|s| s.listed || s.text.contains(char::is_whitespace) || !s.text.is_ascii())
        .collect();
    let mut out: Vec<String> = Vec::new();
    for some in all.chunks(FEW) {
        if stop() {
            break;
        }
        let asked: Vec<String> = some.iter().map(|s| s.text.clone()).collect();
        for (s, p) in some.iter().zip(likely(cache, &asked)?) {
            let sure = if s.title { TITLE } else { SURE };
            let line = format!("- [ ] {}", job(&s.text));
            if (p >= sure || s.ticked == Some(false)) && !out.contains(&line) {
                say(&format!("{line}\n"));
                out.push(line);
            }
        }
    }
    Ok(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_to_do_is_the_notes_own_line() {
        assert_eq!(
            job("**Press.** Can somebody send the photos?"),
            "Can somebody send the photos?"
        );
        assert_eq!(
            job("so I need to call Mr. Hill."),
            "I need to call Mr. Hill"
        );
        assert_eq!(job("**must** go"), "**must** go");
        assert!(LESSON.is_some());
    }
}
