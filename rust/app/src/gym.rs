//! A dataset packaged for someone else to train or test on, on the owner's terms (ADR-173): a "training gym".
//!
//! From a finished version only. Before anything is written, [`look`] says what stands in the way:
//!
//! - passwords and keys, contact details and account numbers still in the examples;
//! - the people in them: named in the words, or whose recordings and pictures the examples were made from. Each one's
//!   yes is noted with how it was given. The examples of anyone who hasn't said yes stop the package, or are left out;
//! - examples made from web pages and email, which someone else wrote: the owner has to say they may pass them on.
//!
//! The package is a zip in the same folder as the Share page's: `README.md` (what it is, how it was made, what was
//! checked), `TERMS.txt`, `data/*.jsonl`, held-out `tasks/tasks.jsonl` with their `answers.jsonl` and a small
//! `grade.py`, the examples' pictures, and `manifest.json` with every file's SHA-256. It never holds the names of the
//! people who said yes, or where on this computer an example came from. Who said yes, and how, stays beside the dataset
//! (`gym-consent.json`), for the day someone asks. Nothing is sent and nothing is sold from here.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::Path;

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use fusion_catalogue::Store;
use fusion_datasets::mask::{Names, PiiType, name_words};
use fusion_datasets::store::{self, Dataset, Version};
use fusion_datasets::{evalset, export};
use fusion_reads::db;
use fusion_steps::finder::files as finder;
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::added;
use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;
use crate::share::{counted, covered, place};

pub const ROUTES: [&str; 2] = [
    "POST /api/datasets/{id}/versions/{v}/gym/look",
    "POST /api/datasets/{id}/versions/{v}/gym",
];

/// What was agreed with one person.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Said {
    yes: bool,
    /// How they said it: an email, a signed form, in person on a day.
    how: String,
}

/// What the owner allows.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Terms {
    /// Who it's for; empty: whoever the owner gives it to.
    to: String,
    /// `train`, `test` or `both`.
    use_for: String,
    /// May be passed on to others.
    pass_on: bool,
    /// Has to say where it came from.
    credit: bool,
    /// The last day it may be used, as the owner writes it.
    until: String,
    /// Anything else, in the owner's words (a price, a contact).
    more: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Wish {
    consent: BTreeMap<String, Said>,
    /// Leave out the examples of people who haven't said yes, rather than stop.
    leave_out: bool,
    /// The owner looked at the contact details found, and they may stay (a made-up number, a shop's address).
    details_ok: bool,
    /// The owner may pass on what others wrote.
    rights: bool,
    terms: Terms,
    /// How many tasks to hold out.
    tasks: Option<usize>,
}

/// One kept example, with who is in it.
struct Row {
    value: Value,
    people: BTreeSet<String>,
    from: BTreeSet<String>,
}

fn text(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Every word an example holds.
fn all_text(v: &Value) -> String {
    format!(
        "{}\n{}\n{}",
        text(v, "input"),
        text(v, "output"),
        text(v, "data")
    )
}

/// Someone heard or seen, by name. A voice nobody has named still belongs to someone who can say no.
fn person(name: &str) -> String {
    let n = name.trim();
    if n.is_empty() {
        "Someone not named yet".into()
    } else if n
        .strip_prefix("Unknown ")
        .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()))
    {
        format!("Someone not named yet ({n})")
    } else {
        n.to_string()
    }
}

/// Everyone the owner knows and everyone in the graph, to look for in words: by whole name, by other names, and by a
/// known person's first name. A name several people have stands for all of them.
fn known(st: &Store) -> Result<(Names, HashMap<String, BTreeSet<String>>), String> {
    let mut names = Names::new();
    let mut called: HashMap<String, BTreeSet<String>> = HashMap::new();
    for r in db::all(
        st,
        "SELECT name AS written, name AS name, 1 AS voice FROM voices WHERE name IS NOT NULL \
         UNION SELECT name, name, 0 FROM kg_entities WHERE type = 'Person' \
         UNION SELECT a.alias, e.name, 0 FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id WHERE e.type = 'Person'",
        &[],
    )
    .map_err(|e| e.message)?
    {
        let written = db::at(&r, "written").to_str().to_string();
        let name = db::at(&r, "name").to_str().to_string();
        if person(&name) != name {
            continue;
        }
        let first = written
            .split_whitespace()
            .next()
            .filter(|_| db::i(db::at(&r, "voice")) == Some(1));
        for w in std::iter::once(written.as_str()).chain(first) {
            names.add(w, PiiType::Person, &name, "people");
            called
                .entry(name_words(w))
                .or_default()
                .insert(name.clone());
        }
    }
    Ok((names, called))
}

