//! A file looked at: what it is, whose, and what it says, kept as a suggestion that waits for the owner. By rules, on
//! this computer; nothing is filed by itself, and a file the owner left out isn't brought up again.

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use serde_json::{Value, json};

use crate::cues;
use crate::setup::Setup;
use crate::store::{all, i, in_txn, num, put_fields, put_people, t, text, today};
use crate::{hidden, schema};

/// What the rules make of a file, with the people it seems to be about.
pub struct Guess {
    pub kind: String,
    pub section: String,
    pub kind_name: String,
    pub section_name: String,
    /// One of the owner's own kinds.
    pub own: bool,
    pub fields: Vec<cues::Value>,
    /// (voice id, name)
    pub people: Vec<(i64, String)>,
    /// The names on it that are nobody in People yet.
    pub unknown: Vec<String>,
    pub why: String,
    score: f64,
    /// Someone other than the owner is named on it.
    others: bool,
}

/// Kinds of file that can be a document.
const KINDS: [&str; 3] = ["document", "email", "image"];
/// Types that come by the dozen: brought up only when they're somebody else's (a child's school invoice).
const EVERYDAY: [&str; 5] = ["bill", "invoice", "receipt", "booking", "warranty"];
/// An email says "your passport" in passing: its own words must say more.
const EMAIL_ENOUGH: f64 = 1.5;
/// Who a suggestion is from, when the person added the file as a document.
const ADDED: &str = "added";
const MOST_PEOPLE: usize = 4;

/// A file's name, kind and words (its pages, its body, what was read off a picture).
fn words(st: &Store, id: i64) -> Result<Option<(String, String, String)>> {
    if !fusion_resources::schema::here(st)?.present() {
        return Ok(None);
    }
    let r = all(
        st,
        "SELECT kind, COALESCE(name, '') AS name, COALESCE(title, '') AS title FROM resources WHERE id = ?",
        &[i(id)],
    )?;
    let Some(r) = r.first() else { return Ok(None) };
    let has_text = !all(
        st,
        "SELECT name FROM sqlite_master WHERE name = 'resource_text'",
        &[],
    )?
    .is_empty();
    let mut body = String::new();
    if has_text {
        for l in all(
            st,
            "SELECT text FROM resource_text WHERE resource_id = ? AND kind IN ('page', 'body', 'ocr', 'cell', 'subject') \
             ORDER BY kind = 'subject' DESC, COALESCE(page, 0), COALESCE(t0, 0), id LIMIT 300",
            &[i(id)],
        )? {
            body.push_str(text(&l, "text"));
            body.push('\n');
            if body.len() > 24_000 {
                break;
            }
        }
    }
    let kind = text(r, "kind").to_string();
    // an email's name is its subject
    let name = if kind == "email" || text(r, "name").is_empty() {
        text(r, "title")
    } else {
        text(r, "name")
    };
    Ok(Some((kind, name.to_string(), body)))
}

fn tokens(name: &str) -> Vec<String> {
    name.split('(')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty() && !["mr", "mrs", "ms", "miss", "dr", "master"].contains(w))
        .map(str::to_string)
        .collect()
}

/// Everyone in People with a name of their own ("Speaker 3" is nobody yet).
fn everyone(st: &Store) -> Result<Vec<(i64, String, Vec<String>)>> {
    Ok(all(
        st,
        "SELECT id, name FROM voices WHERE COALESCE(auto, 0) = 0 ORDER BY id",
        &[],
    )?
    .iter()
    .filter_map(|r| {
        let n = text(r, "name");
        let w = tokens(n);
        let nobody = w.is_empty() || (w.len() == 2 && w[0] == "speaker");
        (!nobody).then(|| Some((num(r, "id")?, n.to_string(), w)))?
    })
    .collect())
}

