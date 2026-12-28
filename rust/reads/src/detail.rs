//! pytts/detail.py: what the recording page shows beyond the catalogue record: chapters (yours,
//! the AI's, or worked out from the transcript), how sure each speaker's name is, recordings like
//! this one, and the archival description that IIIF publishes.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py, str_repr};

use crate::db::{self, at, i, set};
use crate::py::{dget, dict, get_attr, int, iter_or_empty, s, str_or_empty};
use crate::words::{STOPWORDS, Words, tokens};

pub static CHAPTER_STOP: LazyLock<Words> = LazyLock::new(|| {
    let mut w = STOPWORDS.clone();
    w.extend(
        "yeah okay right just like know think going really thing things then well
also want said says some much more there here been very good have this that what with from they them would could
should about into your youre dont didnt cant wont theyre were will haan nahi kya hai hain tha thi aur bhi kar karo"
            .split_whitespace()
            .map(str::to_string),
    );
    w
});

fn secs(stamp: &str) -> f64 {
    let mut t = 0.0;
    for part in stamp.split(':') {
        t = t * 60.0 + pycompat::float_from_str(part).unwrap_or(0.0);
    }
    t
}

fn num(v: &Py) -> Option<f64> {
    crate::py::number(v)
}

fn order(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
}

/// A Counter of words, in first-seen order.
fn counter(words: Vec<String>) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for w in words {
        match seen.get(&w) {
            Some(&k) => out[k].1 += 1,
            None => {
                seen.insert(w.clone(), out.len());
                out.push((w, 1));
            }
        }
    }
    out
}

/// `float(seg.get("t1") or seg["t0"])`.
fn end_of(g: &Dict) -> f64 {
    num(at(g, "t1"))
        .filter(|&x| x != 0.0)
        .or_else(|| num(at(g, "t0")))
        .unwrap_or(0.0)
}

/// Chapters from the transcript alone: cut near even times at the longest pause (a change of
/// speaker helps), each titled by the words that set it apart from the rest of the recording.
pub fn auto_chapters(segments: &[Dict], duration: Option<f64>) -> Vec<Py> {
    chapters_every(segments, duration, None)
}

