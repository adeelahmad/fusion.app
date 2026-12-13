//! pytts/people.py: everything about one voice across the archive: where they speak, how much and
//! with whom, and the tone of what they say (VADER on English, a Roman Urdu word list otherwise,
//! kept in line_scores and worked out again when a line changes).

use std::collections::HashMap;
use std::sync::LazyLock;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py, str_repr};
use sha1::{Digest, Sha1};

use crate::db::{self, at, i, set};
use crate::py::{dict, int, s, str_or_empty};

static UR_LEXICON: LazyLock<HashMap<&'static str, f64>> = LazyLock::new(|| {
    HashMap::from([
        ("khush", 2.0),
        ("khushi", 2.0),
        ("shukriya", 1.5),
        ("shukria", 1.5),
        ("shukar", 1.5),
        ("alhamdulillah", 1.5),
        ("mubarak", 2.0),
        ("mubarakbaad", 2.0),
        ("pyar", 2.0),
        ("pyaar", 2.0),
        ("pyara", 2.0),
        ("pyari", 2.0),
        ("khoobsurat", 2.0),
        ("khubsurat", 2.0),
        ("behtareen", 2.5),
        ("behtar", 1.0),
        ("zabardast", 2.5),
        ("kamaal", 2.5),
        ("kamal", 2.0),
        ("umda", 2.0),
        ("shandar", 2.5),
        ("shaandaar", 2.5),
        ("maza", 1.5),
        ("mazaa", 1.5),
        ("mazay", 1.5),
        ("sukoon", 2.0),
        ("aaram", 1.0),
        ("barkat", 1.5),
        ("waah", 2.0),
        ("wah", 1.5),
        ("badhiya", 2.0),
        ("badiya", 2.0),
        ("acha", 0.6),
        ("accha", 0.6),
        ("achha", 0.6),
        ("achi", 0.8),
        ("achay", 0.8),
        ("theek", 0.3),
        ("thik", 0.3),
        ("bilkul", 0.4),
        ("jeet", 1.5),
        ("kamyab", 2.0),
        ("kamiyab", 2.0),
        ("dua", 1.0),
        ("duaen", 1.0),
        ("fikr", -1.0),
        ("khair", 0.8),
        ("haseen", 2.0),
        ("dost", 0.8),
        ("mohabbat", 2.0),
        ("izzat", 1.5),
        ("tareef", 1.5),
        ("inaam", 1.5),
        ("tohfa", 1.5),
        ("jashn", 2.0),
        ("shaadi", 0.5),
        ("bura", -2.0),
        ("buri", -2.0),
        ("buray", -2.0),
        ("ghalat", -1.5),
        ("galat", -1.5),
        ("pareshan", -2.0),
        ("pareshani", -2.0),
        ("masla", -1.5),
        ("masail", -1.5),
        ("takleef", -2.0),
        ("dukh", -2.5),
        ("gham", -2.5),
        ("udaas", -2.0),
        ("udas", -2.0),
        ("ghussa", -2.5),
        ("gussa", -2.5),
        ("naraz", -2.0),
        ("naraaz", -2.0),
        ("bekaar", -2.0),
        ("bekar", -2.0),
        ("bakwas", -2.5),
        ("mushkil", -1.5),
        ("darr", -2.0),
        ("dar", -0.5),
        ("khatra", -2.0),
        ("khatarnak", -2.5),
        ("beemar", -2.0),
        ("bimar", -2.0),
        ("beemari", -2.0),
        ("bimari", -2.0),
        ("nuqsan", -2.0),
        ("nuksan", -2.0),
        ("afsos", -2.0),
        ("thakan", -1.0),
        ("thaka", -1.0),
        ("mehenga", -1.0),
        ("mehnga", -1.0),
        ("kharab", -2.0),
        ("ganda", -2.0),
        ("gandi", -2.0),
        ("jhagra", -2.5),
        ("jhagda", -2.5),
        ("larai", -2.5),
        ("ladai", -2.5),
        ("tension", -1.5),
        ("rona", -2.0),
        ("ro", -1.0),
        ("sharam", -1.5),
        ("sharmindagi", -2.0),
        ("maut", -3.0),
        ("intiqal", -2.5),
        ("haadsa", -3.0),
        ("hadsa", -3.0),
        ("chot", -2.0),
        ("dard", -2.0),
        ("kamzor", -1.0),
        ("nafrat", -3.0),
        ("jhoot", -2.0),
        ("dhoka", -2.5),
        ("chori", -2.5),
        ("qarz", -1.0),
        ("karz", -1.0),
    ])
});

