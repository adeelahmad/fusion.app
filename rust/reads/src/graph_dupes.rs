//! pytts/graph_dupes.py: possible duplicates (one thing under two names), found without a model:
//! blocking rules B1-B8 choose which names are compared, Jaro-Winkler and shared context (the
//! recordings both are in, the things both link to) score them, and each pair gets a tier (A: the
//! same name written differently, B: very alike and sharing something, C: alike, or a rare short
//! name that fits several longer ones). Nothing is merged by finding pairs: you say same or
//! different.

use std::collections::{BTreeSet, HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::Result;
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::graph::{self as G, pstr};
use crate::py::{dict, int, s, str_or_empty};

pub const RARE_TOKEN_MAX: usize = 20;
pub const SIMILAR_MIN: f64 = 0.88;
pub const TIER_B_SIMILARITY: f64 = 0.95;
pub const TIER_C_SIMILARITY: f64 = 0.93;
const STOP: [&str; 15] = [
    "of", "the", "and", "for", "in", "on", "at", "to", "a", "an", "de", "ka", "ki", "ke", "se",
];
const DATE_EXTRA: [&str; 22] = [
    "mon", "tue", "tues", "wed", "thu", "thur", "thurs", "fri", "sat", "sun", "jan", "feb", "mar",
    "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec",
];
pub const RULES: [(&str, &str); 8] = [
    ("B1", "the same letters (spacing, case and accents aside)"),
    ("B2", "the same uncommon first word"),
    ("B3", "the same uncommon last word"),
    ("B4", "one is the other's initials"),
    ("B5", "the same first four letters, and alike"),
    ("B6", "the same first three letters, and alike"),
    ("B7", "the same last four letters, and alike"),
    ("B8", "one's name or other name is the other's"),
];

fn rules_py() -> Py {
    let mut d = Dict::new();
    for (k, v) in RULES {
        set(&mut d, k, s(v));
    }
    Py::Dict(d)
}

/// `_norm(name)`: lower case, accents off, the words (letters and digits) one space apart.
pub fn norm(name: &str) -> String {
    let t = pycompat::nfkd(&pycompat::lower(name));
    let t: String = t.chars().filter(|c| pycompat::combining(*c) == 0).collect();
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in t.chars() {
        if pycompat::is_alnum(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words.join(" ")
}

/// `jaro_winkler(a, b, p)`.
pub fn jaro_winkler(a: &str, b: &str, p: f64) -> f64 {
    if a == b {
        return if a.is_empty() { 0.0 } else { 1.0 };
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (la, lb) = (a.len(), b.len());
    if la == 0 || lb == 0 {
        return 0.0;
    }
    let rng = (la.max(lb) / 2).saturating_sub(1);
    let (mut am, mut bm) = (vec![false; la], vec![false; lb]);
    let mut m = 0usize;
    for (x, ch) in a.iter().enumerate() {
        let (lo, hi) = (x.saturating_sub(rng), lb.min(x + rng + 1));
        for y in lo..hi {
            if !bm[y] && b[y] == *ch {
                am[x] = true;
                bm[y] = true;
                m += 1;
                break;
            }
        }
    }
    if m == 0 {
        return 0.0;
    }
    let (mut k, mut t) = (0usize, 0usize);
    for x in 0..la {
        if am[x] {
            while !bm[k] {
                k += 1;
            }
            if a[x] != b[k] {
                t += 1;
            }
            k += 1;
        }
    }
    let mf = m as f64;
    let jaro = (mf / la as f64 + mf / lb as f64 + (mf - t as f64 / 2.0) / mf) / 3.0;
    let mut prefix = 0usize;
    for (x, y) in a.iter().take(4).zip(b.iter().take(4)) {
        if x != y {
            break;
        }
        prefix += 1;
    }
    jaro + prefix as f64 * p * (1.0 - jaro)
}

struct Name {
    id: i64,
    name: String,
    typ: String,
    voice: bool,
    norm: String,
    compact: String,
    tokens: Vec<String>,
    first: String,
    last: String,
    initials: String,
    initials_ns: String,
    numbers: Vec<String>,
    keys: Vec<String>,
}

fn has_digit(t: &str) -> bool {
    t.chars().any(pycompat::is_decimal)
}

impl Name {
    fn new(row: &Dict, aliases: &[String]) -> Name {
        let name = str_or_empty(at(row, "name"));
        let n = norm(&name);
        let tokens: Vec<String> = n.split_whitespace().map(str::to_string).collect();
        let first = tokens.first().cloned().unwrap_or_default();
        let last = tokens.last().cloned().unwrap_or_default();
        let ini = |skip: bool| -> String {
            tokens
                .iter()
                .filter(|t| !(skip && STOP.contains(&t.as_str())))
                .filter_map(|t| t.chars().next())
                .collect()
        };
        let numbers: Vec<String> = tokens
            .iter()
            .filter(|t| has_digit(t))
            .cloned()
            .collect::<BTreeSet<String>>()
            .into_iter()
            .collect();
        let mut keys = vec![n.clone()];
        for a in aliases {
            let k = norm(a);
            if !k.is_empty() && !keys.contains(&k) {
                keys.push(k);
            }
        }
        Name {
            id: i(at(row, "id")).unwrap_or(0),
            typ: pstr(at(row, "type")),
            voice: at(row, "voice_id").truthy(),
            compact: n.replace(' ', ""),
            initials: ini(false),
            initials_ns: ini(true),
            name,
            norm: n,
            tokens,
            first,
            last,
            numbers,
            keys,
        }
    }

    fn token_set(&self) -> HashSet<&str> {
        self.tokens.iter().map(String::as_str).collect()
    }
}

fn junk(name: &str, n: &str, listed: &HashSet<String>) -> bool {
    let stripped = pycompat::strip(name);
    let low = pycompat::lower(stripped);
    if stripped.chars().count() <= 2
        || n.is_empty()
        || listed.contains(&low)
        || G::TYPE_WORDS.contains(&low.as_str())
        || G::CALENDAR.contains(&low.as_str())
    {
        return true;
    }
    let toks: Vec<&str> = n.split_whitespace().collect();
    let date_like = |t: &str| {
        let digits: String = t.chars().take_while(|c| pycompat::is_decimal(*c)).collect();
        let rest = &t[digits.len()..];
        (!digits.is_empty() && matches!(rest, "" | "st" | "nd" | "rd" | "th"))
            || G::CALENDAR.contains(&t)
            || DATE_EXTRA.contains(&t)
    };
    // a date ("Nov 18", "2026")
    toks.iter().any(|t| has_digit(t)) && toks.iter().all(|t| date_like(t))
}

type Cond<'a> = dyn Fn(&Name, &Name) -> bool + 'a;
/// A pair found: ids, tier, rules, score, ...
type Found<'a> = (
    i64,
    i64,
    &'a str,
    Vec<&'a str>,
    f64,
    usize,
    usize,
    &'a str,
    Option<usize>,
    bool,
);

/// `compute(store, owner_names)`: the pairs found again; decisions already made stay, open pairs
/// are replaced.
pub fn compute(st: &Store, owner_names: &[String]) -> Result<Py> {
    G::ensure(st)?;
    let listed: HashSet<String> = G::hidden_names(st)?
        .iter()
        .map(|n| pycompat::lower(pycompat::strip(n)))
        .collect();
    let owners: HashSet<String> = owner_names
        .iter()
        .map(|o| G::owner_key(o))
        .filter(|o| !o.is_empty())
        .collect();
    let rows = db::all(
        st,
        "SELECT id, name, type, voice_id FROM kg_entities WHERE hidden = 0 AND type != 'Date' \
         ORDER BY id LIMIT 60000",
        &[],
    )?;
    let mut aliases: HashMap<i64, Vec<String>> = HashMap::new();
    for r in db::all(st, "SELECT entity_id, alias FROM kg_aliases", &[])? {
        aliases
            .entry(i(at(&r, "entity_id")).unwrap_or(0))
            .or_default()
            .push(str_or_empty(at(&r, "alias")));
    }
    let mut ents: IndexMap<i64, Name> = IndexMap::new();
    for r in &rows {
        let name = str_or_empty(at(r, "name"));
        if junk(&name, &norm(&name), &listed) {
            continue;
        }
        let id = i(at(r, "id")).unwrap_or(0);
        ents.insert(
            id,
            Name::new(r, aliases.get(&id).map_or(&[][..], Vec::as_slice)),
        );
    }
    let mut names_with: HashMap<String, usize> = HashMap::new();
    for e in ents.values() {
        for t in e.token_set() {
            *names_with.entry(t.to_string()).or_insert(0) += 1;
        }
    }
    let mut pairs: IndexMap<(i64, i64), BTreeSet<&'static str>> = IndexMap::new();
    let add = |pairs: &mut IndexMap<(i64, i64), BTreeSet<&'static str>>,
               a: i64,
               b: i64,
               rule: &'static str| {
        if a == b {
            return;
        }
        let k = if a < b { (a, b) } else { (b, a) };
        pairs.entry(k).or_default().insert(rule);
    };
    let list: Vec<&Name> = ents.values().collect();
    let blocks = |pairs: &mut IndexMap<(i64, i64), BTreeSet<&'static str>>,
                  keyf: &dyn Fn(&Name) -> String,
                  rule: &'static str,
                  cond: Option<&Cond<'_>>| {
        let mut groups: IndexMap<String, Vec<&Name>> = IndexMap::new();
        for e in &list {
            let k = keyf(e);
            if !k.is_empty() {
                groups.entry(k).or_default().push(e);
            }
        }
        for g in groups.values() {
            if g.len() < 2 || g.len() > 300 {
                continue;
            }
            for x in 0..g.len() {
                for y in x + 1..g.len() {
                    if cond.is_none_or(|c| c(g[x], g[y])) {
                        add(pairs, g[x].id, g[y].id, rule);
                    }
                }
            }
        }
    };
    let mut by_key: IndexMap<&str, Vec<&Name>> = IndexMap::new();
    for e in &list {
        for k in &e.keys {
            by_key.entry(k.as_str()).or_default().push(e);
        }
    }
    for g in by_key.values() {
        for x in 0..g.len() {
            for y in x + 1..g.len() {
                add(&mut pairs, g[x].id, g[y].id, "B8");
            }
        }
    }
    let rare = |t: &str| names_with.get(t).copied().unwrap_or(0) <= RARE_TOKEN_MAX;
    let head = |e: &Name, n: usize| -> String {
        if e.compact.chars().count() >= n {
            e.compact.chars().take(n).collect()
        } else {
            String::new()
        }
    };
    let alike = |a: &Name, b: &Name| jaro_winkler(&a.norm, &b.norm, 0.1) >= SIMILAR_MIN;
    blocks(&mut pairs, &|e| e.compact.clone(), "B1", None);
    blocks(
        &mut pairs,
        &|e| {
            if rare(&e.first) {
                e.first.clone()
            } else {
                String::new()
            }
        },
        "B2",
        None,
    );
    blocks(
        &mut pairs,
        &|e| {
            if rare(&e.last) {
                e.last.clone()
            } else {
                String::new()
            }
        },
        "B3",
        None,
    );
    blocks(&mut pairs, &|e| head(e, 4), "B5", Some(&alike));
    blocks(&mut pairs, &|e| head(e, 3), "B6", Some(&alike));
    blocks(
        &mut pairs,
        &|e| {
            let c: Vec<char> = e.compact.chars().collect();
            if c.len() >= 4 {
                c[c.len() - 4..].iter().collect()
            } else {
                String::new()
            }
        },
        "B7",
        Some(&alike),
    );
    let mut singles: IndexMap<&str, Vec<&Name>> = IndexMap::new();
    for e in &list {
        if e.tokens.len() == 1 && e.compact.chars().count() >= 2 {
            singles.entry(e.compact.as_str()).or_default().push(e);
        }
    }
    let mut initials_of: HashMap<i64, HashSet<i64>> = HashMap::new();
    for e in &list {
        if e.tokens.len() >= 2 {
            let mut inis = vec![e.initials.as_str()];
            if e.initials_ns != e.initials {
                inis.push(e.initials_ns.as_str());
            }
            for ini in inis {
                for sn in singles.get(ini).into_iter().flatten() {
                    add(&mut pairs, sn.id, e.id, "B4");
                    initials_of.entry(sn.id).or_default().insert(e.id);
                }
            }
        }
    }
    // context: things each links to (not the owner), recordings each is in
    let mut links: HashMap<i64, HashSet<i64>> = HashMap::new();
    for r in db::all(
        st,
        "SELECT src, dst FROM kg_relations WHERE hidden = 0",
        &[],
    )? {
        let (a, b) = (i(at(&r, "src")).unwrap_or(0), i(at(&r, "dst")).unwrap_or(0));
        if a != b {
            links.entry(a).or_default().insert(b);
            links.entry(b).or_default().insert(a);
        }
    }
    let owner_ids: HashSet<i64> = ents
        .values()
        .filter(|e| !owners.is_empty() && owners.contains(&G::owner_key(&e.name)))
        .map(|e| e.id)
        .collect();
    let mut recs: HashMap<i64, HashSet<i64>> = HashMap::new();
    for r in db::all(
        st,
        "SELECT DISTINCT entity_id, media_id FROM kg_evidence WHERE entity_id IS NOT NULL",
        &[],
    )? {
        recs.entry(i(at(&r, "entity_id")).unwrap_or(0))
            .or_default()
            .extend(i(at(&r, "media_id")));
    }
    let mut by_token: HashMap<&str, HashSet<i64>> = HashMap::new();
    for e in &list {
        for t in e.token_set() {
            by_token.entry(t).or_default().insert(e.id);
        }
    }
    let longer = |sn: &Name| -> usize {
        let mine = sn.token_set();
        by_token.get(sn.first.as_str()).map_or(0, |cands| {
            cands
                .iter()
                .filter(|c| {
                    let o = &ents[*c];
                    o.tokens.len() > sn.tokens.len() && mine.is_subset(&o.token_set())
                })
                .count()
        })
    };
    let empty = HashSet::new();
    let mut found: Vec<Found<'_>> = Vec::new();
    for (&(a_id, b_id), rules) in &pairs {
        let (a, b) = (&ents[&a_id], &ents[&b_id]);
        if a.voice && b.voice {
            continue; // two voices: the People page merges voices
        }
        if !a.numbers.is_empty() && !b.numbers.is_empty() && a.numbers != b.numbers {
            continue;
        }
        let sim = jaro_winkler(&a.norm, &b.norm, 0.1);
        let (sa, sb) = (a.token_set(), b.token_set());
        let short = if a.tokens.len() < b.tokens.len() && sa.is_subset(&sb) {
            Some(a)
        } else if b.tokens.len() < a.tokens.len() && sb.is_subset(&sa) {
            Some(b)
        } else {
            None
        };
        let b4 = rules.contains("B4");
        let ini = if b4 && a.tokens.len() == 1 {
            Some(a)
        } else if b4 {
            Some(b)
        } else {
            None
        };
        let types = if pycompat::lower(&a.typ) == pycompat::lower(&b.typ) {
            "same"
        } else if a.typ == "Other" || b.typ == "Other" {
            "unknown"
        } else {
            "conflict"
        };
        let la: HashSet<i64> = links
            .get(&a.id)
            .unwrap_or(&empty)
            .iter()
            .copied()
            .filter(|x| !owner_ids.contains(x) && *x != b.id)
            .collect();
        let nb = links
            .get(&b.id)
            .unwrap_or(&empty)
            .iter()
            .filter(|x| !owner_ids.contains(*x) && **x != a.id && la.contains(*x))
            .count();
        let docs = recs
            .get(&a.id)
            .unwrap_or(&empty)
            .intersection(recs.get(&b.id).unwrap_or(&empty))
            .count();
        let people = a.typ == "Person" && b.typ == "Person";
        let short_n = short.map(&longer);
        let ini_n = ini.map(|x| initials_of.get(&x.id).map_or(0, HashSet::len));
        let rare_short = short.or(ini).is_some_and(|x| rare(&x.first));
        let tier = if rules.contains("B1") || rules.contains("B8") {
            Some("A")
        } else if (sim >= TIER_B_SIMILARITY || short_n == Some(1) || ini_n == Some(1))
            && (nb > 0 || docs > 0)
        {
            Some("B")
        } else if sim >= TIER_C_SIMILARITY
            || (people && sim >= SIMILAR_MIN)
            || ((short_n.unwrap_or(0) >= 2 || ini_n.unwrap_or(0) >= 2) && rare_short)
        {
            Some("C")
        } else {
            None
        };
        let Some(tier) = tier else { continue };
        let several = if rare_short {
            if short_n.unwrap_or(0) >= 2 {
                short_n
            } else if ini_n.unwrap_or(0) >= 2 {
                ini_n
            } else {
                None
            }
        } else {
            None
        };
        found.push((
            a.id,
            b.id,
            tier,
            rules.iter().copied().collect(),
            sim,
            docs,
            nb,
            types,
            several,
            people,
        ));
    }
    let old: HashSet<(i64, i64)> =
        db::all(st, "SELECT a, b FROM kg_pairs WHERE state != 'open'", &[])?
            .iter()
            .filter_map(|r| Some((i(at(r, "a"))?, i(at(r, "b"))?)))
            .collect();
    db::exec(st, "DELETE FROM kg_pairs WHERE state = 'open'", &[])?;
    let t = G::now();
    let mut rows_in: Vec<Vec<Py>> = Vec::new();
    let mut tiers: IndexMap<&str, i64> = [("A", 0), ("B", 0), ("C", 0)].into_iter().collect();
    for (a, b, tier, rules, sim, docs, nb, types, several, people) in &found {
        if old.contains(&(*a, *b)) {
            continue;
        }
        *tiers.entry(tier).or_insert(0) += 1;
        let strength = match *tier {
            "A" => "strong",
            "B" => "possible",
            _ => "weak",
        };
        rows_in.push(vec![
            int(*a),
            int(*b),
            s(strength),
            s(why(rules, *sim, *docs, *nb, types, *several)),
            Py::Float(t),
            s(*tier),
            s(db::dumps(&crate::py::strs(rules))),
            Py::Float(pycompat::round_float(*sim, 4)),
            int(*docs as i64),
            int(*nb as i64),
            s(*types),
            several.map_or(Py::None, |x| int(x as i64)),
            int(i64::from(*people)),
        ]);
    }
    db::many(
        st,
        "INSERT OR IGNORE INTO kg_pairs(a, b, strength, why, state, created, tier, rules, sim, shared_docs, shared_links, \
         types, several, people) VALUES (?, ?, ?, ?, 'open', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &rows_in,
    )?;
    db::exec(
        st,
        "INSERT INTO kg_meta(key, value) VALUES ('pairs_at', ?) ON CONFLICT(key) DO UPDATE SET \
         value = excluded.value",
        &[s(pycompat::float_repr(t))],
    )?;
    db::commit(st)?;
    let mut td = Dict::new();
    for (k, v) in &tiers {
        set(&mut td, k, int(*v));
    }
    Ok(dict([
        ("found", int(rows_in.len() as i64)),
        ("tiers", Py::Dict(td)),
        ("compared", int(pairs.len() as i64)),
        ("names", int(ents.len() as i64)),
    ]))
}

/// `_why(rules, sim, docs, nb, types, several)`.
fn why(
    rules: &[&str],
    sim: f64,
    docs: usize,
    nb: usize,
    types: &str,
    several: Option<usize>,
) -> String {
    let mut parts: Vec<String> = rules
        .iter()
        .filter_map(|r| {
            RULES
                .iter()
                .find(|(k, _)| k == r)
                .map(|(_, v)| (*v).to_string())
        })
        .take(2)
        .collect();
    parts.push(format!("{}% alike", (sim * 100.0).round_ties_even() as i64));
    if docs > 0 {
        parts.push(format!(
            "both in {docs} recording{}",
            if docs != 1 { "s" } else { "" }
        ));
    }
    if nb > 0 {
        parts.push(format!(
            "both linked to {nb} thing{}",
            if nb != 1 { "s" } else { "" }
        ));
    }
    if let Some(n) = several.filter(|n| *n != 0) {
        parts.push(format!("could be any of {n} longer names"));
    }
    if types == "conflict" {
        parts.push("types differ".into());
    }
    parts.join("; ")
}

/// `listing(store, section, state, page, per)`: one page of pairs, tier A first.
pub fn listing(st: &Store, section: &str, state: &str, page: i64, per: i64) -> Result<Py> {
    G::ensure(st)?;
    let people = i64::from(section == "people");
    let w = "p.state = ? AND COALESCE(p.people, 0) = ?";
    let total = db::one(
        st,
        &format!("SELECT COUNT(*) AS n FROM kg_pairs p WHERE {w}"),
        &[s(state), int(people)],
    )?
    .map_or(Py::None, |r| at(&r, "n").clone());
    let mut tiers = Dict::new();
    for r in db::all(
        st,
        &format!("SELECT p.tier, COUNT(*) AS n FROM kg_pairs p WHERE {w} GROUP BY p.tier"),
        &[s(state), int(people)],
    )? {
        let k = if at(&r, "tier").truthy() {
            at(&r, "tier").clone()
        } else {
            s("?")
        };
        tiers.insert(k, at(&r, "n").clone());
    }
    let mut rows = db::all(
        st,
        &format!(
            "SELECT p.a, p.b, p.tier, p.rules, p.sim, p.shared_docs, p.shared_links, p.types, p.several, p.why, p.strength, \
             p.state, p.decided, ea.name AS a_name, ea.type AS a_type, ea.voice_id AS a_voice, eb.name AS b_name, \
             eb.type AS b_type, eb.voice_id AS b_voice, \
             (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.a) AS a_mentions, \
             (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.b) AS b_mentions FROM kg_pairs p \
             JOIN kg_entities ea ON ea.id = p.a JOIN kg_entities eb ON eb.id = p.b \
             WHERE {w} ORDER BY COALESCE(p.tier, 'Z'), p.sim DESC, p.a LIMIT ? OFFSET ?"
        ),
        &[s(state), int(people), int(per), int(0.max(page - 1) * per)],
    )?;
    for r in &mut rows {
        let text = if at(r, "rules").truthy() {
            pstr(at(r, "rules"))
        } else {
            "[]".into()
        };
        let rules = pycompat::json_loads(&text).unwrap_or(Py::List(Vec::new()));
        set(r, "rules", rules);
        for side in ["a", "b"] {
            let voice = at(r, &format!("{side}_voice")).clone();
            let nid = if voice.truthy() {
                format!("v{}", pstr(&voice))
            } else {
                format!("e{}", pstr(at(r, side)))
            };
            set(r, &format!("{side}_node"), s(nid));
        }
    }
    let computed = match db::one(st, "SELECT value FROM kg_meta WHERE key = 'pairs_at'", &[])? {
        Some(r) => Py::Float(
            crate::py::py_float(at(&r, "value"))
                .map_err(|e| fusion_config::PyError::new("ValueError", e))?,
        ),
        None => Py::None,
    };
    let decided = db::one(
        st,
        "SELECT COUNT(*) AS n FROM kg_pairs WHERE state != 'open'",
        &[],
    )?
    .map_or(Py::None, |r| at(&r, "n").clone());
    Ok(dict([
        ("pairs", Py::List(rows.into_iter().map(Py::Dict).collect())),
        ("total", total),
        ("tiers", Py::Dict(tiers)),
        ("page", int(page)),
        ("per", int(per)),
        ("computed", computed),
        ("decided", decided),
        ("rules", rules_py()),
    ]))
}

const PAIR_COLS: [&str; 15] = [
    "a",
    "b",
    "strength",
    "why",
    "state",
    "created",
    "tier",
    "rules",
    "sim",
    "shared_docs",
    "shared_links",
    "types",
    "several",
    "people",
    "decided",
];

/// `decide(store, a, b, action, keep)`: same (the other merged into `keep`, undoable) or different
/// (not asked again).
pub fn decide(st: &Store, a: i64, b: i64, action: &str, keep: Option<i64>) -> Result<Py> {
    decide_as(st, a, b, action, keep, "you said they're the same")
}

/// `decide` with the merge logged under `rule` (the name review's "AI review: the same").
pub fn decide_as(
    st: &Store,
    a: i64,
    b: i64,
    action: &str,
    keep: Option<i64>,
    rule: &str,
) -> Result<Py> {
    let (a, b) = (a.min(b), a.max(b));
    let t = G::now();
    let same = matches!(action, "same" | "merge");
    if same {
        let keep = keep.filter(|k| *k == a || *k == b).unwrap_or(a);
        let mut row = db::one(
            st,
            "SELECT * FROM kg_pairs WHERE a = ? AND b = ?",
            &[int(a), int(b)],
        )?
        .unwrap_or_else(|| {
            let mut d = Dict::new();
            set(&mut d, "a", int(a));
            set(&mut d, "b", int(b));
            d
        });
        crate::graph_edit::merge(st, keep, &[if keep == a { b } else { a }], rule)?;
        set(&mut row, "state", s("same"));
        set(&mut row, "decided", Py::Float(t));
        let cols: Vec<(String, Py)> = row
            .iter()
            .filter(|(c, _)| c.str_value().is_some_and(|c| PAIR_COLS.contains(&c)))
            .map(|(c, v)| (pstr(c), v.clone()))
            .collect();
        db::exec(
            st,
            &format!(
                "INSERT OR REPLACE INTO kg_pairs({}) VALUES ({})",
                cols.iter()
                    .map(|(c, _)| c.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                vec!["?"; cols.len()].join(", ")
            ),
            &cols.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(),
        )?;
    } else if matches!(action, "different" | "dismiss") {
        db::exec(
            st,
            "UPDATE kg_pairs SET state = 'dismissed', decided = ? WHERE a = ? AND b = ?",
            &[Py::Float(t), int(a), int(b)],
        )?;
    } else {
        return Err(db::value_error("same or different"));
    }
    db::commit(st)?;
    Ok(dict([
        ("a", int(a)),
        ("b", int(b)),
        ("state", s(if same { "same" } else { "dismissed" })),
    ]))
}

/// `undo_last(store)`: the last decision taken back (a "different" is asked again; a "same" is
/// un-merged); None when there's none.
pub fn undo_last(st: &Store) -> Result<Option<Py>> {
    let Some(last) = db::one(
        st,
        "SELECT a, b, state FROM kg_pairs WHERE state != 'open' AND decided IS NOT NULL \
         ORDER BY decided DESC LIMIT 1",
        &[],
    )?
    else {
        return Ok(None);
    };
    if at(&last, "state").str_value() == Some("same")
        && let Some(m) = db::one(
            st,
            "SELECT id FROM kg_merges WHERE kept IN (?, ?) AND undone IS NULL AND rule = \
             'you said they''re the same' ORDER BY created DESC LIMIT 1",
            &[at(&last, "a").clone(), at(&last, "b").clone()],
        )?
    {
        crate::graph_edit::undo_merge(st, i(at(&m, "id")).unwrap_or(0))?;
    }
    db::exec(
        st,
        "UPDATE kg_pairs SET state = 'open', decided = NULL WHERE a = ? AND b = ?",
        &[at(&last, "a").clone(), at(&last, "b").clone()],
    )?;
    db::commit(st)?;
    Ok(Some(dict([
        ("a", at(&last, "a").clone()),
        ("b", at(&last, "b").clone()),
        ("was", at(&last, "state").clone()),
    ])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_compared_as_the_original_compares_them() {
        assert_eq!(norm("  Café_Straße, Lahore! "), "cafe straße lahore");
        assert!((jaro_winkler("martha", "marhta", 0.1) - 0.9611111111111111).abs() < 1e-15);
        assert_eq!(jaro_winkler("", "", 0.1), 0.0);
        assert!(junk("Nov 18", &norm("Nov 18"), &HashSet::new()));
        assert!(!junk("Lahore", &norm("Lahore"), &HashSet::new()));
        assert_eq!(
            why(&["B1", "B8"], 0.875, 2, 1, "conflict", None),
            "the same letters (spacing, case and accents aside); one's name or other name is the other's; 88% alike; both in 2 recordings; both linked to 1 thing; types differ"
        );
    }
}
