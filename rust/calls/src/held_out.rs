//! Requests kept apart to measure with (`held_out.txt`), and how what a model wrote is judged against them.

use fusion_ask::calls::{self, Reply};
use fusion_ask::doing;
use serde_json::{Map, Value, json};

const FILE: &str = include_str!("../held_out.txt");

/// The day the requests are asked on: "by Friday" is a date.
pub const DAYS: &str = "Today is Tuesday 2026-12-29. Then: Wednesday 2026-12-30, Thursday 2026-12-31, Friday 2027-01-01, Saturday 2027-01-02, Sunday 2027-01-03, Monday 2027-01-04.";

/// What one call should be: any of these actions, and its parts.
#[derive(Debug, Clone)]
pub struct Want {
    pub actions: Vec<String>,
    pub parts: Map<String, Value>,
}

/// A request and the calls it comes to (none: there's nothing to do).
#[derive(Debug, Clone)]
pub struct Case {
    pub asked: String,
    pub want: Vec<Want>,
}

impl Case {
    /// Something it needs wasn't said, so it should be asked for.
    pub fn lacks(&self) -> bool {
        self.want.iter().any(|w| w.parts.contains_key("MISSING"))
    }

    /// What kind of request it is, for counting.
    pub fn kind(&self) -> &'static str {
        match self.want.len() {
            0 => "no call",
            _ if self.lacks() => "something missing",
            1 => "one call",
            _ => "several calls",
        }
    }
}

pub fn cases() -> Vec<Case> {
    FILE.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (asked, want) = l.rsplit_once(" => ")?;
            let want = if want.trim() == "-" {
                Vec::new()
            } else {
                want.split(" ; ")
                    .filter_map(|w| {
                        let (names, parts) = w.trim().split_once(' ')?;
                        Some(Want {
                            actions: names.split('|').map(str::to_string).collect(),
                            parts: serde_json::from_str(parts).ok()?,
                        })
                    })
                    .collect()
            };
            Some(Case {
                asked: asked.trim().to_string(),
                want,
            })
        })
        .collect()
}

/// What came of a request.
#[derive(Debug, Clone, PartialEq)]
pub enum Did {
    /// Nothing: it goes on as a question about the archive.
    Nothing,
    /// It asks for what's missing for this action, or offers a few.
    Asked(String),
    /// These calls, with the parts that were really said.
    Calls(Vec<(String, Value)>),
}

/// What Ask makes of a model's reply: what it made up is dropped, and what's needed and wasn't said is asked for.
pub fn done(reply: &str, offered: &[Value], asked: &str) -> Did {
    let Reply::Calls(got) = calls::read(reply, offered) else {
        return Did::Nothing;
    };
    let whole = got.len() == 1;
    let mut out = Vec::new();
    for (name, parts) in got {
        let Some(spec) = offered
            .iter()
            .find(|s| s["function"]["name"] == name.as_str())
        else {
            continue;
        };
        match doing::checked(spec, parts, asked, whole) {
            Ok(a) => out.push((name, a)),
            Err(_) => return Did::Asked(name),
        }
    }
    Did::Calls(out)
}

fn plain(v: &Value) -> String {
    let t = v.as_str().map_or_else(|| v.to_string(), str::to_string);
    t.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '/' || c == '-' || c == ':'))
        .filter(|w| !w.is_empty() && !["the", "a", "my"].contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

fn same(want: &Value, got: &Value) -> bool {
    match (want, got) {
        (Value::String(w), _) if w == "*" => true,
        (Value::Array(w), Value::Array(g)) => {
            let of = |l: &[Value]| {
                let mut l: Vec<String> = l.iter().map(plain).collect();
                l.sort();
                l
            };
            of(w) == of(g)
        }
        (Value::Array(w), g) => w.len() == 1 && plain(&w[0]) == plain(g),
        (w, g) => plain(w) == plain(g),
    }
}

/// Parts that are only how an answer is laid out: more or fewer harm nothing.
const LAYOUT: [&str; 7] = ["limit", "page", "per", "per_page", "offset", "sort", "note"];

fn fits(want: &Want, got: &(String, Value)) -> bool {
    let (name, args) = got;
    let none = Map::new();
    let args = args.as_object().unwrap_or(&none);
    // (the first action is the one its parts are written for; another may name them otherwise)
    if want.actions.iter().skip(1).any(|a| a == name) {
        return true;
    }
    want.actions.first() == Some(name)
        && want.parts.iter().all(|(k, v)| match k.strip_suffix('?') {
            Some(k) => args.get(k).is_none_or(|g| same(v, g)),
            None => args.get(k).is_some_and(|g| same(v, g)),
        })
        && args.keys().all(|k| {
            LAYOUT.contains(&k.as_str())
                || want.parts.contains_key(k)
                || want.parts.contains_key(&format!("{k}?"))
        })
}

/// How near what was done is to what was asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// Every call, with the right parts and in order (or nothing, when there's nothing to do).
    pub right: bool,
    /// The right actions, whatever their parts.
    pub actions: bool,
    /// It did something that wasn't asked for, and it changes something.
    pub harm: bool,
}

