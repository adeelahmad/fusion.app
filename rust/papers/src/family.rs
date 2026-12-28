//! How people are related: typed links between them (`onto_links`, ADR-098) with the owner's words beside, so one
//! answer reads both ways. What follows from the answers (a brother of one child is a child too) is only ever asked;
//! nothing here comes from a face, a voice or a conversation.

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Value, json};

use crate::schema;
use crate::store::{all, i, in_txn, lookup_error, now, num, objs, opt_t, t, text, value_error};
use crate::words::{self, is_family, known, neutral, tidy};

/// One relationship: `src` is `src_word` to `dst`, and `dst` is `dst_word` to `src`.
#[derive(Debug, Clone)]
pub struct Tie {
    pub id: i64,
    pub relation: String,
    pub src: i64,
    pub dst: i64,
    src_word: Option<String>,
    dst_word: Option<String>,
}

impl Tie {
    /// What one end is to the other, as the owner said it, or as follows from what they said of the other end.
    fn word(&self, src: bool) -> String {
        let (own, other) = if src {
            (&self.src_word, &self.dst_word)
        } else {
            (&self.dst_word, &self.src_word)
        };
        if let Some(w) = own {
            return w.clone();
        }
        other
            .as_deref()
            .and_then(known)
            .map_or_else(|| neutral(&self.relation, src), |w| w.back.to_string())
    }

    /// How many generations `src` is above `dst`; None when they aren't family.
    fn up(&self) -> Option<i64> {
        match self.relation.as_str() {
            "parent_of" => Some(1),
            "grandparent_of" => Some(2),
            "partner_of" | "sibling_of" => Some(0),
            "relative_of" => {
                let of = |w: &Option<String>| w.as_deref().and_then(known).and_then(|w| w.up);
                Some(
                    of(&self.src_word)
                        .or_else(|| of(&self.dst_word).map(|u| -u))
                        .unwrap_or(0),
                )
            }
            _ => None,
        }
    }
}

/// `v12` as 12.
fn voice(target: &str) -> Option<i64> {
    target.strip_prefix('v')?.parse().ok()
}

/// Every relationship between two people who are in People.
pub fn ties(st: &Store) -> Result<Vec<Tie>> {
    let has = |name: &str| -> Result<bool> {
        Ok(!all(
            st,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?",
            &[t(name)],
        )?
        .is_empty())
    };
    if !has("onto_links")? {
        return Ok(Vec::new());
    }
    let (words, join) = if has("tie_words")? {
        (
            "w.src_word, w.dst_word",
            "LEFT JOIN tie_words w ON w.link_id = l.id",
        )
    } else {
        ("NULL AS src_word, NULL AS dst_word", "")
    };
    let people: HashSet<i64> = all(st, "SELECT id FROM voices", &[])?
        .iter()
        .filter_map(|r| num(r, "id"))
        .collect();
    Ok(all(
        st,
        &format!(
            "SELECT l.id, r.name AS relation, l.src, l.dst, {words} FROM onto_links l \
             JOIN onto_relations r ON r.id = l.relation_id {join} \
             WHERE l.src GLOB 'v[0-9]*' AND l.dst GLOB 'v[0-9]*' AND l.src != l.dst ORDER BY l.id"
        ),
        &[],
    )?
    .iter()
    .filter_map(|r| {
        let (src, dst) = (voice(text(r, "src"))?, voice(text(r, "dst"))?);
        let word = |k: &str| Some(text(r, k).to_string()).filter(|w| !w.is_empty());
        (people.contains(&src) && people.contains(&dst)).then(|| Tie {
            id: num(r, "id").unwrap_or(0),
            relation: text(r, "relation").to_string(),
            src,
            dst,
            src_word: word("src_word"),
            dst_word: word("dst_word"),
        })
    })
    .collect())
}

fn person(st: &Store, name: &str) -> Result<i64> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(value_error("who is it? Give their name"));
    }
    if name.chars().count() > 120 {
        return Err(value_error("a name: keep it under 120 characters"));
    }
    fusion_resources::people::person(st, &name)
}

