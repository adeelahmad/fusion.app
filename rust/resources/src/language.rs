//! Every resource's language (ADR-121): its own (native) language and the languages it has been translated into, as
//! BCP-47 tags (`fusion_reads::lang`).
//!
//! - A resource's language is a canonical fact like its title: the best source wins (the file's own metadata, then
//!   what Fusion found). The `lang.detect` node and [`backfill`] find it from the text Fusion read in it
//!   ([`detect_one`]) and keep it as facts of producer [`PRODUCER`] (source `derived`).
//! - A recording's language is its transcript's (`results.language`, kept as the original app writes it, such as
//!   `english` or `roman-urdu`), said as a tag by [`of_recording`]; a recording with a translation is translated
//!   into English.
//! - [`languages`] counts them all for the filters; [`matches`] is BCP-47's basic filtering (RFC 4647): `ur` takes
//!   `ur` and `ur-Latn`.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db;
use fusion_reads::lang::{self, Detected};
use pycompat::{Dict, Py};

use crate::model::{self, Source};
use crate::schema;

/// The producer of the facts the detector writes. 2: without captions, so what 1 found is looked at again.
pub const PRODUCER: &str = "lang.detect@2";
const PRODUCER_BEFORE: &str = "lang.detect@1";
/// The kinds of a resource's text read for its language, most telling first. Not its caption: those are Fusion's own
/// words, in English, and made an Urdu notice's picture English.
pub const TEXT_KINDS: &str = "'page', 'body', 'subject', 'cell', 'ocr'";

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(n: i64) -> Py {
    Py::Int(n.into())
}

/// Whether a tag falls under a range: the same tag, or one that starts with the range and a hyphen. Case is ignored.
pub fn matches(tag: &str, range: &str) -> bool {
    let (t, r) = (tag.to_ascii_lowercase(), range.to_ascii_lowercase());
    r == "*" || t == r || t.starts_with(&format!("{r}-"))
}

/// A recording's language label (`results.language`) as a tag.
pub fn of_recording(label: &Py) -> Option<String> {
    match label {
        Py::Str(t) => lang::tag(t),
        _ => None,
    }
}

/// The text Fusion read in a resource, at most [`lang::READ_AT_MOST`] characters of it.
pub fn text_of(st: &Store, resource_id: i64) -> Result<String> {
    if !schema::here(st)?.has(2) {
        return Ok(String::new());
    }
    let mut out = String::new();
    for r in db::rows(
        st,
        &format!(
            "SELECT text FROM resource_text WHERE resource_id = ? AND kind IN ({TEXT_KINDS}) \
             ORDER BY COALESCE(page, 0), id"
        ),
        &[int(resource_id)],
    )? {
        if let Some(Py::Str(t)) = r.first() {
            out.push_str(t);
            out.push('\n');
            if out.len() >= lang::READ_AT_MOST * 4 {
                break;
            }
        }
    }
    Ok(out)
}

/// A resource's language found from its text and kept as its facts (none found is kept too, so it isn't read again
/// until its text changes): what was found.
pub fn detect_one(st: &Store, resource_id: i64) -> Result<Option<Detected>> {
    let text = text_of(st, resource_id)?;
    keep(st, resource_id, lang::detect(&text))
}

/// A language found some other way (a node's input text) kept as the resource's facts.
pub fn keep(st: &Store, resource_id: i64, found: Option<Detected>) -> Result<Option<Detected>> {
    let mut data = Dict::new();
    db::set(
        &mut data,
        "language",
        found.as_ref().map_or(Py::None, |d| s(d.tag.clone())),
    );
    db::set(
        &mut data,
        "language_by",
        found.as_ref().map_or(Py::None, |d| s(d.by)),
    );
    db::exec(
        st,
        "DELETE FROM resource_facts WHERE resource_id = ? AND producer = ?",
        &[int(resource_id), s(PRODUCER_BEFORE)],
    )?;
    db::commit(st)?;
    model::write_facts(
        st,
        resource_id,
        Source::Derived,
        PRODUCER,
        &Py::Dict(data),
        found.as_ref().map(|d| d.confidence),
    )?;
    Ok(found)
}

/// Resources with text read in them whose language hasn't been looked for, oldest first.
pub fn stale(st: &Store, limit: i64) -> Result<Vec<i64>> {
    let here = schema::here(st)?;
    if !here.has(2) {
        return Ok(Vec::new());
    }
    Ok(db::rows(
        st,
        &format!(
            "SELECT r.id FROM resources r WHERE EXISTS (SELECT 1 FROM resource_text t WHERE t.resource_id = r.id \
             AND t.kind IN ({TEXT_KINDS})) AND NOT EXISTS (SELECT 1 FROM resource_facts f WHERE f.resource_id = \
             r.id AND f.producer = ?) \
             OR EXISTS (SELECT 1 FROM resource_facts f WHERE f.resource_id = r.id AND f.producer = ?) \
             ORDER BY r.id LIMIT ?"
        ),
        &[s(PRODUCER), s(PRODUCER_BEFORE), int(limit.max(1))],
    )?
    .into_iter()
    .filter_map(|r| r.first().and_then(db::i))
    .collect())
}