static EN_LEXICON: LazyLock<HashMap<&'static str, f64>> =
    LazyLock::new(|| EN_FALLBACK.into_iter().collect());

const NEGATORS: [&str; 9] = [
    "nahi", "nahin", "nai", "na", "mat", "not", "no", "never", "nhi",
];

const EN_FALLBACK: [(&str, f64); 31] = [
    ("good", 1.9),
    ("great", 3.1),
    ("love", 3.2),
    ("happy", 2.7),
    ("thanks", 1.9),
    ("thank", 1.5),
    ("nice", 1.8),
    ("beautiful", 2.9),
    ("excellent", 2.7),
    ("wonderful", 2.7),
    ("glad", 2.0),
    ("congratulations", 2.9),
    ("fine", 0.8),
    ("bad", -2.5),
    ("sad", -2.1),
    ("angry", -2.3),
    ("problem", -1.7),
    ("problems", -1.7),
    ("worried", -1.9),
    ("sorry", -0.3),
    ("terrible", -2.1),
    ("hate", -2.7),
    ("sick", -1.9),
    ("pain", -2.3),
    ("expensive", -1.0),
    ("late", -0.8),
    ("wrong", -2.1),
    ("difficult", -1.5),
    ("afraid", -2.0),
    ("upset", -1.6),
    ("worse", -2.1),
];

fn lexicon(text: &str, lex: &HashMap<&'static str, f64>) -> Option<f64> {
    let toks: Vec<String> = pycompat::re!(r"[^\W\d_]+(?:['’][^\W\d_]+)?")
        .find_iter(text)
        .iter()
        .map(|m| crate::words::norm(m.as_str()))
        .collect();
    let (mut total, mut hits) = (0.0f64, 0usize);
    for (k, t) in toks.iter().enumerate() {
        let Some(&base) = lex.get(t.as_str()) else {
            continue;
        };
        let mut v = base;
        let after = &toks[k + 1..(k + 3).min(toks.len())];
        let before = &toks[k.saturating_sub(2)..k];
        if after
            .iter()
            .chain(before)
            .any(|w| NEGATORS.contains(&w.as_str()))
        {
            v *= -0.75;
        }
        total += v;
        hits += 1;
    }
    if hits == 0 {
        return None;
    }
    Some(total / (total * total + 15.0).sqrt())
}

/// (-1..1, how): English through VADER, Roman Urdu through its word list.
pub fn score(text: &str, translation: Option<&str>, language: Option<&str>) -> (f64, &'static str) {
    let translation = translation.filter(|t| !t.is_empty());
    let ur_text = lexicon(text, &UR_LEXICON);
    let english = if language.unwrap_or("").starts_with("en")
        || (translation.is_none() && !ur_text.is_some_and(|x| x != 0.0))
    {
        text.to_string()
    } else {
        translation.unwrap_or("").to_string()
    };
    if !english.is_empty() {
        let sc = crate::vader::polarity_scores(&english).compound;
        if sc != 0.0 || translation.is_none() {
            return (pycompat::round_float(sc, 3), "vader");
        }
    }
    if let Some(ur) = ur_text {
        return (pycompat::round_float(ur, 3), "lexicon");
    }
    let base = if english.is_empty() { text } else { &english };
    match lexicon(base, &EN_LEXICON) {
        Some(en) => (pycompat::round_float(en, 3), "lexicon"),
        None => (0.0, "neutral"),
    }
}

