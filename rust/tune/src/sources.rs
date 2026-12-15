//! What pairs are made from: the index's passages (with the vectors search by meaning already made, so nothing is
//! embedded again) and the topics, the graph's things (their names, and the descriptions DBpedia gave them), the
//! ontology's topics and the graph's groups; and the graph's free labels.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::Py;

use crate::pick::Item;
use crate::schema;
use crate::store::{blob, unblob};

/// Embeds texts with the base model: unit vectors.
pub type Embed<'a> = &'a dyn Fn(&[String]) -> Result<Vec<Vec<f32>>>;

fn sql(e: &rusqlite::Error) -> PyError {
    PyError::new("sqlite3.OperationalError", e.to_string())
}

/// The index's file, opened when it's there (None: nothing indexed yet).
pub(crate) fn vectors(home: &Path) -> Result<Option<rusqlite::Connection>> {
    let p = fusion_reads::rag::vectors_path(home);
    if !p.is_file() {
        return Ok(None);
    }
    let con = rusqlite::Connection::open(&p).map_err(|e| sql(&e))?;
    con.busy_timeout(std::time::Duration::from_secs(30))
        .map_err(|e| sql(&e))?;
    Ok(Some(con))
}

/// The recordings that are in the catalogue and aren't music.
pub(crate) fn live(st: &Store) -> Result<HashSet<i64>> {
    st.with(|db| {
        Ok(db
            .all(
                &format!(
                    "SELECT id FROM media WHERE {}",
                    fusion_reads::audioclass::not_music("id")
                ),
                &[],
            )?
            .into_iter()
            .filter_map(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
            .collect())
    })
}

/// A passage's key: `m<recording>:<first line>-<last line>`.
pub fn passage_key(media: i64, first: i64, last: i64) -> String {
    format!("m{media}:{first}-{last}")
}

/// Up to `limit` passages indexed with `model` (a sample, by `seed`), of recordings still there and not music,
/// leaving out `skip` keys.
pub fn passages(
    st: &Store,
    home: &Path,
    model: &str,
    limit: usize,
    seed: u64,
    skip: &HashSet<String>,
) -> Result<Vec<Item>> {
    let Some(con) = vectors(home)? else {
        return Ok(Vec::new());
    };
    let alive = live(st)?;
    let mut stmt = con
        .prepare("SELECT rowid, media_id FROM chunks WHERE model = ?")
        .map_err(|e| sql(&e))?;
    let mut ids: Vec<i64> = stmt
        .query_map(rusqlite::params![model], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|e| sql(&e))?
        .filter_map(std::result::Result::ok)
        .filter(|(_, m)| alive.contains(m))
        .map(|(id, _)| id)
        .collect();
    let mut rng = fastrand::Rng::with_seed(seed);
    rng.shuffle(&mut ids);
    let mut out = Vec::new();
    let mut get = con
        .prepare("SELECT media_id, first, last, text, vector FROM chunks WHERE rowid = ?")
        .map_err(|e| sql(&e))?;
    for id in ids {
        if out.len() >= limit {
            break;
        }
        let row = get.query_row(rusqlite::params![id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Vec<u8>>(4)?,
            ))
        });
        let Ok((media, first, last, text, vec)) = row else {
            continue;
        };
        let key = passage_key(media, first.unwrap_or(0), last.unwrap_or(0));
        let text = text.unwrap_or_default();
        if skip.contains(&key) || text.trim().is_empty() {
            continue;
        }
        out.push(Item {
            key,
            text,
            vec: unblob(&vec),
            group: format!("m{media}"),
        });
    }
    Ok(out)
}

fn table_there(st: &Store, name: &str) -> Result<bool> {
    st.with(|db| {
        Ok(db
            .first(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
                &[Py::Str(name.into())],
            )?
            .is_some())
    })
}

fn rows(st: &Store, q: &str) -> Result<Vec<Vec<Py>>> {
    st.with(|db| Ok(db.all(q, &[])?.into_iter().map(|r| r.values).collect()))
}

