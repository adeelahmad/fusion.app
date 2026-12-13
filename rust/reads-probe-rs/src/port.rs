//! The Rust port of `rust/tools/reads_probe.py`: the probe's functions over fusion-reads (the port of
//! pytts/text.py, words.py and rules.py). Arguments are checked first as the probe checks them; the
//! clock starts at 1800000000.0 for each rules call and moves a second at each `time.time()`.

#![forbid(unsafe_code)]

use fusion_reads::rules::{self, RuleError};
use fusion_reads::{text as tx, words as w};
use pycompat::{Py, from_json, to_json};
use serde_json::{Value, json};

type R<T> = Result<T, String>;

const START: f64 = 1_800_000_000.0;

fn start() {
    fusion_catalogue::clock::fix(Some(START));
}

fn need(ok: bool, what: &str) -> R<()> {
    if ok {
        Ok(())
    } else {
        Err(format!("ValueError: the probe passes {what}"))
    }
}

fn is_num(v: &Value) -> bool {
    v.is_number()
}

fn to_segs(v: &Value) -> R<Vec<tx::Seg>> {
    let ok = v.as_array().is_some_and(|a| {
        a.iter().all(|s| {
            s.as_array().is_some_and(|x| {
                x.len() == 3
                    && (x[0].is_null() || is_num(&x[0]))
                    && (x[1].is_null() || is_num(&x[1]))
                    && x[2].is_string()
            })
        })
    });
    need(ok, "segments as [start, end, text] lists")?;
    Ok(v.as_array()
        .map(|a| {
            a.iter()
                .map(|s| {
                    (
                        s[0].as_f64(),
                        s[1].as_f64(),
                        s[2].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default())
}

fn strs(v: &Value, what: &str, none: bool) -> R<Vec<Option<String>>> {
    let ok = v
        .as_array()
        .is_some_and(|a| a.iter().all(|x| x.is_string() || (none && x.is_null())));
    need(ok, what)?;
    Ok(v.as_array()
        .map(|a| a.iter().map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default())
}

fn seg_json(s: &[tx::Seg]) -> Value {
    Value::Array(s.iter().map(|(a, b, c)| json!([a, b, c])).collect())
}

fn error(e: &RuleError) -> Value {
    if e.kind == "RuleError" {
        json!({"error": e.kind, "message": e.message, "where": e.where_, "at": e.at})
    } else {
        json!({"error": e.kind, "message": e.message, "where": null, "at": null})
    }
}

fn out(r: Result<Py, RuleError>) -> Value {
    match r {
        Ok(v) => to_json(&v),
        Err(e) => error(&e),
    }
}

/// Port of `clean` (`rust/tools/reads_probe.py:65`).
pub fn clean(segs: serde_json::Value, language: String) -> Result<serde_json::Value, String> {
    let s = to_segs(&segs)?;
    Ok(seg_json(&tx::clean_segments(&s, &language)))
}

/// Port of `collapse` (`rust/tools/reads_probe.py:69`).
pub fn collapse(text: String, keep: i64) -> Result<String, String> {
    need((0..=1000).contains(&keep), "keep as a count")?;
    Ok(tx::collapse_repeats(&text, keep as usize))
}

/// Port of `punctuate` (`rust/tools/reads_probe.py:73`).
pub fn punctuate(text: String, language: String) -> Result<String, String> {
    Ok(tx::punctuate(&text, &language))
}

/// Port of `annotations` (`rust/tools/reads_probe.py:77`).
pub fn annotations(text: String) -> Result<String, String> {
    Ok(tx::strip_annotations(&text))
}

/// Port of `hallucination` (`rust/tools/reads_probe.py:81`).
pub fn hallucination(text: String) -> Result<bool, String> {
    Ok(tx::is_hallucination(&text))
}

/// Port of `key` (`rust/tools/reads_probe.py:85`).
pub fn key(text: String) -> Result<String, String> {
    Ok(tx::normalise_key(&text))
}

/// Port of `probe_language` (`rust/tools/reads_probe.py:89`).
pub fn probe_language(texts: serde_json::Value) -> Result<serde_json::Value, String> {
    let texts: Vec<String> = strs(&texts, "texts as a list of strings", false)?
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect();
    let (label, share, hits) = tx::language_probe(&texts);
    Ok(json!([label, share, hits]))
}

/// Port of `line_language` (`rust/tools/reads_probe.py:93`).
pub fn line_language(text: String) -> Result<serde_json::Value, String> {
    Ok(json!(tx::segment_language(&text)))
}

/// Port of `hms` (`rust/tools/reads_probe.py:97`).
pub fn hms(t: serde_json::Value, ms: bool) -> Result<String, String> {
    need(
        t.is_null() || (is_num(&t) && t.as_f64().is_some_and(|x| x.abs() < 1e12)),
        "a time in seconds or None",
    )?;
    Ok(tx::hms(t.as_f64(), ms))
}

/// Port of `srt` (`rust/tools/reads_probe.py:101`).
pub fn srt(segs: serde_json::Value) -> Result<String, String> {
    Ok(tx::to_srt(&to_segs(&segs)?))
}

/// Port of `parse_srt` (`rust/tools/reads_probe.py:105`).
pub fn parse_srt(text: String) -> Result<serde_json::Value, String> {
    Ok(Value::Array(
        tx::parse_srt(&text)
            .into_iter()
            .map(|(a, b)| json!([a, b]))
            .collect(),
    ))
}

/// Port of `srt_seconds` (`rust/tools/reads_probe.py:109`).
pub fn srt_seconds(timing: String) -> Result<serde_json::Value, String> {
    let (a, b) = tx::srt_seconds(&timing);
    Ok(json!([a, b]))
}

/// Port of `chunks` (`rust/tools/reads_probe.py:113`).
pub fn chunks(line: String) -> Result<serde_json::Value, String> {
    Ok(json!(tx::chunks(&line)))
}

/// Port of `dialog` (`rust/tools/reads_probe.py:117`).
pub fn dialog(
    segs: serde_json::Value,
    speakers: serde_json::Value,
    names: serde_json::Value,
) -> Result<String, String> {
    let speakers = strs(&speakers, "speakers as strings or None", true)?;
    need(
        names.is_null()
            || names
                .as_object()
                .is_some_and(|m| m.values().all(Value::is_string)),
        "names",
    )?;
    let s = to_segs(&segs)?;
    let names: Option<std::collections::HashMap<String, String>> = names.as_object().map(|m| {
        m.iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
            .collect()
    });
    Ok(tx::to_dialog(&s, &speakers, names.as_ref()))
}

/// Port of `transcript_doc` (`rust/tools/reads_probe.py:121`).
pub fn transcript_doc(
    src: String,
    segs: serde_json::Value,
    speakers: serde_json::Value,
    translations: serde_json::Value,
    extra: serde_json::Value,
) -> Result<String, String> {
    let speakers = strs(&speakers, "speakers as strings or None", true)?;
    need(
        translations.is_null()
            || translations
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string)),
        "translations",
    )?;
    need(extra.is_null() || extra.is_object(), "extra as a dict")?;
    let s = to_segs(&segs)?;
    let translations: Option<Vec<String>> = translations.as_array().map(|a| {
        a.iter()
            .map(|x| x.as_str().unwrap_or_default().to_string())
            .collect()
    });
    let extra = match from_json(&extra) {
        Py::Dict(d) => Some(d),
        _ => None,
    };
    let path = fusion_config::path::PurePath::new(&src).to_string();
    Ok(tx::transcript_doc(
        &path,
        &s,
        &speakers,
        translations.as_deref(),
        extra.as_ref(),
    ))
}

/// Port of `tokens` (`rust/tools/reads_probe.py:126`).
pub fn tokens(text: String, min_len: i64) -> Result<serde_json::Value, String> {
    Ok(json!(w::tokens(
        &text,
        min_len.max(0) as usize,
        &w::STOPWORDS
    )))
}

/// Port of `norm` (`rust/tools/reads_probe.py:130`).
pub fn norm(word: String) -> Result<String, String> {
    Ok(w::norm(&word))
}

/// Port of `extra_stopwords` (`rust/tools/reads_probe.py:134`).
pub fn extra_stopwords(setting: String) -> Result<serde_json::Value, String> {
    let mut v: Vec<String> = w::extra_stopwords(&setting).into_iter().collect();
    v.sort();
    Ok(json!(v))
}

/// Port of `svg` (`rust/tools/reads_probe.py:138`).
pub fn svg(
    words: serde_json::Value,
    width: i64,
    height: i64,
    title: String,
) -> Result<String, String> {
    let ok = words.as_array().is_some_and(|a| {
        a.iter().all(|x| {
            x.is_object()
                && x.get("word").is_some_and(Value::is_string)
                && x.get("count").is_some_and(|c| c.is_i64() || c.is_u64())
                && x.get("weight").is_none_or(is_num)
        })
    });
    need(ok, "words as {word, count, weight}")?;
    need(
        (1..=4000).contains(&width) && (1..=4000).contains(&height),
        "a size",
    )?;
    let cloud: Vec<w::Cloud> = words
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| w::Cloud {
                    word: x["word"].as_str().unwrap_or_default().to_string(),
                    count: x["count"].to_string(),
                    weight: x.get("weight").and_then(Value::as_f64).unwrap_or(0.0),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(w::svg(
        &cloud,
        width,
        height,
        &title,
        "Avenir Next, Avenir, Segoe UI, Helvetica, Arial, sans-serif",
    ))
}

/// Port of `rule_parse` (`rust/tools/reads_probe.py:143`).
pub fn rule_parse(text: String) -> Result<serde_json::Value, String> {
    start();
    Ok(out(rules::parse(&text)))
}

/// Port of `rule_text` (`rust/tools/reads_probe.py:150`).
pub fn rule_text(node: serde_json::Value) -> Result<serde_json::Value, String> {
    start();
    Ok(out(rules::check(&from_json(&node))
        .and_then(|n| rules::to_text(&n))
        .map(Py::Str)))
}

/// Port of `rule_normalize` (`rust/tools/reads_probe.py:157`).
pub fn rule_normalize(node: serde_json::Value) -> Result<serde_json::Value, String> {
    start();
    Ok(out(
        rules::check(&from_json(&node)).map(|n| rules::normalize(&n))
    ))
}

/// Port of `rule_compile` (`rust/tools/reads_probe.py:166`).
pub fn rule_compile(
    node: serde_json::Value,
    fts: bool,
    near: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let ok = near.is_null()
        || near.as_object().is_some_and(|m| {
            m.values().all(|v| {
                v.as_array()
                    .is_some_and(|a| a.iter().all(|i| i.is_i64() || i.is_u64()))
            })
        });
    need(ok, "near as word -> ids")?;
    start();
    let near: Option<std::collections::HashMap<String, Vec<i64>>> = near.as_object().map(|m| {
        m.iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_array()
                        .map(|a| a.iter().filter_map(Value::as_i64).collect())
                        .unwrap_or_default(),
                )
            })
            .collect()
    });
    Ok(
        match rules::compile_rule(&from_json(&node), fts, None, near.as_ref()) {
            Ok(c) => json!({
                "sql": c.sql,
                "args": to_json(&Py::List(c.args)),
                "collections": to_json(&Py::List(c.collections)),
            }),
            Err(e) => error(&e),
        },
    )
}

/// Port of `rule_check` (`rust/tools/reads_probe.py:175`).
pub fn rule_check(node: serde_json::Value) -> Result<serde_json::Value, String> {
    start();
    Ok(out(rules::check(&from_json(&node))))
}

/// Port of `rule_hint` (`rust/tools/reads_probe.py:182`).
pub fn rule_hint(node: serde_json::Value, fts: bool) -> Result<serde_json::Value, String> {
    start();
    Ok(match rules::line_hint(&from_json(&node), fts) {
        Ok(None) => Value::Null,
        Ok(Some(c)) => json!({"sql": c.sql, "args": to_json(&Py::List(c.args))}),
        Err(e) => error(&e),
    })
}

/// Port of `rule_field` (`rust/tools/reads_probe.py:191`).
pub fn rule_field(name: serde_json::Value) -> Result<serde_json::Value, String> {
    Ok(match rules::get_field(&from_json(&name)) {
        Ok(f) => json!({
            "name": f.name, "label": f.label, "type": f.typ, "sql": f.sql, "group": f.group,
            "help": f.help, "line": f.line, "fts": f.fts, "many": f.many, "values": f.values,
            "unit": f.unit,
        }),
        Err(e) => error(&e),
    })
}

/// Port of `rule_fields` (`rust/tools/reads_probe.py:200`).
pub fn rule_fields() -> Result<serde_json::Value, String> {
    Ok(to_json(&rules::describe_fields(None)))
}

/// Port of `rule_terms` (`rust/tools/reads_probe.py:204`).
pub fn rule_terms(v: serde_json::Value) -> Result<serde_json::Value, String> {
    Ok(match rules::terms(&from_json(&v)) {
        Ok(ts) => Value::Array(ts.into_iter().map(|(a, b)| json!([a, b])).collect()),
        Err(e) => error(&e),
    })
}

/// Port of `rule_unknown` (`rust/tools/reads_probe.py:212`).
pub fn rule_unknown(
    node: serde_json::Value,
    known: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let known: Vec<String> = strs(&known, "known as strings", false)?
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect();
    let (n, missing) = rules::replace_unknown_fields(&from_json(&node), &known);
    Ok(json!([to_json(&n), missing]))
}

/// Port of `rule_custom` (`rust/tools/reads_probe.py:216`).
pub fn rule_custom(node: serde_json::Value) -> Result<serde_json::Value, String> {
    Ok(json!(rules::custom_fields_in(&from_json(&node))))
}

/// Port of `rule_positive` (`rust/tools/reads_probe.py:220`).
pub fn rule_positive(node: serde_json::Value) -> Result<serde_json::Value, String> {
    Ok(json!(rules::positive_words(&from_json(&node))))
}

/// Port of `search_parse` (`rust/tools/reads_probe.py:224`).
pub fn search_parse(q: String) -> Result<serde_json::Value, String> {
    let (n, pos) = rules::parse_search(&q);
    Ok(json!([to_json(&n), pos]))
}

/// Port of `search_plain` (`rust/tools/reads_probe.py:228`).
pub fn search_plain(q: String) -> Result<String, String> {
    Ok(rules::plain_words(&q))
}

/// Port of `search_operators` (`rust/tools/reads_probe.py:232`).
pub fn search_operators(q: String) -> Result<bool, String> {
    Ok(rules::has_operators(&q))
}

/// Port of `search_boolean` (`rust/tools/reads_probe.py:236`).
pub fn search_boolean(q: String) -> Result<bool, String> {
    Ok(rules::is_boolean(&q))
}

/// Port of `search_fts` (`rust/tools/reads_probe.py:240`).
pub fn search_fts(words: serde_json::Value) -> Result<String, String> {
    let words: Vec<String> = strs(&words, "words as strings", false)?
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect();
    Ok(rules::search_fts(&words))
}

/// Port of `search_rule` (`rust/tools/reads_probe.py:244`).
pub fn search_rule(
    q: String,
    filters: serde_json::Value,
    date_from: String,
    date_to: String,
    min_minutes: serde_json::Value,
    max_minutes: serde_json::Value,
) -> Result<serde_json::Value, String> {
    need(
        filters.is_null()
            || filters
                .as_object()
                .is_some_and(|m| m.values().all(Value::is_array)),
        "filters as name -> values",
    )?;
    need(
        (min_minutes.is_null() || is_num(&min_minutes))
            && (max_minutes.is_null() || is_num(&max_minutes)),
        "minutes",
    )?;
    start();
    let filters: Vec<(String, Vec<Py>)> = filters
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        v.as_array()
                            .map(|a| a.iter().map(from_json).collect())
                            .unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let ask = rules::SearchAsk {
        q: &q,
        filters,
        date_from: &date_from,
        date_to: &date_to,
        min_minutes: min_minutes.as_f64(),
        max_minutes: max_minutes.as_f64(),
    };
    let (n, skipped) = rules::from_search(&ask);
    Ok(json!([to_json(&n), skipped]))
}

/// Port of `when` (`rust/tools/reads_probe.py:248`).
pub fn when(text: String) -> Result<serde_json::Value, String> {
    start();
    let now = fusion_catalogue::clock::time();
    Ok(
        match fusion_config::filters::parse_when(&Py::Str(text), now) {
            Ok(x) => json!(x),
            Err(e) => json!({"error": e.kind, "message": e.message, "where": null, "at": null}),
        },
    )
}