/// The version's examples, the people behind each, and the kinds of file they were made from.
fn rows(st: &Store, v: &Version) -> Result<Vec<Row>, String> {
    let why = |e: fusion_config::PyError| e.message;
    let kept = store::kept_rows(st, v.id).map_err(why)?;
    let tables = finder::tables(st).map_err(why)?;
    let seen = finder::people_sql(&tables);
    let mut who: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut from: HashMap<String, BTreeSet<String>> = HashMap::new();
    // whose voice is in the recording, whose face or name is on the file, wherever the example was made from
    let sql = format!(
        "WITH here AS (SELECT r.digest AS digest, p.media_id AS mid, \
           COALESCE(p.resource_id, (SELECT x.id FROM resources x WHERE x.media_id = p.media_id)) AS rid \
           FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id JOIN dataset_provenance p ON p.row_id = r.id \
           WHERE m.version_id = ? AND m.state = 'kept') \
         SELECT DISTINCT h.digest AS digest, COALESCE(o.name, '') AS name, NULL AS kind FROM here h JOIN (\
           SELECT x.id AS rid, NULL AS mid, s.voice_id AS vid FROM speakers s JOIN resources x ON x.media_id = s.media_id \
           UNION SELECT NULL, s.media_id, s.voice_id FROM speakers s{}{}) f \
           ON f.rid = h.rid OR f.mid = h.mid LEFT JOIN voices o ON o.id = f.vid \
         UNION SELECT DISTINCT h.digest, NULL, x.kind FROM here h JOIN resources x ON x.id = h.rid",
        if seen.is_empty() {
            ""
        } else {
            " UNION SELECT rid, NULL, vid FROM ("
        },
        if seen.is_empty() {
            String::new()
        } else {
            format!("{seen})")
        },
    );
    for r in db::all(st, &sql, &[Py::Int(v.id.into())]).map_err(why)? {
        let digest = db::at(&r, "digest").to_str().to_string();
        match (db::at(&r, "name"), db::at(&r, "kind")) {
            (Py::Str(n), _) => {
                who.entry(digest).or_default().insert(person(n));
            }
            (_, Py::Str(k)) => {
                from.entry(digest).or_default().insert(k.to_string());
            }
            _ => {}
        }
    }
    // and who is named in the words
    let (names, called) = known(st)?;
    Ok(kept
        .into_iter()
        .map(|value| {
            let id = text(&value, "digest");
            let words = all_text(&value);
            let mut people = who.remove(&id).unwrap_or_default();
            for f in fusion_datasets::mask::find(&words, &names, &[]) {
                people.extend(
                    called
                        .get(&name_words(f.text(&words)))
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
            }
            Row {
                people,
                from: from.remove(&id).unwrap_or_default(),
                value,
            }
        })
        .collect())
}

/// What was found, and what's left of the version once the owner's answers are taken.
struct Found {
    rows: Vec<Row>,
    /// Everyone in it, with how many examples they're in.
    people: BTreeMap<String, usize>,
    left_out: usize,
    details: BTreeMap<&'static str, usize>,
    secrets: usize,
    others: usize,
    masked: usize,
    /// What stands in the way: `{what, say}`.
    stops: Vec<Value>,
}

fn found(st: &Store, v: &Version, w: &Wish) -> Result<Found, String> {
    let mut f = Found {
        rows: rows(st, v)?,
        people: BTreeMap::new(),
        left_out: 0,
        details: BTreeMap::new(),
        secrets: 0,
        others: 0,
        masked: 0,
        stops: Vec::new(),
    };
    for r in &f.rows {
        for p in &r.people {
            *f.people.entry(p.clone()).or_insert(0) += 1;
        }
    }
    let said_yes = |p: &String| {
        w.consent
            .get(p)
            .is_some_and(|s| s.yes && !s.how.trim().is_empty())
    };
    if w.leave_out {
        let before = f.rows.len();
        f.rows.retain(|r| r.people.iter().all(said_yes));
        f.left_out = before - f.rows.len();
    }
    let none = Names::new();
    let mut with_details = 0;
    let mut hidden = 0;
    for r in &f.rows {
        let words = all_text(&r.value);
        hidden += usize::from(fusion_config::screen::holds(&words));
        let (_, counts) = covered(&words, &none);
        f.secrets += usize::from(
            counts.contains_key("password or key")
                || !fusion_datasets::secrets::find(&words).is_empty(),
        );
        with_details += usize::from(counts.keys().any(|k| *k != "password or key"));
        for (k, n) in counts {
            *f.details.entry(k).or_insert(0) += n;
        }
        f.others += usize::from(
            r.from
                .iter()
                .any(|k| matches!(k.as_str(), "webpage" | "email" | "mailbox")),
        );
        f.masked += usize::from(r.value["pii"].as_array().is_some_and(|p| !p.is_empty()));
    }
    let mut stop = |what: &str, say: String| f.stops.push(json!({"what": what, "say": say}));
    if f.rows.is_empty() {
        stop(
            "empty",
            if f.left_out > 0 {
                "Every example has someone in it who hasn't said yes.".into()
            } else {
                "The version has no examples.".into()
            },
        );
    }
    if f.secrets > 0 {
        stop(
            "secrets",
            format!(
                "{} with a password or key in it. Take it out in a new version.",
                examples(f.secrets)
            ),
        );
    }
    if hidden > 0 {
        stop(
            "hidden",
            format!(
                "{} with a number you keep hidden on a document. Take it out in a new version.",
                examples(hidden)
            ),
        );
    }
    if with_details > 0 && !w.details_ok {
        let mut kinds = f.details.clone();
        kinds.remove("password or key");
        stop(
            "details",
            format!(
                "{} with details in it: {}. Cover them in a new version, or say that they may stay.",
                examples(with_details),
                counted(&kinds).join(", ")
            ),
        );
    }
    let waiting: Vec<&String> = f
        .rows
        .iter()
        .flat_map(|r| &r.people)
        .filter(|p| !said_yes(p))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !waiting.is_empty() {
        stop(
            "people",
            format!(
                "{} in it without a yes. Ask them and note how they said it, or leave out their examples.",
                if waiting.len() == 1 {
                    "1 person is".to_string()
                } else {
                    format!("{} people are", waiting.len())
                }
            ),
        );
    }
    if f.others > 0 && !w.rights {
        stop(
            "rights",
            format!(
                "{} made from web pages or email, which others wrote. Say that you may pass them on.",
                examples(f.others)
            ),
        );
    }
    Ok(f)
}

fn examples(n: usize) -> String {
    if n == 1 {
        "1 example".into()
    } else {
        format!("{n} examples")
    }
}

fn the_version(st: &Store, id: &str, v: &str) -> Result<(Dataset, Version), String> {
    let d = store::find(st, id)
        .map_err(|e| e.message)?
        .ok_or("That dataset isn't here any more.")?;
    let n: i64 = v
        .trim_start_matches('v')
        .parse()
        .map_err(|_| "A version is a number.".to_string())?;
    let v = store::version(st, d.id, n)
        .map_err(|e| e.message)?
        .ok_or("That version isn't here any more.")?;
    if !v.frozen() {
        return Err(
            "Finish the version first: a package is always of a version that can't change.".into(),
        );
    }
    Ok((d, v))
}

fn look(id: &str, v: &str, w: &Wish) -> Result<Value, String> {
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    let (_, v) = the_version(&st, id, v)?;
    let f = found(&st, &v, w)?;
    Ok(json!({
        "rows": f.rows.len(), "left_out": f.left_out, "masked": f.masked, "stops": f.stops,
        "people": f.people.iter().map(|(n, c)| json!({"name": n, "rows": c})).collect::<Vec<_>>(),
        "tasks": split(&f.rows, w.tasks).1.len(),
    }))
}

/// The examples to learn from and the tasks held out: the version's own test part when it has one, else the asked
/// number (a tenth, at most 200) picked by their ids, so the same version always holds out the same ones. A task whose
/// question is also in what's learned from isn't one.
fn split(rows: &[Row], tasks: Option<usize>) -> (Vec<&Value>, Vec<Value>) {
    let has_test = rows.iter().any(|r| r.value["split"] == "test");
    let most = tasks.unwrap_or_else(|| (rows.len() / 10).clamp(1, 200));
    let as_export = |r: &Row, part: &str| {
        json!({"id": r.value["digest"], "split": part, "kind": r.value["kind"],
               "input": r.value["input"], "output": r.value["output"]})
    };
    let picked: BTreeSet<&str> = if has_test || rows.len() < 2 {
        BTreeSet::new()
    } else {
        let mut ids: Vec<(String, &str)> = rows
            .iter()
            .filter(|r| {
                !text(&r.value, "input").trim().is_empty()
                    && !text(&r.value, "output").trim().is_empty()
            })
            .filter_map(|r| r.value["digest"].as_str())
            .map(|id| (sha(format!("gym:{id}").as_bytes()), id))
            .collect();
        ids.sort();
        ids.into_iter()
            .take(most.min(rows.len() - 1))
            .map(|(_, id)| id)
            .collect()
    };
    let held = |r: &Row| {
        r.value["split"] == "test"
            || r.value["digest"]
                .as_str()
                .is_some_and(|id| picked.contains(id))
    };
    let learn: Vec<&Value> = rows.iter().filter(|r| !held(r)).map(|r| &r.value).collect();
    let all: Vec<Value> = rows
        .iter()
        .map(|r| as_export(r, if held(r) { "test" } else { "train" }))
        .collect();
    let (tasks, _) = evalset::carve(
        &all,
        &evalset::Options {
            size: if has_test {
                tasks.unwrap_or(5000)
            } else {
                most
            },
            split: "test".into(),
            seed: "gym".into(),
        },
    );
    (learn, tasks)
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// An example as it goes out: nothing about where on this computer it came from.
fn out_row(v: &Value) -> Value {
    json!({"id": v["digest"], "split": v["split"], "kind": v["kind"], "input": v["input"], "output": v["output"],
           "data": v["data"], "models": v["source"]["models"]})
}

fn lines(rows: impl Iterator<Item = Value>) -> Vec<u8> {
    let mut out = Vec::new();
    for r in rows {
        out.extend_from_slice(r.to_string().as_bytes());
        out.push(b'\n');
    }
    out
}

fn terms(d: &Dataset, v: &Version, t: &Terms) -> String {
    let title = &d.title;
    let to = match t.to.trim() {
        "" => "whoever the owner gave it to",
        to => to,
    };
    let mut out = format!(
        "TERMS FOR “{title}”, VERSION {}\n\n\
         The data belongs to the person who made it (the owner). It isn't sold or given away: its use is allowed to {to}, \
         on these terms.\n\n1. ",
        v.version
    );
    out.push_str(match t.use_for.as_str() {
        "train" => "It may be used to train models.",
        "test" => "It may be used to test models, and not to train them.",
        _ => "It may be used to train and to test models.",
    });
    out.push_str(if t.pass_on {
        "\n2. It may be passed on, with these terms."
    } else {
        "\n2. It may not be passed on, published or sold, whole or in part."
    });
    out.push_str(
        "\n3. Nobody may use it to find out who is in it, or to copy a person's voice, face or way of writing.\
         \n4. If someone in it changes their mind, the owner says which examples are theirs, by id, and those are deleted \
         and not used again.",
    );
    let mut n = 5;
    let mut more = |line: String| {
        out.push_str(&format!("\n{n}. {line}"));
        n += 1;
    };
    if t.credit {
        more(format!(
            "Whatever is published with its help says that “{title}” was used."
        ));
    }
    if !t.until.trim().is_empty() {
        more(format!(
            "It may be used until {}. After that, copies of it are deleted.",
            t.until.trim()
        ));
    }
    if !t.more.trim().is_empty() {
        more(t.more.trim().to_string());
    }
    out.push_str(
        "\n\nThe data comes as it is, with no promise that it is right or fit for a purpose.\n\n\
         These are plain words to start from, not a lawyer's contract. For real money, have one read it.\n",
    );
    out
}

/// What each task's answer is marked by: one short line is right or wrong, a longer one by the words it shares.
fn marked_by(answer: &str) -> &'static str {
    if answer.split_whitespace().count() <= 6 {
        "exact"
    } else {
        "words"
    }
}

const GRADE: &str = r#"#!/usr/bin/env python3
"""Marks answers to the held-out tasks: python3 grade.py mine.jsonl

mine.jsonl has a line for each task: {"id": "...", "output": "..."}. A task marked "exact" is right or wrong, whatever
the capitals and punctuation. One marked "words" scores how many of its words are shared (F1). A task with no answer
scores 0."""
import collections
import json
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent


def words(s):
    return re.findall(r"\w+", s.lower())


def score(how, want, got):
    want, got = words(want), words(got)
    if how == "exact":
        return float(want == got)
    same = sum((collections.Counter(want) & collections.Counter(got)).values())
    return 2 * same / (len(want) + len(got)) if same else 0.0


def read(path):
    with open(path, encoding="utf-8") as f:
        return {r["id"]: r for r in map(json.loads, filter(str.strip, f))}


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    mine, right = read(sys.argv[1]), read(HERE / "answers.jsonl")
    got = [score(r["marked_by"], r["output"], str(mine.get(i, {}).get("output", ""))) for i, r in right.items()]
    print(json.dumps({"tasks": len(got), "answered": len(right.keys() & mine.keys()), "score": round(sum(got) / max(len(got), 1), 4)}))
"#;

fn readme(d: &Dataset, v: &Version, f: &Found, learn: usize, tasks: usize) -> String {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut from: BTreeMap<String, usize> = BTreeMap::new();
    let mut models: BTreeSet<String> = BTreeSet::new();
    for r in &f.rows {
        *kinds.entry(text(&r.value, "kind")).or_insert(0) += 1;
        for k in &r.from {
            *from.entry(k.clone()).or_insert(0) += 1;
        }
        models.extend(
            r.value["source"]["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string),
        );
    }
    let list = |m: &BTreeMap<String, usize>| {
        m.iter()
            .map(|(k, n)| format!("- {k}: {n}\n"))
            .collect::<String>()
    };
    let mut out = format!("# {}\n\n", d.title);
    let about = d
        .row
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !about.trim().is_empty() {
        out.push_str(&format!("{}\n\n", about.trim()));
    }
    out.push_str(&format!(
        "Version {}. {learn} examples to learn from in `data/`, and {tasks} held-out tasks in `tasks/`.\n\n\
         What you may do with it is in `TERMS.txt`.\n\n## The examples\n\n{}\n\
         Each line of `data/*.jsonl` has `id` (the SHA-256 of the example), `kind`, `input`, `output`, `data` and `models` \
         (the models that helped write it).\n",
        v.version,
        list(&kinds)
    ));
    if !from.is_empty() {
        out.push_str(&format!("\n## Made from\n\n{}", list(&from)));
    }
    out.push_str("\n## Models that helped write it\n\n");
    if models.is_empty() {
        out.push_str("None noted.\n");
    } else {
        out.push_str("Some models' own terms limit training on what they write. Check these before you train.\n\n");
        for m in &models {
            out.push_str(&format!("- {m}\n"));
        }
    }
    out.push_str(&format!(
        "\n## The tasks\n\n`tasks/tasks.jsonl` holds the questions, `tasks/answers.jsonl` the answers and how each is \
         marked. None of the questions is in `data/`. Keep the answers away from what you train.\n\n\
         ```\npython3 tasks/grade.py my-answers.jsonl\n```\n\n## What was checked\n\n\
         - Passwords and keys: none found.\n- {}\n- {}\n- {}\n\
         \nThe checks are rules, and rules miss things. If you find a detail that shouldn't be here, tell the owner its \
         example's id.\n",
        {
            let mut kinds = f.details.clone();
            kinds.remove("password or key");
            if kinds.is_empty() {
                "Contact details and account numbers: none found.".to_string()
            } else {
                format!("The owner looked at these and let them stay: {}.", counted(&kinds).join(", "))
            }
        },
        match f.masked {
            0 => "No example has covered details.".to_string(),
            1 => "1 example has details covered.".into(),
            n => format!("{n} examples have details covered."),
        },
        {
            let n = f.rows.iter().flat_map(|r| &r.people).collect::<BTreeSet<_>>().len();
            match n {
                0 => "People: nobody the owner knows by name is in it.".to_string(),
                1 => "People: 1, who said yes. The owner keeps the record.".into(),
                n => format!("People: {n}, and each said yes. The owner keeps the record."),
            }
        },
    ));
    out
}

fn make(id: &str, v: &str, w: &Wish) -> Result<Value, String> {
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    let home = fusion_reads::api::home(&api);
    let (d, v) = the_version(&st, id, v)?;
    let f = found(&st, &v, w)?;
    if !f.stops.is_empty() {
        let says: Vec<&str> = f.stops.iter().filter_map(|s| s["say"].as_str()).collect();
        return Err(says.join(" "));
    }
    // the export checks the version against its digest, and puts its pictures beside it
    let e = export::export(&st, &home, &d, &v, "jsonl").map_err(|e| e.message)?;
    let (learn, tasks) = split(&f.rows, w.tasks);
    let mut files: Vec<(String, Vec<u8>)> = vec![
        (
            "README.md".into(),
            readme(&d, &v, &f, learn.len(), tasks.len()).into_bytes(),
        ),
        ("TERMS.txt".into(), terms(&d, &v, &w.terms).into_bytes()),
    ];
    let mut parts: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for r in &learn {
        parts.entry(text(r, "split")).or_default().push(out_row(r));
    }
    for (part, rows) in parts {
        files.push((format!("data/{part}.jsonl"), lines(rows.into_iter())));
    }
    if !tasks.is_empty() {
        files.push((
            "tasks/tasks.jsonl".into(),
            lines(
                tasks
                    .iter()
                    .map(|t| json!({"id": t["id"], "kind": t["kind"], "input": t["input"]})),
            ),
        ));
        files.push((
            "tasks/answers.jsonl".into(),
            lines(tasks.iter().map(|t| {
                json!({"id": t["id"], "output": t["output"], "marked_by": marked_by(&text(t, "output"))})
            })),
        ));
        files.push(("tasks/grade.py".into(), GRADE.as_bytes().to_vec()));
    }
    let images: BTreeSet<&str> = f
        .rows
        .iter()
        .filter_map(|r| export::image_of(&r.value))
        .collect();
    let to = place(&format!("{} v{}", d.title, v.version))?;
    let part = to.with_extension("part");
    let done = zipped(&part, &files, &images, &e.dir, &d, &v)
        .and_then(|()| keep_consent(&e.dir, &f, w, &to))
        .and_then(|()| {
            fusion_crypt::door::keep(&part)
                .and_then(|()| std::fs::rename(&part, &to))
                .map_err(|e| format!("The package couldn't be kept: {e}"))
        });
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    Ok(json!({
        "name": to.file_name().map(|n| n.to_string_lossy().into_owned()),
        "size": fusion_crypt::door::open(&to).and_then(|f| f.len()).unwrap_or(0),
        "rows": learn.len(), "tasks": tasks.len(), "left_out": f.left_out,
    }))
}

fn zipped(
    part: &Path,
    files: &[(String, Vec<u8>)],
    images: &BTreeSet<&str>,
    exported: &Path,
    d: &Dataset,
    v: &Version,
) -> Result<(), String> {
    let io = |e: std::io::Error| format!("The package couldn't be written: {e}");
    let bad = |e: zip::result::ZipError| format!("The package couldn't be written: {e}");
    let how = zip::write::SimpleFileOptions::default().large_file(true);
    let mut z = zip::ZipWriter::new(std::fs::File::create(part).map_err(io)?);
    let mut listed = Vec::new();
    for (name, bytes) in files {
        z.start_file(name.as_str(), how).map_err(bad)?;
        z.write_all(bytes).map_err(io)?;
        listed.push(json!({"name": name, "bytes": bytes.len(), "sha256": sha(bytes)}));
    }
    for name in images {
        let mut bytes = Vec::new();
        fusion_crypt::door::open(&exported.join(name))
            .and_then(|mut f| f.read_to_end(&mut bytes))
            .map_err(io)?;
        z.start_file(*name, how).map_err(bad)?;
        z.write_all(&bytes).map_err(io)?;
        listed.push(json!({"name": name, "bytes": bytes.len(), "sha256": sha(&bytes)}));
    }
    let manifest = json!({"format": "fusion-gym/1", "title": d.title, "version": v.version,
                          "dataset_digest": v.digest, "files": listed});
    z.start_file("manifest.json", how).map_err(bad)?;
    z.write_all(format!("{manifest:#}\n").as_bytes())
        .map_err(io)?;
    z.finish().map_err(bad)?.sync_all().map_err(io)
}

/// Who said yes to this package and how, kept beside the version's export, never in the package. Earlier packages' stay.
fn keep_consent(dir: &Path, f: &Found, w: &Wish, to: &Path) -> Result<(), String> {
    let path = dir.join("gym-consent.json");
    let mut all: Vec<Value> = fusion_crypt::door::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut people: BTreeMap<&String, Vec<&str>> = BTreeMap::new();
    for r in &f.rows {
        for p in &r.people {
            people
                .entry(p)
                .or_default()
                .extend(r.value["digest"].as_str());
        }
    }
    all.push(json!({
        "package": to.file_name().map(|n| n.to_string_lossy().into_owned()),
        "at": fusion_catalogue::clock::time(), "to": w.terms.to, "details_ok": w.details_ok, "rights": w.rights,
        "people": people.iter().map(|(n, ids)| json!({
            "name": n, "how": w.consent.get(*n).map(|s| s.how.as_str()), "examples": ids})).collect::<Vec<_>>(),
    }));
    let tmp = dir.join("gym-consent.json.part");
    serde_json::to_vec_pretty(&all)
        .map_err(|e| e.to_string())
        .and_then(|b| fusion_crypt::door::put(&tmp, b).map_err(|e| e.to_string()))
        .and_then(|()| std::fs::rename(&tmp, &path).map_err(|e| e.to_string()))
        .map_err(|e| format!("Who said yes couldn't be kept, so no package was made: {e}"))
}

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/datasets/{id}/versions/{v}/gym/look", post(look_first))
        .route("/api/datasets/{id}/versions/{v}/gym", post(make_one))
        .with_state(state)
}

async fn aside(f: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// `POST /api/datasets/{id}/versions/{v}/gym/look`: `{rows, left_out, people, stops, tasks, masked}`.
async fn look_first(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath((id, v)): UrlPath<(String, String)>,
    axum::Json(w): axum::Json<Wish>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || look(&id, &v, &w)).await
}

/// `POST /api/datasets/{id}/versions/{v}/gym`: `{name, size, rows, tasks, left_out}`; the zip is one of Share's
/// packages (`GET /api/share/packages/{name}`).
async fn make_one(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath((id, v)): UrlPath<(String, String)>,
    axum::Json(w): axum::Json<Wish>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || make(&id, &v, &w)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, part: &str, q: &str) -> Row {
        Row {
            value: json!({"digest": id, "split": part, "kind": "pair", "input": q, "output": "yes"}),
            people: BTreeSet::new(),
            from: BTreeSet::new(),
        }
    }

    #[test]
    fn tasks_are_held_out_the_same_way_each_time() {
        let rows: Vec<Row> = (0..30)
            .map(|n| row(&format!("r{n}"), "train", &format!("question {n}")))
            .collect();
        let (learn, tasks) = split(&rows, None);
        assert_eq!((learn.len(), tasks.len()), (27, 3));
        assert_eq!(split(&rows, None).1, tasks);
        for t in &tasks {
            assert!(!learn.iter().any(|r| r["digest"] == t["id"]));
        }
        assert_eq!(split(&rows[..1], None).1.len(), 0);
    }

    #[test]
    fn a_versions_own_test_part_is_the_tasks_without_the_leaks() {
        let rows = [
            row("a", "train", "one?"),
            row("b", "test", "two?"),
            row("c", "test", "One?"),
        ];
        let (learn, tasks) = split(&rows, None);
        assert_eq!(learn.len(), 1);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["id"], "b");
    }

    #[test]
    fn answers_are_marked_by_their_length() {
        assert_eq!(marked_by("Tuesday at nine"), "exact");
        assert_eq!(
            marked_by("She said the kitchen would be done by Friday"),
            "words"
        );
    }

    #[test]
    fn nothing_says_where_an_example_came_from() {
        let r = out_row(
            &json!({"digest": "a", "split": "train", "kind": "pair", "input": "q", "output": "a",
            "data": null, "source": {"recording": 5, "resource": 7, "models": ["llm:own/small"]}}),
        );
        assert!(r.get("source").is_none() && !r.to_string().contains("recording"));
        assert_eq!(r["models"], json!(["llm:own/small"]));
    }
}