fn text_of(v: Option<&Py>) -> String {
    match v {
        Some(Py::Str(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

/// The graph's types that aren't topics: people (the hub, asked about elsewhere) and dates.
const NOT_TOPICS: [&str; 3] = ["Person", "Date", "Time"];

/// A topic as the Topics page shows it (ADR-092): its key, its name alone (for the word cloud), its text (name, kind
/// and what it's about, as the models read it) and its weight: how much of the library is about it (a graph thing's
/// evidence, the files and things an ontology topic is assigned to, a group's size).
#[derive(Clone, Debug, PartialEq)]
pub struct Weighed {
    pub key: String,
    pub name: String,
    pub text: String,
    pub weight: i64,
}

/// Topics, as (key, text): the graph's things with the most evidence first (a description from DBpedia or the
/// owner when there is one), the ontology's topics that aren't rejected, the graph's named groups. At most `limit`.
pub fn topics(st: &Store, limit: usize) -> Result<Vec<(String, String)>> {
    Ok(weighed(st, limit)?
        .into_iter()
        .map(|w| (w.key, w.text))
        .collect())
}

/// [`topics`] with each one's name and weight.
pub fn weighed(st: &Store, limit: usize) -> Result<Vec<Weighed>> {
    let mut out: Vec<Weighed> = Vec::new();
    let num = |v: Option<&Py>| v.and_then(fusion_catalogue::store::as_i64).unwrap_or(0);
    if table_there(st, "kg_entities")? {
        let skip = NOT_TOPICS
            .iter()
            .map(|t| format!("'{t}'"))
            .collect::<Vec<_>>()
            .join(", ");
        for r in rows(
            st,
            &format!(
                "SELECT e.id, e.name, e.type, e.description, (SELECT count(*) FROM kg_evidence v WHERE v.entity_id = \
                 e.id) AS n FROM kg_entities e WHERE COALESCE(e.hidden, 0) = 0 AND e.type NOT IN ({skip}) ORDER BY n \
                 DESC, e.id LIMIT {limit}"
            ),
        )? {
            let (id, name, kind, about) = (
                r.first().and_then(fusion_catalogue::store::as_i64),
                text_of(r.get(1)),
                text_of(r.get(2)),
                text_of(r.get(3)),
            );
            if let Some(id) = id
                && !name.is_empty()
            {
                let mut text = format!("{name} ({kind})");
                if !about.is_empty() {
                    text = format!("{text}: {about}");
                }
                out.push(Weighed {
                    key: format!("e{id}"),
                    name,
                    text,
                    weight: num(r.get(4)),
                });
            }
        }
    }
    if table_there(st, "onto_topics")? {
        let assigned = table_there(st, "onto_assign")?;
        let q = if assigned {
            "SELECT id, name, definition, keywords, (SELECT count(*) FROM onto_assign a WHERE a.topic_id = \
             onto_topics.id) FROM onto_topics WHERE state != 'rejected' ORDER BY id"
        } else {
            "SELECT id, name, definition, keywords, 0 FROM onto_topics WHERE state != 'rejected' ORDER BY id"
        };
        for r in rows(st, q)? {
            let Some(id) = r.first().and_then(fusion_catalogue::store::as_i64) else {
                continue;
            };
            let (name, about, words) = (text_of(r.get(1)), text_of(r.get(2)), text_of(r.get(3)));
            if name.is_empty() {
                continue;
            }
            let mut text = name.clone();
            if !about.is_empty() {
                text = format!("{text}: {about}");
            }
            if !words.is_empty() {
                text = format!("{text} ({words})");
            }
            out.push(Weighed {
                key: format!("t{id}"),
                name,
                text,
                weight: num(r.get(4)),
            });
        }
    }
    if table_there(st, "kg_groups")? {
        for r in rows(
            st,
            "SELECT id, title, summary, size FROM kg_groups WHERE COALESCE(title, '') != '' ORDER BY size DESC, id",
        )? {
            let Some(id) = r.first().and_then(fusion_catalogue::store::as_i64) else {
                continue;
            };
            let (title, about) = (text_of(r.get(1)), text_of(r.get(2)));
            out.push(Weighed {
                key: format!("g{id}"),
                text: if about.is_empty() {
                    title.clone()
                } else {
                    format!("{title}: {about}")
                },
                name: title,
                weight: num(r.get(3)),
            });
        }
    }
    out.truncate(limit);
    Ok(out)
}

/// The topics with their vectors from `model`: kept in `tune_topic_vectors` and embedded again only when a topic's
/// text changed (an AI provider's embeddings cost money).
pub fn topic_items(
    st: &Store,
    model: &str,
    list: &[(String, String)],
    embed: Embed,
) -> Result<Vec<Item>> {
    if list.is_empty() {
        return Ok(Vec::new());
    }
    schema::ensure(st)?;
    let cached: HashMap<String, (String, Vec<f32>)> = st.with(|db| {
        Ok(db
            .all(
                "SELECT ref, text, vector FROM tune_topic_vectors WHERE model = ?",
                &[Py::Str(model.into())],
            )?
            .into_iter()
            .filter_map(
                |r| match (r.values.first(), r.values.get(1), r.values.get(2)) {
                    (Some(Py::Str(k)), Some(Py::Str(t)), Some(Py::Bytes(v))) => {
                        Some((k.clone(), (t.clone(), unblob(v))))
                    }
                    _ => None,
                },
            )
            .collect())
    })?;
    let missing: Vec<&(String, String)> = list
        .iter()
        .filter(|(k, t)| cached.get(k).is_none_or(|(ct, _)| ct != t))
        .collect();
    let mut fresh: HashMap<String, Vec<f32>> = HashMap::new();
    if !missing.is_empty() {
        let texts: Vec<String> = missing.iter().map(|(_, t)| t.clone()).collect();
        let vecs = embed(&texts)?;
        crate::store::in_txn(st, |db| {
            for ((k, t), v) in missing.iter().zip(&vecs) {
                db.execute(
                    "INSERT INTO tune_topic_vectors(ref, model, text, vector) VALUES (?, ?, ?, ?) ON CONFLICT(ref, \
                     model) DO UPDATE SET text = excluded.text, vector = excluded.vector",
                    &[
                        Py::Str(k.clone()),
                        Py::Str(model.into()),
                        Py::Str(t.clone()),
                        Py::Bytes(blob(v)),
                    ],
                )?;
            }
            Ok(())
        })?;
        for ((k, _), v) in missing.iter().zip(vecs) {
            fresh.insert(k.clone(), v);
        }
    }
    Ok(list
        .iter()
        .filter_map(|(k, t)| {
            let v = fresh
                .remove(k)
                .or_else(|| cached.get(k).map(|(_, v)| v.clone()))?;
            Some(Item {
                key: k.clone(),
                text: t.clone(),
                vec: v,
                group: k.clone(),
            })
        })
        .collect())
}

/// The graph's free labels: a passage and a thing the graph found in its lines (kg_evidence) are about the same
/// thing. Up to `limit` (passage key, topic key) pairs among `passages` and `topics`.
pub fn graph_labels(
    st: &Store,
    passages: &[Item],
    topics: &[Item],
    limit: usize,
) -> Result<Vec<(usize, usize)>> {
    if !table_there(st, "kg_evidence")? || passages.is_empty() || topics.is_empty() {
        return Ok(Vec::new());
    }
    let topic_at: HashMap<i64, usize> = topics
        .iter()
        .enumerate()
        .filter_map(|(n, t)| {
            t.key
                .strip_prefix('e')
                .and_then(|x| x.parse::<i64>().ok())
                .map(|id| (id, n))
        })
        .collect();
    let mut out = Vec::new();
    for (pn, p) in passages.iter().enumerate() {
        if out.len() >= limit {
            break;
        }
        let Some((media, span)) = p.key.strip_prefix('m').and_then(|x| x.split_once(':')) else {
            continue;
        };
        let (Ok(media), Some((Ok(first), Ok(last)))) = (
            media.parse::<i64>(),
            span.split_once('-')
                .map(|(a, b)| (a.parse::<i64>(), b.parse::<i64>())),
        ) else {
            continue;
        };
        let found = st.with(|db| {
            db.all(
                "SELECT DISTINCT entity_id FROM kg_evidence WHERE media_id = ? AND idx BETWEEN ? AND ? AND entity_id IS \
                 NOT NULL",
                &[
                    Py::Int(media.into()),
                    Py::Int(first.into()),
                    Py::Int(last.into()),
                ],
            )
        })?;
        for r in found {
            if let Some(&tn) = r
                .values
                .first()
                .and_then(fusion_catalogue::store::as_i64)
                .and_then(|e| topic_at.get(&e))
            {
                out.push((pn, tn));
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    Ok(out)
}