fn voice(st: &Store, name: &str) -> Result<Dict> {
    db::one(
        st,
        "SELECT id, name, COALESCE(auto, 0) AS auto, created, updated FROM voices WHERE name = ? COLLATE NOCASE",
        &[s(name)],
    )?
    .ok_or_else(|| db::lookup_error(format!("no voice called {}", str_repr(name))))
}

/// Their lines (music left out: it has its own page).
fn lines_of() -> String {
    format!(
        "FROM segments s JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
         JOIN media m ON m.id = s.media_id WHERE sp.voice_id = ? AND s.text != '' AND s.media_id NOT IN {}",
        fusion_catalogue::MUSIC
    )
}

fn dicts(rows: Vec<Dict>) -> Py {
    Py::List(rows.into_iter().map(Py::Dict).collect())
}

pub fn profile(st: &Store, name: &str) -> Result<Py> {
    let v = voice(st, name)?;
    let vid = at(&v, "id").clone();
    let head = db::rows(
        st,
        &format!(
            "SELECT COUNT(DISTINCT sp.media_id), COALESCE(SUM(sp.seconds), 0), MIN(m.dated), MAX(m.dated) FROM speakers sp \
             JOIN media m ON m.id = sp.media_id WHERE sp.voice_id = ? AND sp.media_id NOT IN {}",
            fusion_catalogue::MUSIC
        ),
        std::slice::from_ref(&vid),
    )?
    .into_iter()
    .next()
    .unwrap_or_default();
    let col = |k: usize| head.get(k).cloned().unwrap_or(Py::None);
    let n_lines = db::scalar(
        st,
        &format!("SELECT COUNT(*) {}", lines_of()),
        std::slice::from_ref(&vid),
    )?;
    let together = db::all(
        st,
        "SELECT v2.name, COALESCE(v2.auto, 0) AS auto, COUNT(DISTINCT sp2.media_id) AS recordings, \
         ROUND(SUM(sp2.seconds) / 60.0, 1) AS minutes FROM speakers sp JOIN speakers sp2 ON sp2.media_id = sp.media_id \
         AND sp2.id != sp.id JOIN voices v2 ON v2.id = sp2.voice_id WHERE sp.voice_id = ? AND v2.id != ? \
         AND sp.media_id NOT IN (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music') \
         GROUP BY v2.id ORDER BY recordings DESC, minutes DESC LIMIT 12",
        &[vid.clone(), vid.clone()],
    )?;
    let by_month = db::all(
        st,
        "SELECT strftime('%Y-%m', m.dated, 'unixepoch', 'localtime') AS month, COUNT(DISTINCT sp.media_id) AS recordings, \
         ROUND(SUM(sp.seconds) / 60.0, 1) AS minutes FROM speakers sp JOIN media m ON m.id = sp.media_id \
         WHERE sp.voice_id = ? AND m.dated IS NOT NULL AND sp.media_id NOT IN \
         (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music') GROUP BY 1 ORDER BY 1",
        std::slice::from_ref(&vid),
    )?;
    let recordings = db::all(
        st,
        "SELECT m.id, m.name, m.dated, m.duration, sp.seconds, sp.turns, sp.label, \
         (SELECT COUNT(*) FROM segments s WHERE s.media_id = m.id AND s.speaker = sp.label) AS lines \
         FROM speakers sp JOIN media m ON m.id = sp.media_id WHERE sp.voice_id = ? AND sp.media_id NOT IN \
         (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music') ORDER BY m.dated DESC LIMIT 200",
        std::slice::from_ref(&vid),
    )?;
    let share = db::all(
        st,
        "SELECT sp.media_id, sp.seconds, (SELECT SUM(x.seconds) FROM speakers x WHERE x.media_id = sp.media_id) AS total \
         FROM speakers sp WHERE sp.voice_id = ? AND sp.media_id NOT IN \
         (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music')",
        std::slice::from_ref(&vid),
    )?;
    let talk_share = if share.is_empty() {
        int(0)
    } else {
        let num = |r: &Dict, k: &str| {
            let x = at(r, k);
            if x.truthy() {
                crate::py::number(x).unwrap_or(0.0)
            } else {
                0.0
            }
        };
        let mine: f64 = share.iter().fold(0.0, |a, r| a + num(r, "seconds"));
        let all: f64 = share.iter().fold(0.0, |a, r| a + num(r, "total"));
        let denom = if all > 1e-9 { all } else { 1e-9 };
        Py::Float(pycompat::round_float(100.0 * mine / denom, 1))
    };
    let notes = db::all(
        st,
        "SELECT id, title, created, model FROM ai_docs WHERE voice = ? ORDER BY created DESC",
        &[at(&v, "name").clone()],
    )?;
    Ok(dict([
        ("voice", Py::Dict(v)),
        (
            "stats",
            dict([
                ("recordings", col(0)),
                ("seconds", col(1)),
                ("lines", n_lines),
                ("first", col(2)),
                ("last", col(3)),
                ("talk_share", talk_share),
            ]),
        ),
        ("together", dicts(together)),
        ("by_month", dicts(by_month)),
        ("recordings", dicts(recordings)),
        ("notes", dicts(notes)),
    ]))
}