/// The person a name on a document is: every word of theirs in it (or the other way: "Omar" for the only Omar), the
/// closest one.
fn who<'a>(
    people: &'a [(i64, String, Vec<String>)],
    label: &str,
) -> Option<&'a (i64, String, Vec<String>)> {
    let l = tokens(label);
    if l.is_empty() {
        return None;
    }
    let full: Vec<_> = people
        .iter()
        .filter(|(_, _, w)| w.iter().all(|x| l.contains(x)))
        .collect();
    if let Some(most) = full.iter().map(|p| p.2.len()).max() {
        let best: Vec<_> = full.into_iter().filter(|p| p.2.len() == most).collect();
        return (best.len() == 1).then(|| best[0]);
    }
    let part: Vec<_> = people
        .iter()
        .filter(|(_, _, w)| l.iter().all(|x| w.contains(x)))
        .collect();
    (part.len() == 1).then(|| part[0])
}

/// What a file is and whose, without keeping it.
pub fn guess(st: &Store, id: i64, me: &[i64]) -> Result<Option<Guess>> {
    let Some((kind, name, body)) = words(st, id)? else {
        return Ok(None);
    };
    let day = today(st)?;
    let own = Setup::read(st)?;
    let Some(read) = own.recognise(&name, &body, &day) else {
        return Ok(None);
    };
    if kind == "email" && read.score < EMAIL_ENOUGH {
        return Ok(None);
    }
    let everyone = everyone(st)?;
    let mut people: Vec<(i64, String)> = Vec::new();
    let mut unknown = Vec::new();
    let add = |people: &mut Vec<(i64, String)>, p: &(i64, String, Vec<String>)| {
        if !people.iter().any(|(v, _)| *v == p.0) && people.len() < MOST_PEOPLE {
            people.push((p.0, p.1.clone()));
        }
    };
    for r in all(
        st,
        "SELECT voice_id FROM resource_people WHERE resource_id = ? AND by != 'papers'",
        &[i(id)],
    )
    .unwrap_or_default()
    {
        if let Some(p) = everyone.iter().find(|p| Some(p.0) == num(&r, "voice_id")) {
            add(&mut people, p);
        }
    }
    let mut labelled = !people.is_empty();
    for n in &read.names {
        match who(&everyone, n) {
            Some(p) => {
                labelled = true;
                add(&mut people, p);
            }
            None if tokens(n).len() >= 2 && n.chars().all(|c| !c.is_ascii_digit()) => {
                unknown.push(crate::words::title_case(n));
            }
            None => {}
        }
    }
    // its name says whose it is: "Omar passport.pdf"
    let in_name = tokens(&name.replace(['_', '-', '.'], " "));
    for p in &everyone {
        if p.2
            .iter()
            .all(|w| w.chars().count() >= 3 && in_name.contains(w))
            || (p.2.len() > 1
                && p.2[0].chars().count() >= 3
                && in_name.contains(&p.2[0])
                && everyone
                    .iter()
                    .filter(|o| o.2.first() == p.2.first())
                    .count()
                    == 1)
        {
            labelled = true;
            add(&mut people, p);
        }
    }
    if people.is_empty() && unknown.is_empty() {
        let folded = body
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for p in &everyone {
            if p.2.len() > 1 && cues::has(&folded, &p.2.join(" ")) {
                add(&mut people, p);
            }
        }
    }
    let said = read
        .because
        .iter()
        .map(|w| format!("“{w}”"))
        .collect::<Vec<_>>()
        .join(" and ");
    let named: Vec<&str> = people.iter().map(|(_, n)| n.as_str()).collect();
    let why = match (said.is_empty(), named.is_empty()) {
        (true, _) => "Its machine-readable lines say what it is".to_string(),
        (false, true) => format!("It says {said}"),
        (false, false) => format!("It says {said}, and names {}", named.join(", ")),
    };
    let others = labelled && people.iter().any(|(v, _)| !me.contains(v));
    Ok(Some(Guess {
        kind_name: own
            .kind(&read.kind)
            .map_or(String::new(), |k| k.name.clone()),
        section_name: own.section_name(&read.section).to_string(),
        kind: read.kind,
        section: read.section,
        own: read.own,
        fields: read.fields,
        people,
        unknown,
        why,
        score: read.score,
        others,
    }))
}