/// [`auto_chapters`], or about one every `every_s` seconds (at most 200): how a long meeting is split into parts.
pub fn chapters_every(segments: &[Dict], duration: Option<f64>, every_s: Option<f64>) -> Vec<Py> {
    let segs: Vec<&Dict> = segments
        .iter()
        .filter(|g| {
            !pycompat::strip(&str_or_empty(at(g, "text"))).is_empty()
                && !matches!(at(g, "t0"), Py::None)
        })
        .collect();
    let Some(last) = segs.last() else {
        return Vec::new();
    };
    let total = match duration.filter(|&d| d != 0.0) {
        Some(d) => d,
        None => end_of(last),
    };
    let n: usize = match every_s.filter(|e| *e > 0.0) {
        Some(every) => ((total / every).round_ties_even() as i64).clamp(1, 200) as usize,
        None if total < 240.0 => 1,
        None => ((total / 360.0).round_ties_even() as i64).clamp(2, 12) as usize,
    };
    let mut cuts: Vec<usize> = vec![0];
    for k in 1..n {
        let (target, window) = (k as f64 * total / n as f64, total / n as f64 * 0.35);
        let (mut best, mut score): (Option<usize>, f64) = (None, -1e9);
        for j in cuts[cuts.len() - 1] + 1..segs.len() {
            let t = num(at(segs[j], "t0")).unwrap_or(0.0);
            if t < target - window {
                continue;
            }
            if t > target + window {
                break;
            }
            let gap = (t - end_of(segs[j - 1])).max(0.0);
            let change = if at(segs[j], "speaker") != at(segs[j - 1], "speaker") {
                1.0
            } else {
                0.0
            };
            let sc = gap.min(8.0) + change - (t - target).abs() / window * 0.75;
            if sc > score {
                best = Some(j);
                score = sc;
            }
        }
        if let Some(b) = best.filter(|&b| b != 0) {
            cuts.push(b);
        }
    }
    let parts: Vec<&[&Dict]> = cuts
        .iter()
        .enumerate()
        .map(|(j, &c)| &segs[c..cuts.get(j + 1).copied().unwrap_or(segs.len())])
        .collect();
    let counts: Vec<Vec<(String, i64)>> = parts
        .iter()
        .map(|p| {
            let text = p
                .iter()
                .map(|g| at(g, "text").to_str())
                .collect::<Vec<_>>()
                .join(" ");
            counter(tokens(&text, 4, &CHAPTER_STOP))
        })
        .collect();
    let mut df: HashMap<&str, i64> = HashMap::new();
    for c in &counts {
        for (w, _) in c {
            *df.entry(w.as_str()).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    for (j, (p, c)) in parts.iter().zip(&counts).enumerate() {
        let mut ranked: Vec<(f64, &str)> = c
            .iter()
            .map(|(w, n)| {
                let d = df[w.as_str()] as f64;
                (
                    -(*n as f64 * (1.5 + parts.len() as f64 / d).ln()),
                    w.as_str(),
                )
            })
            .collect();
        ranked.sort_by(|a, b| order(a.0, b.0).then(a.1.cmp(b.1)));
        let top: Vec<&str> = ranked.iter().take(3).map(|(_, w)| *w).collect();
        let title = if top.is_empty() {
            format!("Part {}", j + 1)
        } else {
            pycompat::capitalize(&top.join(", "))
        };
        out.push(dict([
            ("t", Py::Float(num(at(p[0], "t0")).unwrap_or(0.0))),
            ("title", s(title)),
            ("text", s("")),
        ]));
    }
    out
}

/// '- **[00:12:34] Title** - one sentence' lines (the chapters workflow) -> chapters.
pub fn parse_chapters(markdown: &str) -> Vec<Py> {
    let stamp = pycompat::re!(r"\[?\(?((?:\d{1,2}:)?\d{1,2}:\d{2})(?:\.\d+)?\)?\]?");
    let mut out: Vec<(f64, Py)> = Vec::new();
    for line in pycompat::splitlines(markdown) {
        let Some(m) = pycompat::re!(r"\s*(?:[-*+]|\d+[.)])\s*(.*)$").match_start(line) else {
            continue;
        };
        let rest = pycompat::strip(m.group(1).unwrap_or_default()).to_string();
        let head: String = rest.chars().take(24).collect();
        let Some(st) = stamp.search(&head) else {
            continue;
        };
        let body = format!("{}{}", &rest[..st.start], &rest[st.end..]);
        let body = pycompat::strip(pycompat::strip(&body).trim_matches('*')).to_string();
        let body =
            pycompat::strip(&pycompat::re!(r"^\*+|\*+$").sub_with(&body, 0, |_| String::new()))
                .to_string();
        let parts = pycompat::re!(r"\*\*\s*[-–—:]?\s*|\s+[-–—]\s+").split(&body, 1);
        let part = |k: usize| parts.get(k).cloned().flatten().unwrap_or_default();
        let title = part(0).trim_matches(|c| " *-–—:".contains(c)).to_string();
        let text = if parts.len() > 1 {
            part(1).trim_matches(|c| c == ' ' || c == '*').to_string()
        } else {
            String::new()
        };
        if !title.is_empty() {
            let t = secs(st.group(1).unwrap_or("0"));
            out.push((
                t,
                dict([("t", Py::Float(t)), ("title", s(title)), ("text", s(text))]),
            ));
        }
    }
    out.sort_by(|a, b| order(a.0, b.0));
    out.into_iter().map(|(_, v)| v).collect()
}

/// Yours if you made them, else the newest AI chapters, else worked out from the transcript.
pub fn chapters(st: &Store, media_id: i64) -> Result<Py> {
    let Some(m) = db::one(
        st,
        "SELECT duration, chapters FROM media WHERE id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(db::lookup_error("no such recording"));
    };
    if at(&m, "chapters").truthy()
        && let Some(items) = db::loads(at(&m, "chapters"))
        && items.truthy()
    {
        return Ok(dict([("source", s("yours")), ("items", items)]));
    }
    if let Some(doc) = db::one(
        st,
        "SELECT id, content, model, created FROM ai_docs WHERE media_id = ? AND workflow = 'chapters' \
         ORDER BY created DESC LIMIT 1",
        &[int(media_id)],
    )? {
        let items = parse_chapters(&str_or_empty(at(&doc, "content")));
        if !items.is_empty() {
            let mut d = Dict::new();
            for k in ["id", "model", "created"] {
                set(&mut d, k, at(&doc, k).clone());
            }
            return Ok(dict([
                ("source", s("ai")),
                ("items", Py::List(items)),
                ("doc", Py::Dict(d)),
            ]));
        }
    }
    let segs = db::all(
        st,
        "SELECT t0, t1, speaker, text FROM segments WHERE media_id = ? ORDER BY idx",
        &[int(media_id)],
    )?;
    Ok(dict([
        ("source", s("auto")),
        (
            "items",
            Py::List(auto_chapters(&segs, num(at(&m, "duration")))),
        ),
    ]))
}

/// Your chapters (None or [] goes back to the AI's / the worked-out ones).
pub fn save_chapters(st: &Store, media_id: i64, items: &Py) -> Result<Py> {
    let mut clean: Vec<(f64, Py)> = Vec::new();
    for c in iter_or_empty(Some(items))? {
        let title = pycompat::strip(&str_or_empty(get_attr(&c, "title")?)).to_string();
        let tv = crate::py::get_or_none(&c, "t");
        let tv = if tv.truthy() { tv.clone() } else { int(0) };
        let t = crate::py::py_float(&tv)
            .map_err(|_| {
                db::value_error(format!(
                    "chapter {}: the time should be seconds",
                    str_repr(&title)
                ))
            })?
            .max(0.0);
        if !title.is_empty() {
            let text =
                pycompat::strip(&str_or_empty(crate::py::get_or_none(&c, "text"))).to_string();
            let t = pycompat::round_float(t, 2);
            clean.push((
                t,
                dict([
                    ("t", Py::Float(t)),
                    ("title", s(title.chars().take(200).collect::<String>())),
                    ("text", s(text.chars().take(1000).collect::<String>())),
                ]),
            ));
        }
    }
    clean.sort_by(|a, b| order(a.0, b.0));
    let list: Vec<Py> = clean.into_iter().map(|(_, v)| v).collect();
    let stored = if list.is_empty() {
        Py::None
    } else {
        s(db::dumps_u(&Py::List(list)))
    };
    db::exec(
        st,
        "UPDATE media SET chapters = ?, extra_at = NULL WHERE id = ?",
        &[stored, int(media_id)],
    )?;
    db::commit(st)?;
    chapters(st, media_id)
}

/// `float(np.linalg.norm(v)) or 1.0` of a float32 voiceprint.
fn norm_or_one(v: &[f32]) -> Result<f64> {
    let n = f64::from(fusion_catalogue::vec::dot32(v, v)?.sqrt());
    Ok(if n == 0.0 { 1.0 } else { n })
}

/// For each speaker with a voiceprint: its likeness to the voice it's named as, and the closest
/// others.
pub fn speaker_matches(st: &Store, media_id: i64) -> Result<Py> {
    use fusion_catalogue::vec as v;
    let sp = db::all(
        st,
        "SELECT sp.label, sp.centroid, sp.voice_id FROM speakers sp WHERE sp.media_id = ? AND \
         sp.centroid IS NOT NULL",
        &[int(media_id)],
    )?;
    let mut out = Dict::new();
    if sp.is_empty() {
        return Ok(Py::Dict(out));
    }
    let vs = db::all(
        st,
        "SELECT id, name, centroid, COALESCE(auto, 0) AS auto FROM voices WHERE centroid IS NOT NULL",
        &[],
    )?;
    for g in &sp {
        let x = v::vec(at(g, "centroid"))?;
        let nx = norm_or_one(&x)?;
        let mut scored: Vec<(f64, &Dict)> = Vec::new();
        for voice in &vs {
            let y = v::vec(at(voice, "centroid"))?;
            if y.len() != x.len() {
                continue;
            }
            // a float32 dot over a Python float: numpy divides in float32
            let d = v::dot32(&x, &y)? / ((nx * norm_or_one(&y)?) as f32);
            scored.push((f64::from(d), voice));
        }
        scored.sort_by(|a, b| order(b.0, a.0));
        let own = scored
            .iter()
            .find(|(_, voice)| at(voice, "id") == at(g, "voice_id"))
            .map(|(sc, _)| *sc);
        let alternatives: Vec<Py> = scored
            .iter()
            .filter(|(_, voice)| at(voice, "id") != at(g, "voice_id"))
            .take(3)
            .map(|(sc, voice)| {
                dict([
                    ("name", at(voice, "name").clone()),
                    ("score", Py::Float(pycompat::round_float(*sc, 2))),
                    ("auto", Py::Bool(at(voice, "auto").truthy())),
                ])
            })
            .collect();
        out.insert(
            at(g, "label").clone(),
            dict([
                (
                    "score",
                    own.map_or(Py::None, |o| Py::Float(pycompat::round_float(o, 2))),
                ),
                ("alternatives", Py::List(alternatives)),
            ]),
        );
    }
    Ok(Py::Dict(out))
}

/// The same people (by how long they speak in both), the same distinctive words, the same folder.
pub fn similar(st: &Store, media_id: i64, k: i64) -> Result<Vec<Py>> {
    let Some(me) = db::one(
        st,
        "SELECT m.id, m.dir, r.transcript FROM media m LEFT JOIN results r ON r.media_id = m.id \
         WHERE m.id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(db::lookup_error("no such recording"));
    };
    // score, in the order recordings came in (a dict's order: ties keep it)
    let mut order_: Vec<i64> = Vec::new();
    let mut score: HashMap<i64, f64> = HashMap::new();
    let mut people_of: HashMap<i64, HashSet<String>> = HashMap::new();
    let mut folder: HashSet<i64> = HashSet::new();
    fn add(order_: &mut Vec<i64>, score: &mut HashMap<i64, f64>, id: i64, value: f64) {
        if !score.contains_key(&id) {
            order_.push(id);
        }
        score.insert(id, value);
    }
    let people = db::all(
        st,
        "SELECT o.media_id AS id, v.name, MIN(COALESCE(o.seconds, 0), COALESCE(sp.seconds, 0)) AS secs \
         FROM speakers sp JOIN speakers o ON o.voice_id = sp.voice_id AND o.media_id != sp.media_id \
         JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ?",
        &[int(media_id)],
    )?;
    if !people.is_empty() {
        let top = people
            .iter()
            .filter_map(|p| num(at(p, "secs")))
            .fold(f64::NEG_INFINITY, f64::max);
        let top = if top == 0.0 { 1.0 } else { top };
        for p in &people {
            let id = i(at(p, "id")).unwrap_or(0);
            let secs_ = num(at(p, "secs")).unwrap_or(0.0);
            let before = score.get(&id).copied().unwrap_or(0.0);
            add(
                &mut order_,
                &mut score,
                id,
                before + 0.6 * (secs_ / top).min(1.0) + 0.15,
            );
            people_of
                .entry(id)
                .or_default()
                .insert(at(p, "name").to_str());
        }
    }
    let mine = counter(tokens(
        &str_or_empty(at(&me, "transcript")),
        4,
        &CHAPTER_STOP,
    ));
    let mut ranked = mine;
    ranked.sort_by_key(|w| std::cmp::Reverse(w.1));
    let words: Vec<String> = ranked
        .into_iter()
        .take(40)
        .filter(|(_, n)| *n >= 2)
        .map(|(w, _)| w)
        .take(14)
        .collect();
    if !words.is_empty() && st.fts() {
        let q = words
            .iter()
            .map(|w| format!("\"{w}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let rows = db::all(
            st,
            "SELECT s.media_id AS id, SUM(-segments_fts.rank) AS rel, COUNT(*) AS n FROM segments_fts \
             JOIN segments s ON s.id = segments_fts.rowid WHERE segments_fts MATCH ? AND s.media_id != ? \
             GROUP BY s.media_id ORDER BY rel DESC LIMIT 60",
            &[s(q), int(media_id)],
        )?;
        if !rows.is_empty() {
            let best = rows
                .iter()
                .filter_map(|r| num(at(r, "rel")))
                .fold(f64::NEG_INFINITY, f64::max);
            let best = if best == 0.0 { 1.0 } else { best };
            for r in &rows {
                let id = i(at(r, "id")).unwrap_or(0);
                let before = score.get(&id).copied().unwrap_or(0.0);
                let rel = num(at(r, "rel")).unwrap_or(0.0);
                add(&mut order_, &mut score, id, before + 0.5 * rel / best);
            }
        }
    }
    let same_dir: HashSet<i64> = db::all(
        st,
        "SELECT id FROM media WHERE dir = ? AND id != ?",
        &[at(&me, "dir").clone(), int(media_id)],
    )?
    .iter()
    .filter_map(|r| i(at(r, "id")))
    .collect();
    for id in order_.clone() {
        if same_dir.contains(&id) {
            let before = score[&id];
            score.insert(id, before + 0.1);
            folder.insert(id);
        }
    }
    // music: on its own page
    let music: HashSet<i64> = db::all(
        st,
        &format!(
            "SELECT media_id FROM media_class WHERE media_id IN {}",
            fusion_catalogue::MUSIC
        ),
        &[],
    )?
    .iter()
    .filter_map(|r| i(at(r, "media_id")))
    .collect();
    let mut ids: Vec<i64> = order_
        .iter()
        .copied()
        .filter(|x| !music.contains(x))
        .collect();
    ids.sort_by(|a, b| order(score[b], score[a]));
    // `[:k]`: a negative k leaves that many off the end
    let keep = if k >= 0 {
        usize::try_from(k).unwrap_or(usize::MAX)
    } else {
        ids.len()
            .saturating_sub(usize::try_from(k.unsigned_abs()).unwrap_or(usize::MAX))
    };
    ids.truncate(keep);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: HashMap<i64, Dict> = db::all(
        st,
        &format!(
            "SELECT m.id, m.name, m.title, m.dated, m.duration, r.language, r.transcript FROM media m \
             LEFT JOIN results r ON r.media_id = m.id WHERE m.id IN ({})",
            vec!["?"; ids.len()].join(",")
        ),
        &db::ints(&ids),
    )?
    .into_iter()
    .map(|r| (i(at(&r, "id")).unwrap_or(0), r))
    .collect();
    let mut out = Vec::new();
    for id in ids {
        let Some(r) = rows.get(&id) else {
            continue;
        };
        let mut r = r.clone();
        let tr = r.remove_str("transcript").unwrap_or(Py::None);
        let theirs: HashSet<String> = tokens(&str_or_empty(&tr), 4, &CHAPTER_STOP)
            .into_iter()
            .collect();
        let shared: Vec<String> = words
            .iter()
            .filter(|w| theirs.contains(*w))
            .take(6)
            .cloned()
            .collect();
        let mut people: Vec<String> = people_of
            .get(&id)
            .map(|p| p.iter().cloned().collect())
            .unwrap_or_default();
        people.sort();
        set(
            &mut r,
            "score",
            Py::Float(pycompat::round_float(score[&id], 3)),
        );
        set(&mut r, "people", crate::py::strs(&people));
        set(&mut r, "words", crate::py::strs(&shared));
        set(&mut r, "same_folder", Py::Bool(folder.contains(&id)));
        out.push(Py::Dict(r));
    }
    Ok(out)
}

// --------------------------------------------------------------------------- the archival description

pub const RIGHTS: [(&str, &str); 18] = [
    (
        "http://creativecommons.org/licenses/by/4.0/",
        "CC BY 4.0 — Attribution 4.0",
    ),
    (
        "http://creativecommons.org/licenses/by-sa/4.0/",
        "CC BY-SA 4.0 — Attribution-ShareAlike 4.0",
    ),
    (
        "http://creativecommons.org/licenses/by-nc/4.0/",
        "CC BY-NC 4.0 — Attribution-NonCommercial 4.0",
    ),
    (
        "http://creativecommons.org/licenses/by-nc-sa/4.0/",
        "CC BY-NC-SA 4.0 — Attribution-NonCommercial-ShareAlike 4.0",
    ),
    (
        "http://creativecommons.org/licenses/by-nd/4.0/",
        "CC BY-ND 4.0 — Attribution-NoDerivatives 4.0",
    ),
    (
        "http://creativecommons.org/licenses/by-nc-nd/4.0/",
        "CC BY-NC-ND 4.0 — Attribution-NonCommercial-NoDerivatives 4.0",
    ),
    (
        "http://creativecommons.org/publicdomain/zero/1.0/",
        "CC0 1.0 — Public domain dedication",
    ),
    (
        "http://creativecommons.org/publicdomain/mark/1.0/",
        "PDM 1.0 — Public domain mark",
    ),
    (
        "http://rightsstatements.org/vocab/InC/1.0/",
        "InC — In Copyright",
    ),
    (
        "http://rightsstatements.org/vocab/InC-EDU/1.0/",
        "InC-EDU — In Copyright, educational use permitted",
    ),
    (
        "http://rightsstatements.org/vocab/InC-NC/1.0/",
        "InC-NC — In Copyright, non-commercial use permitted",
    ),
    (
        "http://rightsstatements.org/vocab/InC-RUU/1.0/",
        "InC-RUU — In Copyright, rights-holder(s) unlocatable",
    ),
    (
        "http://rightsstatements.org/vocab/NoC-US/1.0/",
        "NoC-US — No Copyright, United States",
    ),
    (
        "http://rightsstatements.org/vocab/NoC-NC/1.0/",
        "NoC-NC — No Copyright, non-commercial use only",
    ),
    (
        "http://rightsstatements.org/vocab/NoC-OKLR/1.0/",
        "NoC-OKLR — No Copyright, other known legal restrictions",
    ),
    (
        "http://rightsstatements.org/vocab/NKC/1.0/",
        "NKC — No Known Copyright",
    ),
    (
        "http://rightsstatements.org/vocab/CNE/1.0/",
        "CNE — Copyright Not Evaluated",
    ),
    (
        "http://rightsstatements.org/vocab/UND/1.0/",
        "UND — Copyright Undetermined",
    ),
];

pub const DCTERMS: [&str; 27] = [
    "alternative",
    "abstract",
    "audience",
    "bibliographicCitation",
    "contributor",
    "coverage",
    "created",
    "creator",
    "date",
    "educationLevel",
    "extent",
    "isPartOf",
    "hasPart",
    "isVersionOf",
    "language",
    "medium",
    "provenance",
    "publisher",
    "references",
    "relation",
    "rightsHolder",
    "source",
    "spatial",
    "subject",
    "tableOfContents",
    "temporal",
    "type",
];
pub const ACCESS: [&str; 3] = ["private", "restricted", "public"];
pub const OPEN_PARTS: [&str; 3] = ["media", "text", "index"];

fn rights_py() -> Py {
    Py::List(
        RIGHTS
            .iter()
            .map(|(a, b)| Py::Tuple(vec![s(*a), s(*b)]))
            .collect(),
    )
}

fn lang_ok(k: &str) -> bool {
    pycompat::re!(r"^(none|[a-z]{2,3}(-[A-Za-z0-9]{2,8})*)$")
        .match_start(k)
        .is_some()
}

/// `str(v or "").strip()`.
fn text(v: &Py) -> String {
    pycompat::strip(&str_or_empty(v)).to_string()
}

fn url(v: &Py, what: &str) -> Result<String> {
    let t = text(v);
    if !t.is_empty() && pycompat::re!(r"^https?://\S+$").match_start(&t).is_none() {
        return Err(db::value_error(format!(
            "{what}: a web address (http:// or https://), not {}",
            str_repr(&t)
        )));
    }
    Ok(t)
}

fn langmap(v: &Py, what: &str) -> Result<Py> {
    let d = match v {
        Py::None => return Ok(Py::Dict(Dict::new())),
        Py::Str(t) => {
            let t = pycompat::strip(t);
            return Ok(if t.is_empty() {
                Py::Dict(Dict::new())
            } else {
                dict([("none", s(t))])
            });
        }
        Py::Dict(d) => d,
        _ => {
            return Err(db::value_error(format!(
                "{what}: text per language, like {{\"en\": \"...\"}}"
            )));
        }
    };
    let mut out = Dict::new();
    for (k, t) in d.iter() {
        let k = pycompat::strip(&k.to_str()).to_string();
        let k = if k.is_empty() { "none".to_string() } else { k };
        if !lang_ok(&k) {
            return Err(db::value_error(format!(
                "{what}: {} isn't a language code (en, ur, ur-Latn, none)",
                str_repr(&k)
            )));
        }
        let tt = text(t);
        if !tt.is_empty() {
            out.insert(s(k), s(tt));
        }
    }
    Ok(Py::Dict(out))
}

/// `list(dict.fromkeys(...))`.
fn unique(items: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in items {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

/// `[str(x).strip() for x in v or [] if str(x).strip()]`.
fn stripped(v: Option<&Py>) -> Result<Vec<String>> {
    Ok(iter_or_empty(v)?
        .iter()
        .map(|x| pycompat::strip(&x.to_str()).to_string())
        .filter(|x| !x.is_empty())
        .collect())
}

/// Check and tidy an archival description; unknown keys are refused.
pub fn clean_description(d: &Dict) -> Result<Dict> {
    const KNOWN: [&str; 15] = [
        "label",
        "summary",
        "navDate",
        "languages",
        "people",
        "subjects",
        "rights",
        "requiredStatement",
        "provider",
        "homepage",
        "identifiers",
        "related",
        "pairs",
        "dcterms",
        "open",
    ];
    let mut extra: Vec<String> = d
        .iter()
        .map(|(k, _)| k.to_str())
        .filter(|k| !KNOWN.contains(&k.as_str()))
        .collect();
    if !extra.is_empty() {
        extra.sort();
        extra.dedup();
        return Err(db::value_error(format!(
            "unknown parts: {}",
            extra.join(", ")
        )));
    }
    let mut out = Dict::new();
    let g = |k: &str| d.get_str(k);
    let none = Py::None;
    let gv = |k: &str| d.get_str(k).unwrap_or(&none);
    if let Some(v) = g("label") {
        set(&mut out, "label", langmap(v, "titles")?);
    }
    if let Some(v) = g("summary") {
        set(&mut out, "summary", langmap(v, "summaries")?);
    }
    if let Some(v) = g("navDate").filter(|v| v.truthy()) {
        if fusion_config::filters::parse_when(&s(v.to_str()), fusion_catalogue::clock::time())
            .is_err()
        {
            return Err(db::value_error(format!(
                "date: {} isn't a date (2024-03-01, or with a time)",
                v.repr()
            )));
        }
        set(&mut out, "navDate", s(pycompat::strip(&v.to_str())));
    }
    if g("languages").is_some() {
        let langs = stripped(g("languages"))?;
        let bad: Vec<&str> = langs
            .iter()
            .filter(|x| !lang_ok(x))
            .map(String::as_str)
            .collect();
        if !bad.is_empty() {
            return Err(db::value_error(format!(
                "languages: {} aren't language codes (en, ur, ur-Latn)",
                bad.join(", ")
            )));
        }
        set(&mut out, "languages", crate::py::strs(&unique(langs)));
    }
    if g("people").is_some() {
        let mut people = Vec::new();
        for p in iter_or_empty(g("people"))? {
            let name = text(dget(&p, "name")?);
            if name.is_empty() {
                continue;
            }
            let role_v = dget(&p, "role")?;
            let role = pycompat::lower(&if role_v.truthy() {
                role_v.to_str()
            } else {
                "contributor".to_string()
            });
            if role != "creator" && role != "contributor" {
                return Err(db::value_error(format!(
                    "{name}: creator or contributor, not {}",
                    str_repr(&role)
                )));
            }
            let mut pd = Dict::new();
            set(&mut pd, "name", s(name));
            set(&mut pd, "role", s(role));
            let voice = dget(&p, "voice")?;
            if voice.truthy() {
                set(&mut pd, "voice", s(voice.to_str()));
            }
            people.push(Py::Dict(pd));
        }
        set(&mut out, "people", Py::List(people));
    }
    if g("subjects").is_some() {
        let subjects = unique(stripped(g("subjects"))?);
        set(&mut out, "subjects", crate::py::strs(&subjects));
    }
    if g("rights").is_some() {
        let r = text(gv("rights"));
        if !r.is_empty()
            && pycompat::re!(
                r"^https?://(creativecommons\.org/(licenses|publicdomain)/|rightsstatements\.org/vocab/)"
            )
            .match_start(&r)
            .is_none()
        {
            return Err(db::value_error(
                "rights: a Creative Commons licence or a RightsStatements.org statement (its web address)",
            ));
        }
        set(&mut out, "rights", s(r));
    }
    if g("requiredStatement").is_some() {
        let rs = match gv("requiredStatement") {
            Py::Str(t) if !t.is_empty() => {
                dict([("label", s("Attribution")), ("value", s(t.clone()))])
            }
            other => other.clone(),
        };
        let label = dget(&rs, "label")?;
        let label = if label.truthy() {
            pycompat::strip(&label.to_str()).to_string()
        } else {
            "Attribution".to_string()
        };
        let value = text(dget(&rs, "value")?);
        set(
            &mut out,
            "requiredStatement",
            dict([("label", s(label)), ("value", s(value))]),
        );
    }
    if g("provider").is_some() {
        let pv = gv("provider");
        let label = text(dget(pv, "label")?);
        let homepage = url(dget(pv, "homepage")?, "provider's homepage")?;
        let logo = url(dget(pv, "logo")?, "provider's logo")?;
        set(
            &mut out,
            "provider",
            dict([
                ("label", s(label)),
                ("homepage", s(homepage)),
                ("logo", s(logo)),
            ]),
        );
    }
    if g("homepage").is_some() {
        set(&mut out, "homepage", s(url(gv("homepage"), "homepage")?));
    }
    if g("identifiers").is_some() {
        set(
            &mut out,
            "identifiers",
            crate::py::strs(&stripped(g("identifiers"))?),
        );
    }
    if g("related").is_some() {
        let mut rel = Vec::new();
        for x in iter_or_empty(g("related"))? {
            if !dget(&x, "url")?.truthy() {
                continue;
            }
            let label = text(dget(&x, "label")?);
            rel.push(dict([
                ("label", s(label)),
                ("url", s(url(dget(&x, "url")?, "related link")?)),
            ]));
        }
        set(&mut out, "related", Py::List(rel));
    }
    if g("pairs").is_some() {
        let mut pairs = Vec::new();
        for x in iter_or_empty(g("pairs"))? {
            if !(dget(&x, "label")?.truthy() && dget(&x, "value")?.truthy()) {
                continue;
            }
            pairs.push(dict([
                ("label", s(text(dget(&x, "label")?))),
                ("value", s(text(dget(&x, "value")?))),
            ]));
        }
        set(&mut out, "pairs", Py::List(pairs));
    }
    if g("dcterms").is_some() {
        let mut terms = Vec::new();
        for x in iter_or_empty(g("dcterms"))? {
            let (term, value) = (text(dget(&x, "term")?), text(dget(&x, "value")?));
            if term.is_empty() || value.is_empty() {
                continue;
            }
            if !DCTERMS.contains(&term.as_str()) {
                return Err(db::value_error(format!(
                    "dcterms:{term} isn't one this knows ({})",
                    DCTERMS.join(", ")
                )));
            }
            terms.push(dict([("term", s(term)), ("value", s(value))]));
        }
        set(&mut out, "dcterms", Py::List(terms));
    }
    if g("open").is_some() {
        let op = gv("open");
        dget(op, "media")?;
        let mut o = Dict::new();
        for k in OPEN_PARTS {
            let v = crate::py::get(op, k).is_none_or(Py::truthy);
            set(&mut o, k, Py::Bool(v));
        }
        set(&mut out, "open", Py::Dict(o));
    }
    Ok(out)
}

pub fn description(st: &Store, media_id: i64) -> Result<Py> {
    let Some(m) = db::one(
        st,
        "SELECT id, title, description, dated, date_set, language, descriptive, access FROM media m \
         LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(db::lookup_error("no such recording"));
    };
    let raw = at(&m, "descriptive");
    let raw = if raw.truthy() {
        raw.to_str()
    } else {
        "{}".into()
    };
    let mut d = match pycompat::json_loads(&raw) {
        Ok(Py::Dict(d)) => d,
        Ok(other) => {
            return Err(PyError::new(
                "AttributeError",
                format!(
                    "'{}' object has no attribute 'setdefault'",
                    other.type_name()
                ),
            ));
        }
        Err(_) => Dict::new(),
    };
    if d.get_str("open").is_none() {
        let mut o = Dict::new();
        for k in OPEN_PARTS {
            set(&mut o, k, Py::Bool(true));
        }
        set(&mut d, "open", Py::Dict(o));
    }
    let access = at(&m, "access");
    Ok(dict([
        ("description", Py::Dict(d)),
        (
            "access",
            if access.truthy() {
                access.clone()
            } else {
                s("private")
            },
        ),
        ("rights", rights_py()),
        ("dcterms", crate::py::strs(&DCTERMS)),
        ("title", at(&m, "title").clone()),
        ("summary", at(&m, "description").clone()),
        ("dated", at(&m, "dated").clone()),
        ("language", at(&m, "language").clone()),
    ]))
}

/// Merge changes into the archival description (a part set to null goes); access on its own key.
pub fn describe(st: &Store, media_id: i64, changes: &Py) -> Result<Py> {
    let cur = match crate::py::get(&description(st, media_id)?, "description") {
        Some(Py::Dict(d)) => d.clone(),
        _ => Dict::new(),
    };
    let Py::Dict(ch) = changes else {
        return Err(PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'items'", changes.type_name()),
        ));
    };
    let mut ch = ch.clone();
    let access = ch.remove_str("access").filter(|a| !matches!(a, Py::None));
    if let Some(a) = &access
        && !ACCESS.iter().any(|x| s(*x) == *a)
    {
        return Err(db::value_error(format!("access: {}", ACCESS.join(", "))));
    }
    let gone: Vec<String> = ch
        .iter()
        .filter(|(_, v)| matches!(v, Py::None))
        .map(|(k, _)| k.to_str())
        .collect();
    let mut given = Dict::new();
    for (k, v) in ch.iter() {
        if !matches!(v, Py::None) {
            given.insert(k.clone(), v.clone());
        }
    }
    let cleaned = clean_description(&given)?;
    let mut new = cur;
    for (k, v) in cleaned.iter() {
        new.insert(k.clone(), v.clone());
    }
    for k in gone {
        new.remove_str(&k);
    }
    let access = access.filter(Py::truthy);
    let mut args = vec![s(db::dumps_u(&Py::Dict(new)))];
    let sets_access = access.is_some();
    args.extend(access);
    args.push(int(media_id));
    db::exec(
        st,
        &format!(
            "UPDATE media SET descriptive = ?, extra_at = NULL{} WHERE id = ?",
            if sets_access { ", access = ?" } else { "" }
        ),
        &args,
    )?;
    db::commit(st)?;
    description(st, media_id)
}

/// `str` of a stored part, for the searchable words (None gives nothing).
fn part_text(v: Option<&Py>) -> String {
    match v {
        None | Some(Py::None) => String::new(),
        Some(x) => x.to_str(),
    }
}

/// The searchable words of a description.
pub fn description_text(d: &Py) -> String {
    let list = |k: &str| match crate::py::get(d, k) {
        Some(Py::List(l)) => l.clone(),
        _ => Vec::new(),
    };
    let mut parts: Vec<String> = Vec::new();
    for k in ["label", "summary"] {
        if let Some(Py::Dict(m)) = crate::py::get(d, k) {
            parts.extend(m.iter().map(|(_, v)| part_text(Some(v))));
        }
    }
    for p in list("people") {
        parts.push(part_text(crate::py::get(&p, "name")));
    }
    parts.extend(list("subjects").iter().map(|x| part_text(Some(x))));
    parts.extend(list("identifiers").iter().map(|x| part_text(Some(x))));
    for x in list("related") {
        if let Some(l) = crate::py::get(&x, "label").filter(|l| l.truthy()) {
            parts.push(l.to_str());
        }
    }
    for x in list("pairs") {
        parts.push(format!(
            "{} {}",
            crate::py::get_or_none(&x, "label").to_str(),
            crate::py::get_or_none(&x, "value").to_str()
        ));
    }
    for x in list("dcterms") {
        parts.push(part_text(crate::py::get(&x, "value")));
    }
    let rs = crate::py::get(d, "requiredStatement")
        .cloned()
        .unwrap_or(Py::None);
    parts.push(str_or_empty(crate::py::get_or_none(&rs, "value")));
    let pv = crate::py::get(d, "provider").cloned().unwrap_or(Py::None);
    parts.push(str_or_empty(crate::py::get_or_none(&pv, "label")));
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapters_from_markdown() {
        let md = "Intro\n- **[00:01:05] Getting started** - the plan\n2) [12:30] Later on\n* (1:02:03.5) **Late** — x";
        let got = parse_chapters(md);
        assert_eq!(got.len(), 3);
        assert_eq!(crate::py::get_or_none(&got[0], "t"), &Py::Float(65.0));
        assert_eq!(
            crate::py::get_or_none(&got[0], "title"),
            &s("Getting started")
        );
        assert_eq!(crate::py::get_or_none(&got[0], "text"), &s("the plan"));
        assert_eq!(crate::py::get_or_none(&got[1], "title"), &s("Later on"));
        assert_eq!(crate::py::get_or_none(&got[2], "t"), &Py::Float(3723.0));
    }

    #[test]
    fn descriptions_checked() {
        let mut d = Dict::new();
        set(&mut d, "label", s(" Hello "));
        set(
            &mut d,
            "requiredStatement",
            dict([("label", s("  ")), ("value", s(" x "))]),
        );
        set(&mut d, "open", dict([("media", Py::None)]));
        let out = clean_description(&d).unwrap();
        assert_eq!(at(&out, "label"), &dict([("none", s("Hello"))]));
        assert_eq!(
            at(&out, "requiredStatement"),
            &dict([("label", s("")), ("value", s("x"))])
        );
        assert_eq!(
            at(&out, "open"),
            &dict([
                ("media", Py::Bool(false)),
                ("text", Py::Bool(true)),
                ("index", Py::Bool(true))
            ])
        );
        let mut bad = Dict::new();
        set(&mut bad, "languages", s("en"));
        let e = clean_description(&bad).unwrap_err();
        assert_eq!(
            e.message,
            "languages: e, n aren't language codes (en, ur, ur-Latn)"
        );
        let mut bad = Dict::new();
        set(&mut bad, "people", Py::List(vec![s("x")]));
        assert_eq!(clean_description(&bad).unwrap_err().kind, "AttributeError");
    }
}