/// Where they speak, newest recordings first: their lines with times (all that match `q`, else
/// the first few).
pub fn feed(
    st: &Store,
    name: &str,
    page: i64,
    per_page: i64,
    lines_each: i64,
    q: &str,
) -> Result<Py> {
    let v = voice(st, name)?;
    let vid = at(&v, "id").clone();
    let total = db::scalar(
        st,
        "SELECT COUNT(DISTINCT sp.media_id) FROM speakers sp WHERE sp.voice_id = ? AND sp.media_id NOT IN \
         (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music')",
        std::slice::from_ref(&vid),
    )?;
    let mut recs = db::all(
        st,
        "SELECT m.id, m.name, m.dated, m.duration, sp.label, sp.seconds FROM speakers sp JOIN media m ON m.id = sp.media_id \
         WHERE sp.voice_id = ? AND sp.media_id NOT IN (SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music') \
         ORDER BY m.dated DESC, m.id DESC LIMIT ? OFFSET ?",
        &[
            vid,
            int(per_page),
            int((page.max(1) - 1).saturating_mul(per_page)),
        ],
    )?;
    let q = pycompat::strip(q);
    for r in recs.iter_mut() {
        let mut args = vec![at(r, "id").clone(), at(r, "label").clone()];
        let extra = if q.is_empty() {
            ""
        } else {
            args.push(s(q));
            " AND instr(lower(s.text), lower(?)) > 0"
        };
        let mut with_limit = args.clone();
        with_limit.push(int(lines_each));
        let lines = db::all(
            st,
            &format!(
                "SELECT s.idx, s.t0, s.t1, s.text, s.translation FROM segments s WHERE s.media_id = ? AND s.speaker = ? \
                 AND s.text != ''{extra} ORDER BY s.idx LIMIT ?"
            ),
            &with_limit,
        )?;
        let count = db::scalar(
            st,
            &format!(
                "SELECT COUNT(*) FROM segments s WHERE s.media_id = ? AND s.speaker = ? AND s.text != ''{extra}"
            ),
            &args,
        )?;
        set(r, "lines", dicts(lines));
        set(r, "count", count);
    }
    Ok(dict([
        ("total", total),
        ("page", int(page)),
        ("per_page", int(per_page)),
        ("recordings", dicts(recs)),
    ]))
}

fn mean3(xs: &[f64]) -> f64 {
    let mut t = 0.0;
    for x in xs {
        t += x;
    }
    pycompat::round_float(t / xs.len() as f64, 3)
}