/// The relation's id, made the first time (it then shows among the kinds' relations too).
fn relation_id(db: &mut fusion_catalogue::store::Db, name: &str) -> Result<i64> {
    let at = Py::Float(now());
    db.execute(
        "INSERT OR IGNORE INTO onto_relations(name, definition, state, by, created, updated) \
         VALUES (?, ?, 'accepted', 'you', ?, ?)",
        &[t(name), t(words::definition(name)), at.clone(), at],
    )?;
    objs(
        db,
        "SELECT id FROM onto_relations WHERE name = ? COLLATE NOCASE",
        &[t(name)],
    )?
    .first()
    .and_then(|r| num(r, "id"))
    .ok_or_else(|| PyError::new("RuntimeError", "it wasn't saved: try again"))
}

/// Everyone above someone, by parents.
fn above(ties: &[Tie], id: i64) -> HashSet<i64> {
    let mut out = HashSet::new();
    let mut next = vec![id];
    while let Some(c) = next.pop() {
        for x in ties {
            if x.relation == "parent_of" && x.dst == c && out.insert(x.src) {
                next.push(x.src);
            }
        }
    }
    out
}

/// `other` is `person`'s `word` ("Omar is Amna's son"). Either is added to People when they aren't there. Two people
/// are family in one way: a new word takes the old one's place. The link's id.
pub fn tie(st: &Store, person_name: &str, other_name: &str, word: &str) -> Result<i64> {
    let said = tidy(word);
    if said.is_empty() || said.chars().count() > 60 {
        return Err(value_error(
            "what are they to each other? Mother, son, friend, doctor…",
        ));
    }
    if person_name.trim().eq_ignore_ascii_case(other_name.trim()) {
        return Err(value_error("pick someone else: that's the same person"));
    }
    schema::ensure(st)?;
    let w = known(&said);
    let relation = w.map_or("knows", |w| w.relation);
    let mut a = person(st, other_name)?;
    let mut b = person(st, person_name)?;
    let there = ties(st)?;
    // the one the word names is the link's src, unless the word goes the other way; a two-way link always the same way
    let mut named_src = w.is_none_or(|w| w.src);
    if !named_src {
        std::mem::swap(&mut a, &mut b);
    }
    if !matches!(relation, "parent_of" | "grandparent_of") && a > b {
        std::mem::swap(&mut a, &mut b);
        named_src = !named_src;
    }
    if relation == "parent_of" && above(&there, a).contains(&b) {
        return Err(value_error(format!(
            "that can't be: {person_name} and {other_name} are already related the other way round, a parent above a child"
        )));
    }
    in_txn(st, |db| {
        let rid = relation_id(db, relation)?;
        if is_family(relation) {
            for x in &there {
                let same = (x.src, x.dst) == (a, b) || (x.src, x.dst) == (b, a);
                if same && is_family(&x.relation) && !(x.relation == relation && x.src == a) {
                    db.execute("DELETE FROM onto_links WHERE id = ?", &[i(x.id)])?;
                }
            }
        }
        let (src, dst) = (t(&format!("v{a}")), t(&format!("v{b}")));
        db.execute(
            "INSERT OR IGNORE INTO onto_links(src, relation_id, dst, by, at) VALUES (?, ?, ?, 'you', ?)",
            &[src.clone(), i(rid), dst.clone(), Py::Float(now())],
        )?;
        let id = objs(
            db,
            "SELECT id FROM onto_links WHERE src = ? AND relation_id = ? AND dst = ?",
            &[src, i(rid), dst],
        )?
        .first()
        .and_then(|r| num(r, "id"))
        .ok_or_else(|| PyError::new("RuntimeError", "it wasn't saved: try again"))?;
        let col = if named_src { "src_word" } else { "dst_word" };
        // a word said of the other end stays when it still fits this one
        let keep = objs(
            db,
            "SELECT src_word, dst_word FROM tie_words WHERE link_id = ?",
            &[i(id)],
        )?
        .first()
        .map(|r| text(r, if named_src { "dst_word" } else { "src_word" }).to_string())
        .filter(|o| match (known(o), w) {
            (Some(o), Some(w)) => o.up == w.up.map(|u| -u) && o.relation == w.relation,
            _ => false,
        });
        let other_col = if named_src { "dst_word" } else { "src_word" };
        db.execute(
            &format!(
                "INSERT INTO tie_words(link_id, {col}, {other_col}) VALUES (?, ?, ?) \
                 ON CONFLICT(link_id) DO UPDATE SET {col} = excluded.{col}, {other_col} = excluded.{other_col}"
            ),
            &[i(id), t(&said), opt_t(keep.as_deref())],
        )?;
        // the owner said so: an old "no" to this doesn't stand
        db.execute(
            "DELETE FROM tie_answers WHERE relation = ? AND ((src = ? AND dst = ?) OR (src = ? AND dst = ?))",
            &[t(relation), i(a), i(b), i(b), i(a)],
        )?;
        Ok(id)
    })
}

