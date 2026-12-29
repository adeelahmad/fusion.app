//! The few actions a request may mean, best first. A request may ask for several things, so its parts are looked at as
//! well as the whole: "tag it work and back everything up" is near to neither on its own.

use std::path::Path;

use fusion_actions::{Action, Risk};

/// The most actions the model is shown.
pub const MOST: usize = 10;

/// The parts of a request that may each ask for something.
pub fn parts(asked: &str) -> Vec<String> {
    let mut parts = vec![asked.trim().to_string()];
    for by in ["; ", ". ", ", ", " and ", " then ", " also "] {
        parts = parts
            .iter()
            .flat_map(|p| p.split(by))
            .map(|p| p.trim().to_string())
            .collect();
    }
    let drop = ["and ", "then ", "also ", "after that ", "when that's done "];
    parts
        .iter()
        .map(|p| {
            drop.iter()
                .fold(p.as_str(), |p, d| p.strip_prefix(d).unwrap_or(p))
        })
        .filter(|p| p.split_whitespace().count() >= 2 && *p != asked.trim())
        .take(4)
        .map(str::to_string)
        .collect()
}

/// The actions each request may mean, at most [`MOST`]. `cache`: where the model that compares meanings is kept
/// (without it, they're found by their words). `fetch`: download it if it isn't there.
pub fn actions(cache: &Path, asked: &[String], fetch: bool) -> Vec<Vec<&'static Action>> {
    let all: Vec<Vec<String>> = asked
        .iter()
        .map(|a| std::iter::once(a.clone()).chain(parts(a)).collect())
        .collect();
    let flat: Vec<String> = all.iter().flatten().cloned().collect();
    let mut vectors = crate::meaning::near(cache, &flat, fetch).map(Vec::into_iter);
    all.iter()
        .map(|texts| {
            let ranked: Vec<Vec<&'static Action>> = texts
                .iter()
                .map(|t| {
                    // (a question changes nothing)
                    let reads = texts.len() == 1 && fusion_actions::asks(t);
                    match vectors.as_mut().and_then(Iterator::next) {
                        Some(v) => fusion_actions::meant(t, &v, MOST, reads).near,
                        None => fusion_actions::closest(t, MOST),
                    }
                    .into_iter()
                    .map(|f| f.action)
                    .filter(|a| !reads || a.risk == Risk::Read)
                    .collect()
                })
                .collect();
            merged(&ranked)
        })
        .collect()
}

/// The whole request's nearest and each part's, in turns, each once.
fn merged(ranked: &[Vec<&'static Action>]) -> Vec<&'static Action> {
    let mut out: Vec<&'static Action> = Vec::new();
    for i in 0..MOST {
        for r in ranked {
            if let Some(a) = r.get(i)
                && out.len() < MOST
                && !out.iter().any(|o| o.name == a.name)
            {
                out.push(a);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_and_its_parts() {
        assert!(parts("pause everything").is_empty());
        assert_eq!(
            parts("back it all up and then pause for now"),
            ["back it all up", "pause for now"]
        );
        // (names joined by "and" aren't a part)
        assert_eq!(parts("merge Ann and Anna"), ["merge Ann"]);
    }

    #[test]
    fn by_words_alone_both_things_are_found() {
        let none = std::env::temp_dir().join("fusion-no-models-here");
        let got = actions(
            &none,
            &["back up my data and show my workflows".to_string()],
            false,
        );
        let names: Vec<&str> = got[0].iter().map(|a| a.name).collect();
        assert!(
            names.contains(&"backup_now") && names.contains(&"flows") && names.len() <= MOST,
            "{names:?}"
        );
    }
}