/// A guess as the API gives it for a file that isn't filed: hidden values left out.
pub fn guess_json(id: i64, g: &Guess) -> Value {
    json!({
        "id": id, "ref": format!("x{id}"), "state": "", "type": g.kind, "section": g.section,
        "type_name": g.kind_name, "section_name": g.section_name,
        "people": g.people.iter().map(|(_, n)| n).collect::<Vec<_>>(), "unknown": g.unknown, "why": g.why,
        "fields": g.fields.iter().map(|f| json!({
            "key": f.key, "label": f.label, "kind": f.kind, "value": if f.secret { None } else { Some(&f.value) },
            "hidden": f.secret, "sure": f.sure, "by": "rule",
        })).collect::<Vec<_>>(),
    })
}

/// The newest file of a name: its id, its kind and whether its words are in yet.
pub fn named(st: &Store, name: &str) -> Result<Option<(i64, String, bool)>> {
    if !fusion_resources::schema::here(st)?.present() {
        return Ok(None);
    }
    let rows = all(
        st,
        "SELECT id, kind FROM resources WHERE name = ? AND kind IN ('document', 'email', 'image') AND parent_id IS NULL \
         ORDER BY id DESC LIMIT 1",
        &[t(name)],
    )?;
    let Some((id, kind)) = rows
        .first()
        .and_then(|r| Some((num(r, "id")?, text(r, "kind").to_string())))
    else {
        return Ok(None);
    };
    let read = words(st, id)?.is_some_and(|(_, _, body)| !body.trim().is_empty());
    Ok(Some((id, kind, read)))
}

/// A file's fields with their values: the ones kept, else the ones read now.
pub(crate) fn values(st: &Store, id: i64) -> Result<Vec<cues::Value>> {
    if schema::here(st)? {
        let shown = hidden::shown(st, id)?;
        let rows = all(
            st,
            "SELECT id, key, label, kind, secret, sure FROM paper_fields WHERE resource_id = ? ORDER BY pos, id",
            &[i(id)],
        )?;
        if !rows.is_empty()
            || !all(
                st,
                "SELECT 1 AS x FROM papers WHERE resource_id = ?",
                &[i(id)],
            )?
            .is_empty()
        {
            return Ok(rows
                .iter()
                .filter_map(|r| {
                    let fid = num(r, "id")?;
                    Some(cues::Value {
                        key: text(r, "key").into(),
                        label: text(r, "label").into(),
                        kind: text(r, "kind").into(),
                        value: shown.iter().find(|(x, _)| *x == fid)?.1.clone(),
                        secret: num(r, "secret") == Some(1),
                        sure: num(r, "sure") != Some(0),
                    })
                })
                .collect());
        }
    }
    let Some((_, name, body)) = words(st, id)? else {
        return Ok(Vec::new());
    };
    Ok(Setup::read(st)?
        .recognise(&name, &body, &today(st)?)
        .map_or(Vec::new(), |r| r.fields))
}

/// A mark of what was read, so a file whose words haven't changed isn't suggested afresh.
fn sig(name: &str, body: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    (name, body).hash(&mut h);
    format!("{:016x}", h.finish())
}

/// One file looked at; a suggestion is kept when it's a document of someone's. Whether one is waiting now.
pub fn look(st: &Store, id: i64, me: &[i64]) -> Result<bool> {
    look_as(st, id, me, false)
}