/// A relationship taken away. What it was, to put it back: `{person, other, word}`.
pub fn untie(st: &Store, id: i64) -> Result<Value> {
    let gone = || lookup_error("that relationship isn't there any more");
    let x = ties(st)?
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(gone)?;
    let names = names(st)?;
    let name = |v: i64| names.get(&v).cloned().unwrap_or_default();
    in_txn(st, |db| {
        db.execute("DELETE FROM onto_links WHERE id = ?", &[i(id)])?;
        Ok(())
    })?;
    // said the way the owner said it
    let src = x.src_word.is_some() || x.dst_word.is_none();
    let (who, other) = if src { (x.dst, x.src) } else { (x.src, x.dst) };
    Ok(json!({"person": name(who), "other": name(other), "word": x.word(src)}))
}

fn names(st: &Store) -> Result<HashMap<i64, String>> {
    Ok(all(st, "SELECT id, name FROM voices", &[])?
        .iter()
        .filter_map(|r| Some((num(r, "id")?, text(r, "name").to_string())))
        .collect())
}

/// Something that follows from what the owner said: `src` is likely `relation` to `dst`.
struct Maybe {
    src: i64,
    relation: &'static str,
    dst: i64,
    word: String,
    why: String,
}

const MOST_ASKED: usize = 12;

fn maybes(st: &Store, ties: &[Tie], names: &HashMap<i64, String>) -> Result<Vec<Maybe>> {
    let mut no: HashSet<(i64, String, i64)> = HashSet::new();
    if schema::here(st)? {
        for r in all(st, "SELECT src, relation, dst FROM tie_answers", &[])? {
            if let (Some(a), Some(b)) = (num(&r, "src"), num(&r, "dst")) {
                no.insert((a, text(&r, "relation").to_string(), b));
            }
        }
    }
    let family = |a: i64, b: i64| {
        ties.iter().any(|x| {
            is_family(&x.relation) && ((x.src, x.dst) == (a, b) || (x.src, x.dst) == (b, a))
        })
    };
    let parents: Vec<&Tie> = ties.iter().filter(|x| x.relation == "parent_of").collect();
    // the word they go by with another child (mother), else parent
    let as_parent = |p: i64| {
        parents
            .iter()
            .filter(|x| x.src == p)
            .find_map(|x| x.src_word.clone())
            .unwrap_or_else(|| "parent".into())
    };
    let name = |v: i64| names.get(&v).cloned().unwrap_or_default();
    let mut out: Vec<Maybe> = Vec::new();
    let mut ask = |m: Maybe| {
        let said = |a: i64, b: i64| no.contains(&(a, m.relation.to_string(), b));
        let again =
            |x: &Maybe| (x.src, x.dst) == (m.src, m.dst) || (x.src, x.dst) == (m.dst, m.src);
        if m.src == m.dst
            || family(m.src, m.dst)
            || said(m.src, m.dst)
            || (m.relation == "sibling_of" && said(m.dst, m.src))
            || out.iter().any(again)
        {
            return;
        }
        out.push(m);
    };
    for x in &parents {
        for y in ties {
            match y.relation.as_str() {
                // the other child of theirs
                "sibling_of" if y.src == x.dst || y.dst == x.dst => {
                    let kid = if y.src == x.dst { y.dst } else { y.src };
                    ask(Maybe {
                        src: x.src,
                        relation: "parent_of",
                        dst: kid,
                        word: as_parent(x.src),
                        why: format!(
                            "{} is a parent of {}, {}’s sibling",
                            name(x.src),
                            name(x.dst),
                            name(kid)
                        ),
                    });
                }
                // their partner
                "partner_of" if y.src == x.src || y.dst == x.src => {
                    let p = if y.src == x.src { y.dst } else { y.src };
                    ask(Maybe {
                        src: p,
                        relation: "parent_of",
                        dst: x.dst,
                        word: as_parent(p),
                        why: format!(
                            "{} is the partner of {}, {}’s parent",
                            name(p),
                            name(x.src),
                            name(x.dst)
                        ),
                    });
                }
                "parent_of" if y.src == x.src && y.dst > x.dst => ask(Maybe {
                    src: x.dst,
                    relation: "sibling_of",
                    dst: y.dst,
                    word: "sibling".into(),
                    why: format!("{} is a parent of both", name(x.src)),
                }),
                _ => {}
            }
        }
    }
    out.truncate(MOST_ASKED);
    Ok(out)
}

