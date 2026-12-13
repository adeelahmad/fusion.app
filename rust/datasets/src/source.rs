//! What the dataset steps read from the catalogue: who the owner is (their own names, Settings › Graph › Your own
//! names, and the voices named so), a recording's lines with who said each as a role (never a name), the names the
//! knowledge graph knows (for masking) and the owner's PII rules.

use std::collections::BTreeMap;

use fusion_catalogue::Store;
use fusion_config::{Result, Settings};
use pycompat::Py;
use serde_json::Value;

use crate::mask::{How, Names, PiiType, Rule, name_words};
use crate::rows::{Line, Selection};
use crate::schema;
use crate::sql::{get_f, get_i, get_s, i, objs, t};

/// The owner's own names (Settings › Graph › Your own names: `graph_owner_names`).
pub fn owner_names(cfg: &Settings) -> Vec<String> {
    match cfg.get("graph_owner_names") {
        Py::List(v) | Py::Tuple(v) => v
            .iter()
            .map(|x| match x {
                Py::Str(s) => s.trim().to_string(),
                other => other.to_str(),
            })
            .filter(|s| !s.is_empty())
            .collect(),
        Py::Str(s) => s
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// The voices that are the owner's: named with one of `names` (letters and digits compared, case aside), or linked to
/// a person in the graph who is (by name or another name).
pub fn owner_voices(st: &Store, names: &[String]) -> Result<Vec<i64>> {
    let keys: Vec<String> = names
        .iter()
        .map(|n| fusion_reads::graph::owner_key(n))
        .filter(|k| !k.is_empty())
        .collect();
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    st.with(|db| {
        let mut out = Vec::new();
        for v in objs(db, "SELECT id, name FROM voices", &[])? {
            if keys.contains(&fusion_reads::graph::owner_key(&get_s(&v, "name")))
                && let Some(id) = get_i(&v, "id")
            {
                out.push(id);
            }
        }
        let linked = objs(
            db,
            "SELECT e.voice_id, e.name, a.alias FROM kg_entities e LEFT JOIN kg_aliases a ON a.entity_id = e.id \
             WHERE e.voice_id IS NOT NULL AND e.type = 'Person'",
            &[],
        )?;
        for e in linked {
            let hit = keys.contains(&fusion_reads::graph::owner_key(&get_s(&e, "name")))
                || keys.contains(&fusion_reads::graph::owner_key(&get_s(&e, "alias")));
            if hit
                && let Some(id) = get_i(&e, "voice_id")
                && !out.contains(&id)
            {
                out.push(id);
            }
        }
        out.sort_unstable();
        Ok(out)
    })
}

/// A recording's lines in order, each with its speaker as a role: `me` for the owner's voices, `other 1`, `other 2`,
/// ... for the rest in the order they first speak.
pub fn lines(st: &Store, media_id: i64, me: &[i64]) -> Result<Selection> {
    st.with(|db| {
        let rows = objs(
            db,
            "SELECT s.idx, s.t0, s.t1, s.speaker, s.text, sp.voice_id FROM segments s LEFT JOIN speakers sp \
             ON sp.media_id = s.media_id AND sp.label = s.speaker WHERE s.media_id = ? ORDER BY s.idx",
            &[i(media_id)],
        )?;
        let mut others: BTreeMap<String, usize> = BTreeMap::new();
        let mut sel = Selection {
            kind: "transcript".into(),
            ..Selection::default()
        };
        for r in rows {
            let text = get_s(&r, "text").trim().to_string();
            if text.is_empty() {
                continue;
            }
            let mine = get_i(&r, "voice_id").is_some_and(|v| me.contains(&v));
            let who = if mine {
                sel.me_lines += 1;
                "me".to_string()
            } else {
                let label = get_s(&r, "speaker");
                let n = others.len() + 1;
                let k = *others.entry(label).or_insert(n);
                format!("other {k}")
            };
            sel.lines.push(Line {
                idx: get_i(&r, "idx").unwrap_or(0),
                t0: get_f(&r, "t0"),
                t1: get_f(&r, "t1"),
                who,
                text,
            });
        }
        sel.others = others.len();
        Ok(sel)
    })
}

/// The graph's entity types and what they mask as.
fn kind_of(graph_type: &str) -> Option<PiiType> {
    match graph_type {
        "Person" => Some(PiiType::Person),
        "Location" => Some(PiiType::Place),
        "Organization" => Some(PiiType::Org),
        _ => None,
    }
}

/// `Unknown 3`: a voice nobody named.
fn unnamed_voice(name: &str) -> bool {
    name.strip_prefix("Unknown ")
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The names to mask: the graph's people, places and organisations with their other names, the voices' names, and the
/// owner's own names; each name's pseudonym is made from its entity's key (`kg:<key>`), so every name of the same
/// entity gets the same one. Then the owner's list rules' words.
pub fn names(st: &Store, owner: &[String]) -> Result<(Names, Vec<Rule>, Vec<String>)> {
    let mut names = Names::new();
    let rules_here = schema::here(st)?.datasets();
    let (entities, aliases, voices, rule_rows) = st.with(|db| {
        let entities = objs(
            db,
            "SELECT id, name, type, key, voice_id FROM kg_entities WHERE type IN ('Person', 'Location', 'Organization') \
             ORDER BY id",
            &[],
        )?;
        let aliases = objs(
            db,
            "SELECT a.alias, e.type, e.key FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id \
             WHERE e.type IN ('Person', 'Location', 'Organization') ORDER BY e.id",
            &[],
        )?;
        let voices = objs(db, "SELECT id, name FROM voices ORDER BY id", &[])?;
        let rule_rows = if rules_here {
            objs(db, "SELECT name, kind, pattern, how FROM pii_rules WHERE on_ = 1 ORDER BY id", &[])?
        } else {
            Vec::new()
        };
        Ok((entities, aliases, voices, rule_rows))
    })?;
    let mut voice_keys: BTreeMap<i64, String> = BTreeMap::new();
    for e in &entities {
        let Some(kind) = kind_of(&get_s(e, "type")) else {
            continue;
        };
        let key = format!("kg:{}", get_s(e, "key"));
        let rule = format!("graph.{}", kind.word());
        names.add(&get_s(e, "name"), kind.clone(), &key, &rule);
        if let Some(v) = get_i(e, "voice_id") {
            voice_keys.entry(v).or_insert(key);
        }
    }
    for a in &aliases {
        let Some(kind) = kind_of(&get_s(a, "type")) else {
            continue;
        };
        let rule = format!("graph.{}", kind.word());
        names.add(
            &get_s(a, "alias"),
            kind,
            &format!("kg:{}", get_s(a, "key")),
            &rule,
        );
    }
    for v in &voices {
        let name = get_s(v, "name");
        if unnamed_voice(&name) {
            continue;
        }
        let key = get_i(v, "id")
            .and_then(|id| voice_keys.get(&id).cloned())
            .unwrap_or_else(|| format!("voice:{}", name_words(&name)));
        names.add(&name, PiiType::Person, &key, "voice");
    }
    for n in owner {
        names.add(
            n,
            PiiType::Person,
            &format!("owner:{}", name_words(n)),
            "owner",
        );
    }
    let mut rules = Vec::new();
    let mut problems = Vec::new();
    for r in &rule_rows {
        let how = How::parse(&get_s(r, "how")).unwrap_or(How::Redact);
        match Rule::from_row(
            &get_s(r, "name"),
            &get_s(r, "kind"),
            &get_s(r, "pattern"),
            how,
            &mut names,
        ) {
            Ok(Some(rule)) => rules.push(rule),
            Ok(None) => {}
            Err(e) => problems.push(e),
        }
    }
    Ok((names, rules, problems))
}

/// The ontology's topics by name (any state but rejected): `{name, definition, keywords, state, area}`.
pub fn topics(st: &Store) -> Result<Vec<serde_json::Map<String, Value>>> {
    if !schema::here(st)?.ontology() {
        return Ok(Vec::new());
    }
    st.with(|db| {
        objs(
            db,
            "SELECT id, name, definition, keywords, state, area FROM onto_topics WHERE state <> 'rejected' ORDER BY id",
            &[],
        )
    })
}

/// Keywords as the ontology keeps them: a JSON list, or words separated by commas or lines.
pub fn keywords_of(v: Option<&Value>) -> Vec<String> {
    let text = match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(xs)) => {
            return xs
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        _ => return Vec::new(),
    };
    if let Ok(list) = serde_json::from_str::<Vec<String>>(&text) {
        return list
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    text.split([',', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A topic added as proposed when a flow names one the ontology doesn't have (the owner accepts it, changes it or
/// rejects it on the Datasets page). Nothing happens when it's there.
pub fn propose_topic(
    st: &Store,
    name: &str,
    definition: &str,
    keywords: &[String],
    by: &str,
) -> Result<()> {
    schema::ensure(st)?;
    crate::sql::in_txn(st, |db| {
        let now = crate::sql::now();
        db.execute(
            "INSERT OR IGNORE INTO onto_topics(name, definition, keywords, state, by, created, updated) \
             VALUES (?, ?, ?, 'proposed', ?, ?, ?)",
            &[
                t(name),
                t(definition),
                t(&serde_json::to_string(keywords).unwrap_or_default()),
                t(by),
                crate::sql::f(now),
                crate::sql::f(now),
            ],
        )?;
        Ok(())
    })
}