/// Tone of their lines: per month and per recording, and their most positive / negative lines.
pub fn sentiment(st: &Store, name: &str, limit_lines: i64) -> Result<Py> {
    let v = voice(st, name)?;
    let sql = format!(
        "SELECT s.media_id, s.idx, s.t0, s.text, s.translation, s.language, m.name, m.dated, ls.sentiment, ls.digest, \
         ls.method {} ORDER BY m.dated, s.idx LIMIT ?",
        lines_of().replacen(
            "WHERE",
            "LEFT JOIN line_scores ls ON ls.media_id = s.media_id AND ls.idx = s.idx WHERE",
            1
        )
    );
    let mut rows = db::all(st, &sql, &[at(&v, "id").clone(), int(limit_lines)])?;
    let mut fresh: Vec<Vec<Py>> = Vec::new();
    for r in rows.iter_mut() {
        let text = at(r, "text").to_str();
        let tr = str_or_empty(at(r, "translation"));
        let digest = format!("{:x}", Sha1::digest(format!("{text}|{tr}").as_bytes()));
        let digest = &digest[..16];
        if matches!(at(r, "sentiment"), Py::None) || *at(r, "digest") != s(digest) {
            let tr_opt = match at(r, "translation") {
                Py::None => None,
                t => Some(t.to_str()),
            };
            let lang = match at(r, "language") {
                Py::None => None,
                l => Some(l.to_str()),
            };
            let (sc, how) = score(&text, tr_opt.as_deref(), lang.as_deref());
            set(r, "sentiment", Py::Float(sc));
            set(r, "method", s(how));
            fresh.push(vec![
                at(r, "media_id").clone(),
                at(r, "idx").clone(),
                Py::Float(sc),
                s(how),
                s(digest),
            ]);
        }
    }
    if !fresh.is_empty() {
        db::many(
            st,
            "INSERT INTO line_scores(media_id, idx, sentiment, method, digest) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(media_id, idx) DO UPDATE SET sentiment = excluded.sentiment, method = excluded.method, \
             digest = excluded.digest",
            &fresh,
        )?;
        db::commit(st)?;
    }
    let sv = |r: &Dict| crate::py::number(at(r, "sentiment")).unwrap_or(0.0);
    let mut months: Vec<(String, Vec<f64>)> = Vec::new();
    let mut recs: Vec<(Py, Dict, Vec<f64>)> = Vec::new();
    for r in &rows {
        if at(r, "dated").truthy() {
            let t = crate::py::number(at(r, "dated")).unwrap_or(0.0);
            let m = pycompat::datetime::local_strftime("%Y-%m", t);
            match months.iter_mut().find(|(k, _)| *k == m) {
                Some(slot) => slot.1.push(sv(r)),
                None => months.push((m, vec![sv(r)])),
            }
        }
        let mid = at(r, "media_id").clone();
        match recs.iter_mut().find(|(k, _, _)| *k == mid) {
            Some(slot) => slot.2.push(sv(r)),
            None => {
                let mut head = Dict::new();
                set(&mut head, "id", mid.clone());
                set(&mut head, "name", at(r, "name").clone());
                set(&mut head, "dated", at(r, "dated").clone());
                recs.push((mid, head, vec![sv(r)]));
            }
        }
    }
    let scored: Vec<&Dict> = rows
        .iter()
        .filter(|r| *at(r, "method") != s("neutral"))
        .collect();
    let mut methods = Dict::new();
    for r in &rows {
        let k = at(r, "method").clone();
        let n = methods.get(&k).and_then(i).unwrap_or(0);
        methods.insert(k, int(n + 1));
    }
    let line = |r: &Dict| {
        let mut d = Dict::new();
        for k in [
            "media_id",
            "name",
            "idx",
            "t0",
            "text",
            "translation",
            "sentiment",
        ] {
            set(&mut d, k, at(r, k).clone());
        }
        Py::Dict(d)
    };
    let average = if scored.is_empty() {
        0.0
    } else {
        mean3(&scored.iter().map(|r| sv(r)).collect::<Vec<_>>())
    };
    months.sort_by(|a, b| a.0.cmp(&b.0));
    let by_month: Vec<Py> = months
        .iter()
        .map(|(k, xs)| {
            dict([
                ("month", s(k.clone())),
                ("average", Py::Float(mean3(xs))),
                ("lines", int(xs.len() as i64)),
                (
                    "positive",
                    int(xs.iter().filter(|x| **x >= 0.05).count() as i64),
                ),
                (
                    "negative",
                    int(xs.iter().filter(|x| **x <= -0.05).count() as i64),
                ),
            ])
        })
        .collect();
    let mut by_rec: Vec<(f64, Py)> = recs
        .iter()
        .map(|(_, head, xs)| {
            let dated = at(head, "dated");
            let key = if dated.truthy() {
                crate::py::number(dated).unwrap_or(0.0)
            } else {
                0.0
            };
            let mut d = head.clone();
            set(&mut d, "lines", int(xs.len() as i64));
            set(&mut d, "average", Py::Float(mean3(xs)));
            (-key, Py::Dict(d))
        })
        .collect();
    by_rec.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let by_recording: Vec<Py> = by_rec.into_iter().take(60).map(|(_, d)| d).collect();
    let mut pos: Vec<&Dict> = scored.clone();
    pos.sort_by(|a, b| {
        sv(b)
            .partial_cmp(&sv(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let most_positive: Vec<Py> = pos
        .iter()
        .take(8)
        .filter(|r| sv(r) > 0.0)
        .map(|r| line(r))
        .collect();
    let mut neg: Vec<&Dict> = scored.clone();
    neg.sort_by(|a, b| {
        sv(a)
            .partial_cmp(&sv(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let most_negative: Vec<Py> = neg
        .iter()
        .take(8)
        .filter(|r| sv(r) < 0.0)
        .map(|r| line(r))
        .collect();
    Ok(dict([
        ("lines", int(rows.len() as i64)),
        ("scored", int(scored.len() as i64)),
        ("methods", Py::Dict(methods)),
        ("vader", Py::Bool(true)),
        ("average", Py::Float(average)),
        ("by_month", Py::List(by_month)),
        ("by_recording", Py::List(by_recording)),
        ("most_positive", Py::List(most_positive)),
        ("most_negative", Py::List(most_negative)),
    ]))
}

/// Their lines as '[#id @ hh:mm:ss] text', oldest first, for an AI profile.
pub fn lines_for_ai(st: &Store, name: &str, limit_chars: usize) -> Result<Vec<String>> {
    let v = voice(st, name)?;
    let mut out = Vec::new();
    let mut size = 0usize;
    for r in db::all(
        st,
        &format!(
            "SELECT s.media_id, s.t0, s.text, m.name, m.dated {} ORDER BY m.dated, s.idx",
            lines_of()
        ),
        &[at(&v, "id").clone()],
    )? {
        let line = format!(
            "[#{} @ {}] {}",
            at(&r, "media_id").to_str(),
            crate::text::hms(crate::py::number(at(&r, "t0")), false),
            at(&r, "text").to_str()
        );
        size += line.chars().count() + 1;
        if size > limit_chars {
            break;
        }
        out.push(line);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_as_the_original() {
        // python3.11: pytts.people.score(...) with vaderSentiment installed
        assert_eq!(
            score("Hina bohat khush hai", None, None),
            (0.459, "lexicon")
        );
        assert_eq!(score("acha nahi hai", None, None), (-0.115, "lexicon"));
        assert_eq!(score("This is great", None, Some("en")), (0.625, "vader"));
        assert_eq!(
            score(
                "launch mubarak ho",
                Some("congratulations on the launch"),
                None
            ),
            (0.599, "vader")
        );
        assert_eq!(
            score("kya haal hai", Some("how are you"), None),
            (0.0, "neutral")
        );
        assert_eq!(
            score("theek hai", Some(""), Some("roman-urdu")),
            (0.077, "lexicon")
        );
    }
}