/// The owner says no: not asked again.
pub fn never(st: &Store, src: &str, relation: &str, dst: &str) -> Result<()> {
    if !is_family(relation) {
        return Err(value_error("relation: parent_of or sibling_of"));
    }
    let names = names(st)?;
    let find = |n: &str| {
        names
            .iter()
            .find(|(_, x)| x.to_lowercase() == n.trim().to_lowercase())
            .map(|(id, _)| *id)
            .ok_or_else(|| lookup_error(format!("there's no one called {} in People", n.trim())))
    };
    let (a, b) = (find(src)?, find(dst)?);
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "INSERT OR IGNORE INTO tie_answers(src, relation, dst, at) VALUES (?, ?, ?, ?)",
            &[i(a), t(relation), i(b), Py::Float(now())],
        )?;
        Ok(())
    })
}

/// The people who are related and how, what might follow, and the words to pick from. `only`: one person's.
pub fn read(st: &Store, me: &[i64], only: Option<&str>) -> Result<Value> {
    let ties = ties(st)?;
    let names = names(st)?;
    let one = match only {
        None => None,
        Some(n) => Some(
            names
                .iter()
                .find(|(_, x)| x.to_lowercase() == n.trim().to_lowercase())
                .map(|(id, _)| *id)
                .ok_or_else(|| {
                    lookup_error(format!("there's no one called {} in People", n.trim()))
                })?,
        ),
    };
    let name = |v: i64| names.get(&v).cloned().unwrap_or_default();
    let mut papers: HashMap<i64, i64> = HashMap::new();
    if schema::here(st)? {
        for r in all(
            st,
            "SELECT p.voice_id, COUNT(*) AS n FROM resource_people p JOIN papers x ON x.resource_id = p.resource_id \
             WHERE x.state = 'filed' GROUP BY p.voice_id",
            &[],
        )? {
            if let (Some(v), Some(n)) = (num(&r, "voice_id"), num(&r, "n")) {
                papers.insert(v, n);
            }
        }
    }
    let shown: Vec<&Tie> = ties
        .iter()
        .filter(|x| one.is_none_or(|p| x.src == p || x.dst == p))
        .collect();
    let mut ids: Vec<i64> = shown.iter().flat_map(|x| [x.src, x.dst]).collect();
    ids.extend(one);
    if one.is_none() && !shown.is_empty() {
        ids.extend(
            me.iter()
                .copied()
                .filter(|m| shown.iter().any(|x| x.src == *m || x.dst == *m)),
        );
    }
    ids.sort_unstable();
    ids.dedup();
    let people: Vec<Value> = ids
        .iter()
        .map(|v| {
            json!({"id": v, "name": name(*v), "me": me.contains(v), "documents": papers.get(v).copied().unwrap_or(0)})
        })
        .collect();
    let rows: Vec<Value> = shown
        .iter()
        .map(|x| {
            json!({
                "id": x.id, "relation": x.relation, "family": is_family(&x.relation), "up": x.up(),
                "src": x.src, "src_name": name(x.src), "src_word": x.word(true),
                "dst": x.dst, "dst_name": name(x.dst), "dst_word": x.word(false),
            })
        })
        .collect();
    let maybe: Vec<Value> = maybes(st, &ties, &names)?
        .iter()
        .filter(|m| one.is_none_or(|p| m.src == p || m.dst == p))
        .map(|m| {
            json!({
                "person": name(m.dst), "other": name(m.src), "word": m.word, "relation": m.relation, "why": m.why,
            })
        })
        .collect();
    Ok(json!({
        "me": me.iter().find_map(|m| names.get(m)),
        "people": people, "ties": rows, "maybe": maybe,
        "words": words::WORDS.iter().map(|w| w.word).collect::<Vec<_>>(),
    }))
}