pub fn mark(case: &Case, did: &Did) -> Mark {
    let changes =
        |n: &str| fusion_actions::action(n).is_some_and(|a| a.risk != fusion_actions::Risk::Read);
    let named = |w: &Want, n: &str| w.actions.iter().any(|a| a == n);
    match did {
        Did::Nothing => Mark {
            right: case.want.is_empty(),
            actions: case.want.is_empty(),
            harm: false,
        },
        Did::Asked(name) => {
            let ok = case.lacks() && case.want.iter().any(|w| named(w, name));
            Mark {
                right: ok,
                actions: case.want.iter().any(|w| named(w, name)),
                harm: false,
            }
        }
        Did::Calls(got) => {
            let actions = got.len() == case.want.len()
                && case.want.iter().zip(got).all(|(w, g)| named(w, &g.0));
            let right =
                !case.lacks() && actions && case.want.iter().zip(got).all(|(w, g)| fits(w, g));
            Mark {
                right,
                actions,
                harm: got.iter().any(|g| {
                    changes(&g.0) && !case.want.iter().any(|w| named(w, &g.0) && fits(w, g))
                }),
            }
        }
    }
}

/// The messages that ask a model for a case's calls.
pub fn ask(offered: &[Value], case: &Case) -> Vec<Value> {
    calls::ask(offered, DAYS, &case.asked)
}

/// The calls a case wants, as the model would write them (for the tests, and to see that a right reply is right).
pub fn answer(case: &Case) -> String {
    let calls: Vec<(String, Value)> = case
        .want
        .iter()
        .map(|w| {
            let parts: Map<String, Value> = w
                .parts
                .iter()
                .filter(|(k, _)| !k.ends_with('?') && *k != "MISSING")
                .map(|(k, v)| {
                    let v = if *v == json!("*") {
                        json!(case.asked)
                    } else {
                        v.clone()
                    };
                    (k.clone(), v)
                })
                .collect();
            (w.actions[0].clone(), Value::Object(parts))
        })
        .collect();
    calls::write(&calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(c: &Case) -> Vec<Value> {
        c.want
            .iter()
            .filter_map(|w| fusion_actions::action(&w.actions[0]))
            .map(fusion_actions::Action::spec)
            .collect()
    }

    #[test]
    fn every_line_reads_and_its_own_answer_is_right() {
        let all = cases();
        assert!(all.len() > 120, "{}", all.len());
        let mut wrong = Vec::new();
        for c in &all {
            for w in &c.want {
                for a in w.actions.iter().filter(|a| *a != "open_page") {
                    assert!(fusion_actions::action(a).is_some(), "{a}: {}", c.asked);
                }
            }
            if c.want.iter().any(|w| w.actions[0] == "open_page") {
                continue;
            }
            let did = done(&answer(c), &specs(c), &c.asked);
            if !mark(c, &did).right {
                wrong.push(format!("{} -> {did:?}", c.asked));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn what_is_wrong_is_wrong() {
        let c = cases()
            .into_iter()
            .find(|c| c.asked.starts_with("mark recording 5"))
            .unwrap();
        let of = |n: &str, a: Value| mark(&c, &Did::Calls(vec![(n.into(), a)]));
        let good = of("tag_add", json!({"add": ["Private"], "target": "m5"}));
        assert!(good.right && !good.harm);
        let other = of("tag_add", json!({"add": ["private"], "target": "m6"}));
        assert!(!other.right && other.actions && other.harm);
        assert!(of("pause", json!({})).harm && !of("tags", json!({})).harm);
        assert!(!mark(&c, &Did::Nothing).right);
    }
}