/// Stored languages that aren't tags yet (from before ADR-121, or a file's own metadata) made into tags: how many.
pub fn tidy_stored(st: &Store) -> Result<i64> {
    if !schema::here(st)?.present() {
        return Ok(0);
    }
    let mut changed = 0;
    for r in db::rows(
        st,
        "SELECT id, language FROM resources WHERE language IS NOT NULL",
        &[],
    )? {
        let (Some(id), Some(Py::Str(l))) = (r.first().and_then(db::i), r.get(1)) else {
            continue;
        };
        if !lang::is_tag(l) {
            model::recompute(st, id)?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Up to `limit` resources' languages found (and stored labels made into tags): `{checked, found, tidied, left}`.
pub fn backfill(st: &Store, limit: i64) -> Result<Py> {
    // (a catalogue with no resources yet gets none made here)
    let (tidied, ids) = if schema::here(st)?.present() {
        schema::ensure(st)?;
        (tidy_stored(st)?, stale(st, limit)?)
    } else {
        (0, Vec::new())
    };
    let mut found = 0;
    for id in &ids {
        found += i64::from(detect_one(st, *id)?.is_some());
    }
    let left = if ids.len() as i64 >= limit {
        stale(st, i64::MAX)?.len() as i64
    } else {
        0
    };
    let mut out = Dict::new();
    db::set(&mut out, "checked", int(ids.len() as i64));
    db::set(&mut out, "found", int(found));
    db::set(&mut out, "tidied", int(tidied));
    db::set(&mut out, "left", int(left));
    Ok(Py::Dict(out))
}

/// A stored list of translations (JSON) as tags.
pub fn translations_of(v: &Py) -> Vec<String> {
    match v {
        Py::Str(t) => serde_json::from_str::<Vec<String>>(t)
            .unwrap_or_default()
            .iter()
            .filter_map(|x| lang::tag(x))
            .collect(),
        Py::List(l) => l.iter().filter_map(|x| lang::tag(&x.to_str())).collect(),
        _ => Vec::new(),
    }
}

#[derive(Default)]
struct Count {
    resources: i64,
    recordings: i64,
    translated: i64,
}

/// `GET /api/languages`: every language in the catalogue with how many resources and recordings are in it and how
/// many are translated into it, most first; and how many resources' languages aren't known yet.
pub fn languages(st: &Store) -> Result<Py> {
    let here = schema::here(st)?;
    let mut counts: Vec<(String, Count)> = Vec::new();
    fn at<'a>(counts: &'a mut Vec<(String, Count)>, tag: &str) -> &'a mut Count {
        if let Some(i) = counts.iter().position(|(t, _)| t == tag) {
            return &mut counts[i].1;
        }
        counts.push((tag.to_string(), Count::default()));
        let last = counts.len() - 1;
        &mut counts[last].1
    }
    for r in db::rows(
        st,
        "SELECT language, COUNT(*), SUM(CASE WHEN COALESCE(translation, '') != '' THEN 1 ELSE 0 END) \
         FROM results WHERE language IS NOT NULL GROUP BY language",
        &[],
    )? {
        let n = r.get(1).and_then(db::i).unwrap_or(0);
        let translated = r.get(2).and_then(db::i).unwrap_or(0);
        if let Some(t) = r.first().and_then(of_recording) {
            at(&mut counts, &t).recordings += n;
        }
        if translated > 0 {
            at(&mut counts, "en").translated += translated;
        }
    }
    let mut unknown = 0;
    if here.present() {
        for r in db::rows(
            st,
            "SELECT language, COUNT(*) FROM resources WHERE media_id IS NULL AND language IS NOT NULL \
             GROUP BY language",
            &[],
        )? {
            if let Some(Py::Str(l)) = r.first()
                && let Some(t) = lang::tag(l)
            {
                at(&mut counts, &t).resources += r.get(1).and_then(db::i).unwrap_or(0);
            }
        }
        if here.has(schema::LANGUAGE_STEP) {
            for r in db::rows(
                st,
                "SELECT translations FROM resources WHERE translations IS NOT NULL",
                &[],
            )? {
                for t in translations_of(r.first().unwrap_or(&Py::None)) {
                    at(&mut counts, &t).translated += 1;
                }
            }
        }
        if here.has(2) {
            unknown = db::i(&db::scalar(
                st,
                &format!(
                    "SELECT COUNT(*) FROM resources r WHERE r.media_id IS NULL AND r.language IS NULL AND EXISTS \
                     (SELECT 1 FROM resource_text t WHERE t.resource_id = r.id AND t.kind IN ({TEXT_KINDS}))"
                ),
                &[],
            )?)
            .unwrap_or(0);
        }
    }
    counts.sort_by(|a, b| {
        (b.1.resources + b.1.recordings)
            .cmp(&(a.1.resources + a.1.recordings))
            .then(b.1.translated.cmp(&a.1.translated))
            .then(a.0.cmp(&b.0))
    });
    let list = counts
        .into_iter()
        .map(|(t, c)| {
            let mut d = Dict::new();
            db::set(&mut d, "tag", s(t.clone()));
            db::set(&mut d, "name", s(lang::name(&t)));
            db::set(&mut d, "resources", int(c.resources));
            db::set(&mut d, "recordings", int(c.recordings));
            db::set(&mut d, "translated", int(c.translated));
            Py::Dict(d)
        })
        .collect();
    let mut out = Dict::new();
    db::set(&mut out, "languages", Py::List(list));
    db::set(&mut out, "unknown", int(unknown));
    db::set(
        &mut out,
        "stale",
        int(if here.present() {
            stale(st, i64::MAX)?.len() as i64
        } else {
            0
        }),
    );
    Ok(Py::Dict(out))
}

/// The recordings' language labels that fall under a range (the transcripts keep labels, not tags).
pub fn recording_labels(st: &Store, range: &str) -> Result<Vec<String>> {
    Ok(db::rows(
        st,
        "SELECT DISTINCT language FROM results WHERE language IS NOT NULL",
        &[],
    )?
    .into_iter()
    .filter_map(|r| match r.into_iter().next() {
        Some(Py::Str(l)) => lang::tag(&l).filter(|t| matches(t, range)).map(|_| l),
        _ => None,
    })
    .collect())
}