/// `added`: the person put this file among their documents themselves, so it waits whoever it names, the payslip of
/// someone who isn't in People yet too.
pub fn look_as(st: &Store, id: i64, me: &[i64], added: bool) -> Result<bool> {
    let here = schema::here(st)?;
    let was = if here {
        all(
            st,
            "SELECT state, sig, by FROM papers WHERE resource_id = ?",
            &[i(id)],
        )?
    } else {
        Vec::new()
    };
    let state = was.first().map(|r| text(r, "state"));
    if matches!(state, Some("filed" | "no")) {
        return Ok(false);
    }
    let added = added || was.first().is_some_and(|r| text(r, "by") == ADDED);
    let Some((kind, name, body)) = words(st, id)? else {
        return Ok(false);
    };
    if !KINDS.contains(&kind.as_str()) {
        return Ok(false);
    }
    // the document in an email is suggested itself, not the email that brought it
    if kind == "email"
        && !all(
            st,
            "SELECT 1 AS x FROM resources WHERE parent_id = ? AND kind IN ('document', 'image') LIMIT 1",
            &[i(id)],
        )?
        .is_empty()
    {
        return Ok(false);
    }
    // someone new in People may be whose it is
    let names: Vec<String> = everyone(st)?.into_iter().map(|(_, n, _)| n).collect();
    let mark = sig(
        &name,
        &format!("{body}\n{}{}", names.join("\n"), Setup::read(st)?.mark()),
    );
    if was.first().is_some_and(|r| text(r, "sig") == mark) {
        return Ok(true);
    }
    let g = guess(st, id, me)?.filter(|g| {
        let someone = !g.people.is_empty();
        match cues::type_of(&g.kind).map(|k| k.section) {
            // the owner said what these look like: one is always worth asking about
            _ if g.own || added => true,
            _ if EVERYDAY.contains(&g.kind.as_str()) => g.others,
            Some("money" | "work") => someone,
            // a passport of someone who isn't in People yet is still worth keeping
            _ => someone || !g.unknown.is_empty(),
        }
    });
    let Some(g) = g else {
        if state.is_some() {
            in_txn(st, |db| {
                db.execute("DELETE FROM papers WHERE resource_id = ?", &[i(id)])?;
                Ok(())
            })?;
        }
        return Ok(false);
    };
    schema::ensure(st)?;
    in_txn(st, |db| {
        let at = Py::Float(crate::store::now());
        db.execute(
            "INSERT INTO papers(resource_id, state, section, type, by, score, why, sig, created, updated) \
             VALUES (?, 'waiting', ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(resource_id) DO UPDATE SET \
             by = excluded.by, section = excluded.section, type = excluded.type, score = excluded.score, why = excluded.why, \
             sig = excluded.sig, updated = excluded.updated",
            &[
                i(id),
                t(&g.section),
                t(&g.kind),
                t(if added { ADDED } else { "rule" }),
                Py::Float(g.score),
                t(&g.why),
                t(&mark),
                at.clone(),
                at,
            ],
        )?;
        put_fields(db, id, &g.fields, "rule")?;
        put_people(
            db,
            id,
            &g.people.iter().map(|(v, _)| *v).collect::<Vec<_>>(),
        )
    })?;
    hidden::changed();
    Ok(true)
}

/// Every file that can be a document and was neither filed nor left out, looked at; `step(done, of)` says whether to
/// go on. How many were looked at and how many wait.
pub fn look_all(
    st: &Store,
    me: &[i64],
    step: &dyn Fn(usize, usize) -> bool,
) -> Result<(usize, usize)> {
    if !fusion_resources::schema::here(st)?.present() {
        return Ok((0, 0));
    }
    let left = if schema::here(st)? {
        "AND id NOT IN (SELECT resource_id FROM papers WHERE state != 'waiting')"
    } else {
        ""
    };
    let ids: Vec<i64> = all(
        st,
        &format!(
            "SELECT id FROM resources WHERE kind IN ('document', 'email', 'image') AND state = 'ok' {left} ORDER BY id DESC"
        ),
        &[],
    )?
    .iter()
    .filter_map(|r| num(r, "id"))
    .collect();
    let mut found = 0;
    for (k, id) in ids.iter().enumerate() {
        if !step(k, ids.len()) {
            return Ok((k, found));
        }
        found += usize::from(look(st, *id, me)?);
    }
    Ok((ids.len(), found))
}
