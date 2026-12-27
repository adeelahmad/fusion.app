//! A closer read, when the owner asks: the AI model in Settings › AI (Fusion's own, free and on this computer, unless
//! they chose another) reads someone's latest conversations and adds what the rules miss: things said another way or
//! in another language. It only ever adds, and every find must quote the line it's in, or it's left out.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::graph_ai::salvage;
use pycompat::Py;

use crate::cues::{Found, Kind, Said, Shape, find, meat};
use crate::read::{Talk, put, sig, talk};
use crate::store::{all, i, text};
use crate::when::due;

/// How many of someone's conversations one read takes, newest first.
pub const LATEST: usize = 6;
/// Characters of conversation in one question: what Fusion's own small model reads well at once.
const PIECE: usize = 6000;

const SYSTEM: &str = "You read a conversation between people and list two things only.\n\
1. promise: something one person says they will do for the other later (send, call, bring, pay back, ask, introduce).\n\
2. ask: something coming up or going on in a person's own life that a friend would ask about next time (an exam, an \
operation, a trip, a new job, someone ill), told by that person.\n\
Leave out small talk, plans already done, and things happening right now. Say nothing about mood or character.\n\
Answer with JSON only: {\"items\": [{\"line\": 12, \"kind\": \"promise\", \"for\": \"name of who it is for\", \
\"what\": \"what will be done, or what to ask about, in under 12 words\", \"quote\": \"the exact words from that line\"}]}. \
When there is nothing, answer {\"items\": []}.";

fn squeeze(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn get<'a>(d: &'a pycompat::Dict, k: &str) -> Option<&'a Py> {
    d.get_str(k)
}

/// One of the model's finds, when its words really are in the line it names (or the line beside it).
fn grounded(d: &pycompat::Dict, k: &Talk, names: &[String]) -> Option<Found> {
    let idx = match get(d, "line")? {
        Py::Str(s) => s.trim_matches(['[', ']', ' ']).parse::<i64>().ok()?,
        other => pycompat::to_json(other).as_i64()?,
    };
    let quote = get(d, "quote").map(Py::to_str)?;
    let q = squeeze(&quote);
    if q.chars().count() < 6 {
        return None;
    }
    let at = k.lines.iter().position(|l| l.idx == idx)?;
    let within = |l: &Said| {
        squeeze(&l.text).contains(&q)
            || l.english
                .as_deref()
                .is_some_and(|e| squeeze(e).contains(&q))
    };
    let line = [Some(at), at.checked_sub(1), Some(at + 1)]
        .into_iter()
        .flatten()
        .find(|n| k.lines.get(*n).is_some_and(within))?;
    let l = k.lines.get(line)?;
    let kind = match get(d, "kind")?.to_str().trim() {
        "promise" => Kind::Promise,
        "ask" | "news" => Kind::News,
        _ => return None,
    };
    let what = get(d, "what")
        .map(Py::to_str)?
        .split_whitespace()
        .take(20)
        .collect::<Vec<_>>()
        .join(" ");
    let what = what.trim_end_matches('.').to_string();
    if what.is_empty() {
        return None;
    }
    let to = if kind == Kind::News {
        None
    } else {
        let said = get(d, "for").map(Py::to_str).unwrap_or_default();
        names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(said.trim()))
            .filter(|w| *w != l.who)
            .or_else(|| (names.len() == 2).then(|| 1 - l.who.min(1)))
    };
    let quote = quote.trim().trim_matches(['"', '“', '”']).to_string();
    Some(Found {
        kind,
        line,
        from: l.who,
        to,
        due: k.day.and_then(|day| {
            due(&l.text, day).or_else(|| l.english.as_deref().and_then(|e| due(e, day)))
        }),
        text: what,
        shape: Shape::Plain,
        quote,
        topic: String::new(),
    })
}

/// The rules' finds, and each of the model's that isn't one of them.
fn joined(rules: Vec<Found>, model: Vec<Found>) -> Vec<Found> {
    let mut out = rules;
    for m in model {
        let known = out.iter().any(|r| {
            r.kind == m.kind
                && r.from == m.from
                && (r.line == m.line || {
                    let (a, b) = (meat(&r.text), meat(&m.text));
                    !a.is_empty() && a.iter().filter(|w| b.contains(w)).count() * 2 > a.len()
                })
        });
        if !known {
            out.push(m);
        }
    }
    out.sort_by_key(|f| f.line);
    out
}

/// One conversation read by the model as well as the rules: how many things it holds now.
pub fn one(
    st: &Store,
    media_id: i64,
    ask: &mut dyn FnMut(&str, &str) -> Result<String>,
    by: &str,
) -> Result<i64> {
    let Some(sig) = sig(st, media_id)? else {
        return Ok(0);
    };
    let k = talk(st, media_id)?;
    let names: Vec<String> = k
        .labels
        .iter()
        .map(|l| {
            let r = all(
                st,
                "SELECT v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? AND sp.label = ?",
                &[i(media_id), crate::store::t(l)],
            )?;
            Ok(r.first().map_or(l.clone(), |r| text(r, "name").to_string()))
        })
        .collect::<Result<_>>()?;
    let mut found = Vec::new();
    let mut piece = String::new();
    let mut pieces = Vec::new();
    for l in &k.lines {
        let words = l.english.as_deref().unwrap_or(&l.text);
        let shown = format!(
            "[{}] {}: {}\n",
            l.idx,
            names.get(l.who).map_or("?", String::as_str),
            words
        );
        if !piece.is_empty() && piece.len() + shown.len() > PIECE {
            pieces.push(std::mem::take(&mut piece));
        }
        piece.push_str(&shown);
    }
    if !piece.is_empty() {
        pieces.push(piece);
    }
    for p in &pieces {
        let said = ask(SYSTEM, p)?;
        for d in salvage(&said, &["items"])?
            .get("items")
            .into_iter()
            .flatten()
        {
            if let Py::Dict(d) = d {
                found.extend(grounded(d, &k, &names));
            }
        }
    }
    let all = joined(find(&k.lines, k.labels.len(), k.day), found);
    put(st, media_id, &sig, &k, &all, Some(by))
}
