//! The graph's AI, from pytts/graph_llm.py (refining recordings: typed names and relations, each
//! with the words that say so), graph_claims.py (claims: what's said to be so), graph_profile.py
//! (one person or thing written up, every statement citing its line), graph_groups.py (a group in
//! a few sentences) and graph_ask.py (answers from the recordings with their sources).
//!
//! Only what's grounded stays: a quote that isn't in the lines (exactly, or once case and runs of
//! spaces are set aside) drops what it was for.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result, Settings};
use indexmap::IndexMap;
use pycompat::{Dict, Py};

use crate::db::{self, at, i};
use crate::dbpedia::key;
use crate::graph as G;
use crate::graph_build::{self as GB, Context, Resolver};
use crate::llm::{Client, Reply};
use crate::py::{dict, get_or_none, int, s};

pub type Progress<'a> = Option<&'a dyn Fn(Py)>;

fn cfg_int(cfg: &Settings, k: &str, default: i64) -> i64 {
    let v = cfg.get(k);
    if !v.truthy() {
        return default;
    }
    db::i(v)
        .or_else(|| crate::py::number(v).map(|x| x as i64))
        .unwrap_or(default)
}

fn message(role: &str, content: impl Into<String>) -> Py {
    dict([("role", s(role)), ("content", s(content.into()))])
}

fn text_of(v: &Py) -> String {
    if v.truthy() {
        v.to_str()
    } else {
        String::new()
    }
}

/// `re.sub(r"\s+", " ", text).strip()`.
fn spaced(text: &str) -> String {
    pycompat::strip(&pycompat::re!(r"\s+").sub_with(text, 0, |_| " ".into())).to_string()
}

fn head(t: &str, n: usize) -> String {
    t.chars().take(n).collect()
}

/// `for x in v` of a JSON value (a list's items, a dict's keys, a text's characters).
fn items(v: &Py) -> Result<Vec<Py>> {
    match v {
        Py::None => Ok(Vec::new()),
        Py::List(x) | Py::Tuple(x) => Ok(x.clone()),
        Py::Dict(d) => Ok(d.iter().map(|(k, _)| k.clone()).collect()),
        Py::Str(t) => Ok(t.chars().map(|c| s(c.to_string())).collect()),
        other if !other.truthy() => Ok(Vec::new()),
        other => Err(PyError::new(
            "TypeError",
            format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

/// The local date of an instant, ISO (`datetime.fromtimestamp(t).date().isoformat()`).
fn day(t: f64) -> Result<String> {
    let m = pycompat::datetime::fromtimestamp(t).map_err(|e| PyError::parse(&e, "ValueError"))?;
    Ok(format!("{:04}-{:02}-{:02}", m.year, m.month, m.day))
}

/// The JSON object in a reply (in a code fence or not); when it's cut off or broken, the complete
/// objects of each list named.
pub fn salvage(text: &str, fields: &[&str]) -> Result<IndexMap<String, Vec<Py>>> {
    let t = pycompat::re!(r"^```(?:json)?\s*|\s*```\s*$", pycompat::re::DOTALL).sub_with(
        pycompat::strip(text),
        0,
        |_| String::new(),
    );
    let mut out: IndexMap<String, Vec<Py>> =
        fields.iter().map(|f| (f.to_string(), Vec::new())).collect();
    if let (Some(a), Some(b)) = (t.find('{'), t.rfind('}'))
        && b > a
        && let Ok(Py::Dict(doc)) = pycompat::json_loads(&t[a..=b])
    {
        for f in fields {
            let v = doc.get_str(f).cloned().unwrap_or(Py::None);
            let got = if v.truthy() { items(&v)? } else { Vec::new() };
            out.insert(
                f.to_string(),
                got.into_iter()
                    .filter(|x| matches!(x, Py::Dict(_)))
                    .collect(),
            );
        }
        return Ok(out);
    }
    let chars: Vec<char> = t.chars().collect();
    for f in fields {
        let pat = format!("\"{}\"\\s*:\\s*\\[", pycompat::re::escape(f));
        let Ok(re) = pycompat::re::compile(&pat, 0) else {
            continue;
        };
        let Some(m) = re.search(&t) else { continue };
        let mut i = m.span_chars().1;
        loop {
            while i < chars.len() && " \t\r\n,".contains(chars[i]) {
                i += 1;
            }
            if i >= chars.len() || chars[i] != '{' {
                break;
            }
            match pycompat::json_raw_decode(&chars, i) {
                Ok((obj, end)) => {
                    i = end;
                    if matches!(obj, Py::Dict(_))
                        && let Some(v) = out.get_mut(*f)
                    {
                        v.push(obj);
                    }
                }
                Err(_) => break,
            }
        }
    }
    Ok(out)
}

/// `_squeeze(text)`: lower case with runs of spaces as one, and where each character came from.
fn squeeze(text: &str) -> (Vec<char>, Vec<usize>) {
    let mut chars = Vec::new();
    let mut pos = Vec::new();
    let mut space = false;
    for (i, ch) in text.chars().enumerate() {
        if pycompat::is_space(ch) {
            if space {
                continue;
            }
            chars.push(' ');
            space = true;
        } else {
            chars.extend(pycompat::lower(&ch.to_string()).chars());
            space = false;
        }
        pos.push(i);
    }
    (chars, pos)
}

fn find_chars(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// One line of a recording as the AI reads it.
#[derive(Debug, Clone)]
pub struct Line {
    pub row: Dict,
    pub who: String,
    pub shown: String,
}

impl Line {
    fn text(&self) -> String {
        text_of(at(&self.row, "text"))
    }
}

/// `ground(quote, lines)`: where a quote is in the lines: (line, start, end) in characters.
pub fn ground<'a>(quote: &str, lines: &'a [Line]) -> Result<Option<(&'a Line, usize, usize)>> {
    let q = pycompat::strip(quote);
    let q = q.trim_matches(|c| matches!(c, '"' | '“' | '”'));
    let q = pycompat::strip(q);
    let qc: Vec<char> = q.chars().collect();
    if qc.len() < 2 {
        return Ok(None);
    }
    for l in lines {
        let t = l.text();
        if let Some(b) = t.find(q) {
            let a = t[..b].chars().count();
            return Ok(Some((l, a, a + qc.len())));
        }
    }
    let (nq, _) = squeeze(q);
    for l in lines {
        let (sq, pos) = squeeze(&l.text());
        if let Some(j) = find_chars(&sq, &nq) {
            let (Some(a), Some(b)) = (pos.get(j), pos.get(j + nq.len() - 1)) else {
                return Err(PyError::new("IndexError", "list index out of range"));
            };
            return Ok(Some((l, *a, b + 1)));
        }
    }
    Ok(None)
}

fn slice(t: &str, a: usize, b: usize) -> String {
    t.chars().skip(a).take(b.saturating_sub(a)).collect()
}

/// `chunk(lines, max_chars, overlap)`: pieces of whole lines.
pub fn chunk(lines: &[Line], max_chars: usize, overlap: usize) -> Vec<Vec<Line>> {
    let mut out = Vec::new();
    let mut cur: Vec<Line> = Vec::new();
    let mut size = 0usize;
    for l in lines {
        let n = l.shown.chars().count() + 1;
        if !cur.is_empty() && size + n > max_chars {
            out.push(cur.clone());
            cur = if overlap > 0 {
                cur[cur.len().saturating_sub(overlap)..].to_vec()
            } else {
                Vec::new()
            };
            size = cur.iter().map(|x| x.shown.chars().count() + 1).sum();
        }
        cur.push(l.clone());
        size += n;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A speaker of the recording: its label, voice and whether you've named it.
#[derive(Debug, Clone)]
pub struct Speaker {
    pub label: Py,
    pub voice_id: Py,
    pub named: bool,
}

/// `_lines(store, media_id)`: the recording, its lines, its speakers by the name shown.
pub fn lines_of(st: &Store, media_id: i64) -> Result<(Dict, Vec<Line>, IndexMap<String, Speaker>)> {
    let Some(m) = db::one(
        st,
        "SELECT id, name, title, dated FROM media WHERE id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(db::lookup_error("no such recording"));
    };
    let rows = db::all(
        st,
        "SELECT s.idx, s.t0, s.t1, s.speaker, s.text, sp.voice_id, v.name AS vname, COALESCE(v.auto, 0) AS auto \
         FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v \
         ON v.id = sp.voice_id WHERE s.media_id = ? ORDER BY s.idx",
        &[int(media_id)],
    )?;
    let mut speakers: IndexMap<String, Speaker> = IndexMap::new();
    let mut lines = Vec::new();
    for r in rows {
        let (vname, label) = (at(&r, "vname"), at(&r, "speaker"));
        let who = if vname.truthy() {
            vname.to_str()
        } else if label.truthy() {
            label.to_str()
        } else {
            "?".into()
        };
        let shown = format!(
            "[{}] {who}: {}",
            at(&r, "idx").to_str(),
            at(&r, "text").to_str()
        );
        if label.truthy() && !speakers.contains_key(&who) {
            speakers.insert(
                who.clone(),
                Speaker {
                    label: label.clone(),
                    voice_id: at(&r, "voice_id").clone(),
                    named: vname.truthy() && !at(&r, "auto").truthy(),
                },
            );
        }
        lines.push(Line { row: r, who, shown });
    }
    Ok((m, lines, speakers))
}

fn recording_head(m: &Dict) -> Result<String> {
    let title = at(m, "title");
    let shown = if title.truthy() {
        title.to_str()
    } else {
        let name = text_of(at(m, "name"));
        match name.rsplit_once('.') {
            Some((a, _)) => a.to_string(),
            None => name,
        }
    };
    let dated = at(m, "dated");
    Ok(format!(
        "Recording: {shown}{}",
        if dated.truthy() {
            format!(
                ", recorded {}",
                day(crate::py::number(dated).unwrap_or(0.0))?
            )
        } else {
            String::new()
        }
    ))
}

fn chat(
    client: &mut Client,
    msgs: &[Py],
    max_tokens: i64,
    temperature: f64,
    what: &str,
) -> Result<Reply> {
    Ok(client.chat(msgs, None, None, Some(max_tokens), Some(temperature), what)?)
}

// --------------------------------------------------------------------------- refining

const REFINE: &str = "You read a conversation transcript - numbered lines, each with who said it - and build a knowledge graph \
of what it mentions: people, organisations, places, occasions (events), dates, products and ideas, and how they are \
related.

Reply with one JSON object and nothing else:
{\"entities\": [{\"name\": \"...\", \"original_name\": \"...\", \"type\": \"Person|Organization|Location|Event|Date|Product|Concept|Other\", \
\"description\": \"one short sentence, from what is said\", \"quotes\": [\"exact words from the lines\"]}],
 \"relations\": [{\"source\": \"a name\", \"target\": \"a name\", \"type\": \"a short verb phrase: works at, is the manager of, \
will travel to\", \"description\": \"...\", \"quote\": \"exact words from the lines\", \"stated\": true}]}

Rules:
- Quotes are copied exactly from the lines (a few words up to a sentence), never paraphrased or translated.
- Names as said. A name in another script: a Latin spelling in \"name\", the original in \"original_name\".
- The speakers are people; use their names as shown before their lines.
- \"stated\": true when the words say it, false when you infer it.
- No filler words, pronouns or common nouns as entities; no relation without a quote.";

fn refine_prompt(
    m: &Dict,
    speakers: &IndexMap<String, Speaker>,
    known: &[(String, String)],
    piece: &[Line],
    part: usize,
    parts: usize,
) -> Result<String> {
    let named: Vec<&String> = speakers
        .iter()
        .filter(|(_, s)| s.named)
        .map(|(w, _)| w)
        .collect();
    let others: Vec<String> = speakers
        .iter()
        .filter(|(_, s)| !s.named)
        .map(|(w, _)| format!("{w} (not named yet)"))
        .collect();
    let mut head = vec![recording_head(m)?];
    if !named.is_empty() || !others.is_empty() {
        let mut all: Vec<String> = named.into_iter().cloned().collect();
        all.extend(others);
        head.push(format!("Speakers: {}", all.join(", ")));
    }
    if !known.is_empty() {
        head.push(format!(
            "Names found so far (use these names when it's them): {}",
            known
                .iter()
                .take(40)
                .map(|(n, t)| format!("{n} ({t})"))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    if parts > 1 {
        head.push(format!("Part {part} of {parts} of the transcript."));
    }
    Ok(format!(
        "{}\n\nLines:\n{}",
        head.join("\n"),
        piece
            .iter()
            .map(|l| l.shown.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

/// `refine_file(store, cfg, client, media_id, progress, ctx)`: one recording through the AI model;
/// what AI found in it before is replaced.
pub fn refine_file(
    st: &Arc<Store>,
    cfg: &Settings,
    client: &mut Client,
    media_id: i64,
    progress: Progress<'_>,
    ctx: &Context,
) -> Result<Py> {
    G::ensure(st)?;
    let (m, lines, speakers) = lines_of(st, media_id)?;
    if lines.is_empty() {
        return Ok(dict([
            ("media_id", int(media_id)),
            ("entities", int(0)),
            ("relations", int(0)),
            ("note", s("no transcript")),
        ]));
    }
    let known: Vec<(String, String)> = db::all(
        st,
        "SELECT e.name, e.type, COUNT(*) AS n FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id WHERE \
         v.media_id = ? AND e.voice_id IS NULL AND v.idx >= 0 GROUP BY e.id ORDER BY n DESC LIMIT 40",
        &[int(media_id)],
    )?
    .iter()
    .map(|r| (at(r, "name").to_str(), at(r, "type").to_str()))
    .collect();
    let pieces = chunk(
        &lines,
        cfg_int(cfg, "graph_refine_chars", 6000).max(1000) as usize,
        2,
    );
    let max_tokens = cfg_int(cfg, "ai_max_tokens", 2000).max(3000);
    let what = format!("graph: {}", at(&m, "name").to_str());
    let mut found_e: Vec<(Py, Vec<Line>)> = Vec::new();
    let mut found_r: Vec<(Py, Vec<Line>)> = Vec::new();
    let mut seen_names: Vec<(String, String)> = known.clone();
    let mut dropped = 0i64;
    #[expect(
        clippy::too_many_arguments,
        reason = "the original's closure, with what it closes over"
    )]
    fn ask(
        client: &mut Client,
        m: &Dict,
        speakers: &IndexMap<String, Speaker>,
        seen: &mut Vec<(String, String)>,
        found_e: &mut Vec<(Py, Vec<Line>)>,
        found_r: &mut Vec<(Py, Vec<Line>)>,
        piece: &[Line],
        part: usize,
        parts: usize,
        depth: usize,
        max_tokens: i64,
        what: &str,
    ) -> Result<()> {
        let recent = &seen[seen.len().saturating_sub(40)..];
        let msgs = [
            message("system", REFINE),
            message(
                "user",
                refine_prompt(m, speakers, recent, piece, part, parts)?,
            ),
        ];
        let reply = chat(client, &msgs, max_tokens, 0.1, what)?;
        let doc = salvage(&reply.content, &["entities", "relations"])?;
        if reply.finish == "length" && depth < 2 && piece.len() > 3 {
            let half = piece.len() / 2;
            ask(
                client,
                m,
                speakers,
                seen,
                found_e,
                found_r,
                &piece[..half],
                part,
                parts,
                depth + 1,
                max_tokens,
                what,
            )?;
            ask(
                client,
                m,
                speakers,
                seen,
                found_e,
                found_r,
                &piece[half..],
                part,
                parts,
                depth + 1,
                max_tokens,
                what,
            )?;
            return Ok(());
        }
        for e in doc.get("entities").cloned().unwrap_or_default() {
            let (n, t) = (
                get_or_none(&e, "name").clone(),
                get_or_none(&e, "type").clone(),
            );
            found_e.push((e, piece.to_vec()));
            if n.truthy() && t.truthy() {
                seen.push((n.to_str(), t.to_str()));
            }
        }
        for r in doc.get("relations").cloned().unwrap_or_default() {
            found_r.push((r, piece.to_vec()));
        }
        Ok(())
    }
    for (i, piece) in pieces.iter().enumerate() {
        ask(
            client,
            &m,
            &speakers,
            &mut seen_names,
            &mut found_e,
            &mut found_r,
            piece,
            i + 1,
            pieces.len(),
            0,
            max_tokens,
            &what,
        )?;
        if let Some(p) = progress {
            p(dict([
                ("type", s("progress")),
                ("media_id", int(media_id)),
                ("part", int(i as i64 + 1)),
                ("parts", int(pieces.len() as i64)),
            ]));
        }
    }
    let before: HashSet<i64> = db::all(
        st,
        "SELECT DISTINCT entity_id FROM kg_evidence WHERE media_id = ? AND origin = 'llm' AND entity_id IS NOT NULL",
        &[int(media_id)],
    )?
    .iter()
    .filter_map(|r| i(at(r, "entity_id")))
    .collect();
    db::exec(
        st,
        "DELETE FROM kg_evidence WHERE media_id = ? AND origin = 'llm'",
        &[int(media_id)],
    )?;
    let mut res = Resolver::new(st, ctx);
    let t = G::now();
    let mut names: IndexMap<String, i64> = IndexMap::new();
    let speaker_entity = |res: &mut Resolver<'_>, name: &str| -> Result<Option<i64>> {
        let sp = speakers.get(name).or_else(|| {
            speakers
                .iter()
                .find(|(w, _)| key(w) == key(name))
                .map(|(_, s)| s)
        });
        let Some(sp) = sp.filter(|s| s.voice_id.truthy()) else {
            return Ok(None);
        };
        if let Some(row) = db::one(
            st,
            "SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1",
            std::slice::from_ref(&sp.voice_id),
        )? {
            return Ok(i(at(&row, "id")));
        }
        let v = db::one(
            st,
            "SELECT name FROM voices WHERE id = ?",
            std::slice::from_ref(&sp.voice_id),
        )?
        .ok_or_else(|| PyError::new("TypeError", "'NoneType' object is not subscriptable"))?;
        let vname = at(&v, "name").to_str();
        Ok(Some(res.new_entity(
            &vname,
            "Person",
            &key(&vname),
            None,
            None,
            "llm",
            db::i(&sp.voice_id),
        )?))
    };
    let mut rows: Vec<Vec<Py>> = Vec::new();
    let mut ents = 0i64;
    let dated = crate::py::number(at(&m, "dated")).filter(|_| at(&m, "dated").truthy());
    for (e, piece) in &found_e {
        let name = spaced(&text_of(get_or_none(e, "name")));
        let given = get_or_none(e, "type");
        let typ = pycompat::title(pycompat::strip(&if given.truthy() {
            given.to_str()
        } else {
            "Other".into()
        }));
        let typ = match typ.as_str() {
            "Organisation" => "Organization".to_string(),
            "Place" => "Location".into(),
            "Occasion" => "Event".into(),
            "Idea" => "Concept".into(),
            _ => typ,
        };
        let typ = if G::TYPES.contains(&typ.as_str()) {
            typ
        } else {
            "Other".into()
        };
        if name.is_empty() || ctx.stop.contains(&key(&name)) || ctx.bans.contains(&key(&name)) {
            dropped += 1;
            continue;
        }
        let mut where_: Vec<(&Line, usize, usize)> = Vec::new();
        let quotes: Vec<String> = items(get_or_none(e, "quotes"))?
            .into_iter()
            .filter(Py::truthy)
            .map(|x| x.to_str())
            .take(6)
            .collect();
        for q in &quotes {
            if let Some(g) = ground(q, piece)? {
                where_.push(g);
            }
        }
        if where_.is_empty() {
            for n in [name.clone(), text_of(get_or_none(e, "original_name"))] {
                if !n.is_empty()
                    && let Some(g) = ground(&n, piece)?
                {
                    where_.push(g);
                    break;
                }
            }
        }
        let eid = match speaker_entity(&mut res, &name)? {
            Some(x) => x,
            None => {
                if where_.is_empty() {
                    dropped += 1;
                    continue;
                }
                let value = if typ == "Date" {
                    GB::resolve_date(&name, dated)?
                } else {
                    None
                };
                match res.entity(&name, &typ, value.as_deref(), None, "llm", Some(media_id))? {
                    Some(x) => x,
                    None => {
                        dropped += 1;
                        continue;
                    }
                }
            }
        };
        names.insert(key(&name), eid);
        let orig = pycompat::strip(&text_of(get_or_none(e, "original_name"))).to_string();
        if !orig.is_empty() && !key(&orig).is_empty() && key(&orig) != key(&name) {
            names.insert(key(&orig), eid);
            res.alias(eid, &orig, "original")?;
        }
        let desc = pycompat::strip(&text_of(get_or_none(e, "description"))).to_string();
        if !desc.is_empty() {
            db::exec(
                st,
                "UPDATE kg_entities SET description = ?, updated = ? WHERE id = ? AND kept = 0 AND \
                 (description IS NULL OR origin = 'llm')",
                &[s(head(&desc, 500)), Py::Float(t), int(eid)],
            )?;
        }
        if typ != "Other" && typ != "Concept" {
            db::exec(
                st,
                "UPDATE kg_entities SET type = ? WHERE id = ? AND kept = 0 AND type IN ('Other', 'Concept')",
                &[s(typ.clone()), int(eid)],
            )?;
        }
        for (l, a, b) in &where_ {
            rows.push(vec![
                int(media_id),
                int(eid),
                Py::None,
                at(&l.row, "idx").clone(),
                int(*a as i64),
                int(*b as i64),
                at(&l.row, "t0").clone(),
                s(slice(&l.text(), *a, *b)),
                at(&l.row, "speaker").clone(),
                s("llm"),
                s("mention"),
                Py::Float(t),
            ]);
        }
        ents += 1;
    }
    let mut rels = 0i64;
    for (r, piece) in &found_r {
        let end = |res: &mut Resolver<'_>, k: &str| -> Result<Option<i64>> {
            let n = text_of(get_or_none(r, k));
            match names.get(&key(&n)).copied().filter(|x| *x != 0) {
                Some(x) => Ok(Some(x)),
                None => speaker_entity(res, &n),
            }
        };
        let src = end(&mut res, "source")?;
        let dst = end(&mut res, "target")?;
        let typ: String = pycompat::lower(&spaced(&text_of(get_or_none(r, "type"))))
            .chars()
            .take(60)
            .collect();
        let g = ground(&text_of(get_or_none(r, "quote")), piece)?;
        let (Some(src), Some(dst), Some((l, a, b))) = (src, dst, g) else {
            dropped += 1;
            continue;
        };
        if src == dst || typ.is_empty() {
            dropped += 1;
            continue;
        }
        let desc: String = head(
            pycompat::strip(&text_of(get_or_none(r, "description"))),
            500,
        );
        let rid = crate::graph_edit::relation(
            st,
            src,
            dst,
            &typ,
            "llm",
            (!desc.is_empty()).then_some(desc.as_str()),
            false,
        )?;
        let stated =
            !matches!(get_or_none(r, "stated"), Py::Bool(false)) || !crate::py::has(r, "stated");
        rows.push(vec![
            int(media_id),
            Py::None,
            int(rid),
            at(&l.row, "idx").clone(),
            int(a as i64),
            int(b as i64),
            at(&l.row, "t0").clone(),
            s(slice(&l.text(), a, b)),
            at(&l.row, "speaker").clone(),
            s("llm"),
            s(if stated { "stated" } else { "inferred" }),
            Py::Float(t),
        ]);
        rels += 1;
    }
    for row in &rows {
        db::exec(
            st,
            "INSERT INTO kg_evidence(media_id, entity_id, relation_id, idx, a, b, t, quote, speaker, origin, how, created) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            row,
        )?;
    }
    GB::tidy(st, &before)?;
    db::exec(
        st,
        "INSERT INTO kg_files(media_id, refined, refine_model) VALUES (?, ?, ?) ON CONFLICT(media_id) DO UPDATE SET \
         refined = excluded.refined, refine_model = excluded.refine_model",
        &[int(media_id), Py::Float(t), s(client.model.clone())],
    )?;
    db::commit(st)?;
    Ok(dict([
        ("media_id", int(media_id)),
        ("entities", int(ents)),
        ("relations", int(rels)),
        ("dropped", int(dropped)),
        ("parts", int(pieces.len() as i64)),
    ]))
}

fn rollback(st: &Store) {
    let _ = st.with(|d| d.rollback());
}

/// `str(e)`.
fn py_str(e: &PyError) -> String {
    if e.kind == "KeyError" {
        pycompat::str_repr(&e.message)
    } else {
        e.message.clone()
    }
}

fn error_of(e: &PyError) -> String {
    format!(
        "{}: {}",
        e.kind.rsplit('.').next().unwrap_or(e.kind),
        py_str(e)
    )
}

fn merged(head: Vec<(&str, Py)>, r: &Py) -> Py {
    let mut d = Dict::new();
    for (k, v) in head {
        d.insert(s(k), v);
    }
    if let Py::Dict(rd) = r {
        for (k, v) in rd.iter() {
            d.insert(k.clone(), v.clone());
        }
    }
    Py::Dict(d)
}

fn is_lookup(e: &PyError) -> bool {
    matches!(e.kind, "LookupError" | "KeyError" | "IndexError")
}

/// `refine(store, cfg, client, ids, progress, dbp)`: the recordings picked, one after another (built
/// with rules first if need be).
pub fn refine(
    st: &Arc<Store>,
    cfg: &Settings,
    client: &mut Client,
    ids: &[i64],
    progress: Progress<'_>,
    dbp: Option<Arc<Settings>>,
) -> Result<Py> {
    let mut ctx = GB::context(st, dbp.clone())?;
    let (mut recs, mut ents, mut rels, mut dropped) = (0i64, 0i64, 0i64, 0i64);
    let mut failed = Vec::new();
    let total = ids.len() as i64;
    for (n, mid) in ids.iter().copied().enumerate() {
        let got = (|| -> Result<Py> {
            if db::one(
                st,
                "SELECT 1 FROM kg_files WHERE media_id = ? AND built IS NOT NULL",
                &[int(mid)],
            )?
            .is_none()
            {
                GB::build_file(st, mid, &mut ctx, false)?;
            }
            refine_file(st, cfg, client, mid, progress, &ctx)
        })();
        match got {
            Ok(r) => {
                recs += 1;
                let n_of = |k: &str| db::i(get_or_none(&r, k)).unwrap_or(0);
                ents += n_of("entities");
                rels += n_of("relations");
                dropped += n_of("dropped");
                if let Some(p) = progress {
                    p(merged(
                        vec![
                            ("type", s("file")),
                            ("done", int(n as i64 + 1)),
                            ("total", int(total)),
                        ],
                        &r,
                    ));
                }
            }
            Err(e) if is_lookup(&e) => continue,
            Err(e) => {
                rollback(st);
                failed.push(dict([("media_id", int(mid)), ("error", s(error_of(&e)))]));
                if let Some(p) = progress {
                    p(dict([
                        ("type", s("file")),
                        ("done", int(n as i64 + 1)),
                        ("total", int(total)),
                        ("media_id", int(mid)),
                        ("error", s(py_str(&e))),
                    ]));
                }
                if e.kind == "LLMError" && pycompat::lower(&e.message).contains("not set up") {
                    break;
                }
            }
        }
    }
    if dbp.is_some() && ctx_mode(&ctx) != "off" {
        let _ = GB::link_pending(st, &mut ctx, None, 100);
    }
    Ok(dict([
        ("recordings", int(recs)),
        ("entities", int(ents)),
        ("relations", int(rels)),
        ("dropped", int(dropped)),
        ("failed", Py::List(failed)),
    ]))
}

fn ctx_mode(ctx: &Context) -> String {
    match &ctx.dbp {
        None => "off".into(),
        Some(cfg) => crate::dbpedia::with(cfg, |d| Ok(d.mode().to_string()))
            .ok()
            .flatten()
            .unwrap_or_else(|| "off".into()),
    }
}

// --------------------------------------------------------------------------- claims

const CLAIMS: &str = "You read a conversation transcript - numbered lines, each with who said it - and list its claims: \
statements that something is, was or will be so (facts, plans, promises, accusations, denials, opinions stated as \
fact, amounts of money, dates of events).

Reply with one JSON object and nothing else:
{\"claims\": [{\"subject\": \"who or what the claim is about\", \"object\": \"the other person or thing it involves, or \
empty\", \"type\": \"one or two words: plan, promise, fact, accusation, denial, opinion, money, event, health, work...\", \
\"claim\": \"the claim in one plain sentence\", \"status\": \"true|false|suspected\", \"date\": \"when it is (was, will be) \
so, as said, or empty\", \"value\": \"an amount or number it states, or empty\", \"quote\": \"exact words from the lines\", \
\"line\": the line number}]}

Rules:
- status: true when it is stated as so, false when it is denied, suspected when it is doubtful, hearsay or a guess.
- The quote is copied exactly from one line (a few words up to a sentence), never paraphrased or translated.
- Subjects and objects by name as said; the speakers are people, named as shown before their lines.
- Only claims with substance: no greetings, small talk or questions.";

/// `_entity(store, name, speakers)`: the graph's entity for a name.
fn entity_named(
    st: &Store,
    name: &str,
    speakers: &IndexMap<String, Speaker>,
) -> Result<Option<i64>> {
    let k = key(name);
    if k.is_empty() {
        return Ok(None);
    }
    if let Some(r) = db::one(
        st,
        "SELECT id FROM kg_entities WHERE key = ? AND hidden = 0 ORDER BY voice_id IS NULL, id LIMIT 1",
        &[s(k.clone())],
    )? {
        return Ok(i(at(&r, "id")));
    }
    if let Some(r) = db::one(
        st,
        "SELECT a.entity_id AS id FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id WHERE a.key = ? AND \
         e.hidden = 0 LIMIT 1",
        &[s(k.clone())],
    )? {
        return Ok(i(at(&r, "id")));
    }
    let sp = speakers
        .get(name)
        .or_else(|| speakers.iter().find(|(w, _)| key(w) == k).map(|(_, s)| s));
    if let Some(sp) = sp.filter(|s| s.voice_id.truthy())
        && let Some(r) = db::one(
            st,
            "SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY id LIMIT 1",
            std::slice::from_ref(&sp.voice_id),
        )?
    {
        return Ok(i(at(&r, "id")));
    }
    Ok(None)
}

fn claims_prompt(
    m: &Dict,
    speakers: &IndexMap<String, Speaker>,
    piece: &[Line],
    part: usize,
    parts: usize,
) -> Result<String> {
    let mut head = vec![recording_head(m)?];
    if !speakers.is_empty() {
        head.push(format!(
            "Speakers: {}",
            speakers
                .iter()
                .map(|(w, s)| format!("{w}{}", if s.named { "" } else { " (not named yet)" }))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if parts > 1 {
        head.push(format!("Part {part} of {parts} of the transcript."));
    }
    Ok(format!(
        "{}\n\nLines:\n{}",
        head.join("\n"),
        piece
            .iter()
            .map(|l| l.shown.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

/// `extract_file(store, cfg, client, media_id, progress)`: one recording's claims, through the AI
/// model; what it had before is replaced (the statuses you set are kept).
pub fn extract_file(
    st: &Arc<Store>,
    cfg: &Settings,
    client: &mut Client,
    media_id: i64,
    progress: Progress<'_>,
) -> Result<Py> {
    G::ensure(st)?;
    let (m, lines, speakers) = lines_of(st, media_id)?;
    if lines.is_empty() {
        return Ok(dict([
            ("media_id", int(media_id)),
            ("claims", int(0)),
            ("dropped", int(0)),
            ("note", s("no transcript")),
        ]));
    }
    let pieces = chunk(
        &lines,
        cfg_int(cfg, "graph_refine_chars", 6000).max(1000) as usize,
        2,
    );
    let max_tokens = cfg_int(cfg, "ai_max_tokens", 2000).max(3000);
    let what = format!("claims: {}", at(&m, "name").to_str());
    let mut found: Vec<(Py, Vec<Line>)> = Vec::new();
    #[expect(
        clippy::too_many_arguments,
        reason = "the original's closure, with what it closes over"
    )]
    fn ask(
        client: &mut Client,
        m: &Dict,
        speakers: &IndexMap<String, Speaker>,
        found: &mut Vec<(Py, Vec<Line>)>,
        piece: &[Line],
        part: usize,
        parts: usize,
        depth: usize,
        max_tokens: i64,
        what: &str,
    ) -> Result<()> {
        let msgs = [
            message("system", CLAIMS),
            message("user", claims_prompt(m, speakers, piece, part, parts)?),
        ];
        let reply = chat(client, &msgs, max_tokens, 0.1, what)?;
        if reply.finish == "length" && depth < 2 && piece.len() > 3 {
            let half = piece.len() / 2;
            ask(
                client,
                m,
                speakers,
                found,
                &piece[..half],
                part,
                parts,
                depth + 1,
                max_tokens,
                what,
            )?;
            ask(
                client,
                m,
                speakers,
                found,
                &piece[half..],
                part,
                parts,
                depth + 1,
                max_tokens,
                what,
            )?;
            return Ok(());
        }
        for c in salvage(&reply.content, &["claims"])?
            .shift_remove("claims")
            .unwrap_or_default()
        {
            found.push((c, piece.to_vec()));
        }
        Ok(())
    }
    for (i, piece) in pieces.iter().enumerate() {
        ask(
            client,
            &m,
            &speakers,
            &mut found,
            piece,
            i + 1,
            pieces.len(),
            0,
            max_tokens,
            &what,
        )?;
        if let Some(p) = progress {
            p(dict([
                ("type", s("progress")),
                ("media_id", int(media_id)),
                ("part", int(i as i64 + 1)),
                ("parts", int(pieces.len() as i64)),
            ]));
        }
    }
    let mut kept: std::collections::HashMap<String, Py> = std::collections::HashMap::new();
    for r in db::all(
        st,
        "SELECT claim, status FROM kg_claims WHERE media_id = ? AND model = 'you'",
        &[int(media_id)],
    )? {
        kept.insert(
            pycompat::lower(pycompat::strip(&text_of(at(&r, "claim")))),
            at(&r, "status").clone(),
        );
    }
    db::exec(
        st,
        "DELETE FROM kg_claims WHERE media_id = ?",
        &[int(media_id)],
    )?;
    let t = G::now();
    let model = client.model.clone();
    let mut rows: Vec<Vec<Py>> = Vec::new();
    let mut dropped = 0i64;
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for (c, piece) in &found {
        let claim = spaced(&text_of(get_or_none(c, "claim")));
        let g = ground(&text_of(get_or_none(c, "quote")), piece)?;
        let (Some((l, a, b)), false) = (g, claim.is_empty()) else {
            dropped += 1;
            continue;
        };
        let dedup = (pycompat::lower(&claim), at(&l.row, "idx").repr());
        if !seen.insert(dedup) {
            continue;
        }
        let st_given = get_or_none(c, "status");
        let status = pycompat::lower(pycompat::strip(&if st_given.truthy() {
            st_given.to_str()
        } else {
            "true".into()
        }));
        let status = if crate::graph_claims::STATUSES.contains(&status.as_str()) {
            status
        } else {
            "suspected".into()
        };
        let mine = kept
            .get(&pycompat::lower(&claim))
            .filter(|v| v.truthy())
            .cloned();
        let subject = head(&spaced(&text_of(get_or_none(c, "subject"))), 200);
        let obj = head(&spaced(&text_of(get_or_none(c, "object"))), 200);
        let subject_id = if subject.is_empty() {
            None
        } else {
            entity_named(st, &subject, &speakers)?
        };
        let object_id = if obj.is_empty() {
            None
        } else {
            entity_named(st, &obj, &speakers)?
        };
        let typ = head(
            &pycompat::lower(&spaced(&text_of(get_or_none(c, "type")))),
            40,
        );
        let value = head(pycompat::strip(&text_of(get_or_none(c, "value"))), 200);
        let date = head(pycompat::strip(&text_of(get_or_none(c, "date"))), 100);
        let opt = |x: String| if x.is_empty() { Py::None } else { s(x) };
        let who = s(l.who.clone()); // (always something: the voice, the label, or "?")
        rows.push(vec![
            int(media_id),
            at(&l.row, "idx").clone(),
            at(&l.row, "t0").clone(),
            opt(subject),
            opt(obj),
            subject_id.map_or(Py::None, int),
            object_id.map_or(Py::None, int),
            opt(typ),
            s(head(&claim, 1000)),
            opt(value),
            opt(date),
            mine.clone().unwrap_or_else(|| s(status)),
            s(slice(&l.text(), a, b)),
            int(1),
            who,
            s(if mine.is_some() {
                "you".to_string()
            } else {
                model.clone()
            }),
            Py::Float(t),
        ]);
    }
    for row in &rows {
        db::exec(
            st,
            "INSERT INTO kg_claims(media_id, idx, t, subject, object, subject_id, object_id, type, claim, value, date, \
             status, quote, verified, said_by, model, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            row,
        )?;
    }
    db::commit(st)?;
    Ok(dict([
        ("media_id", int(media_id)),
        ("claims", int(rows.len() as i64)),
        ("dropped", int(dropped)),
        ("parts", int(pieces.len() as i64)),
    ]))
}

/// `extract(store, cfg, client, ids, progress)`: the recordings picked, one after another.
pub fn extract(
    st: &Arc<Store>,
    cfg: &Settings,
    client: &mut Client,
    ids: &[i64],
    progress: Progress<'_>,
) -> Result<Py> {
    let (mut recs, mut claims, mut dropped) = (0i64, 0i64, 0i64);
    let mut failed = Vec::new();
    let total = ids.len() as i64;
    for (n, mid) in ids.iter().copied().enumerate() {
        match extract_file(st, cfg, client, mid, progress) {
            Ok(r) => {
                recs += 1;
                claims += db::i(get_or_none(&r, "claims")).unwrap_or(0);
                dropped += db::i(get_or_none(&r, "dropped")).unwrap_or(0);
                if let Some(p) = progress {
                    p(merged(
                        vec![
                            ("type", s("file")),
                            ("done", int(n as i64 + 1)),
                            ("total", int(total)),
                        ],
                        &r,
                    ));
                }
            }
            Err(e) if is_lookup(&e) => continue,
            Err(e) => {
                rollback(st);
                failed.push(dict([("media_id", int(mid)), ("error", s(error_of(&e)))]));
                if let Some(p) = progress {
                    p(dict([
                        ("type", s("file")),
                        ("done", int(n as i64 + 1)),
                        ("total", int(total)),
                        ("media_id", int(mid)),
                        ("error", s(py_str(&e))),
                    ]));
                }
                if e.kind == "LLMError" && pycompat::lower(&e.message).contains("not set up") {
                    break;
                }
            }
        }
    }
    Ok(dict([
        ("recordings", int(recs)),
        ("claims", int(claims)),
        ("dropped", int(dropped)),
        ("failed", Py::List(failed)),
    ]))
}

// --------------------------------------------------------------------------- profiles

const PROFILE: &str = "You write a short profile of one person or thing from what recorded conversations say about it: who or \
what it is, what is said about it, how it is connected to others, what happened when. Use only the numbered lines and \
facts given; cite each statement with the numbers of the lines it comes from, like [3] or [3][7]. Say plainly when \
something is unclear or the lines disagree. Write in Markdown: a one-sentence summary first, then short sections. No \
preamble, no guesses beyond the lines.";

/// `_material(store, eid, limit)`: its lines (a few from each recording, up to the limit) and claims.
fn material(st: &Store, eid: i64, limit: usize) -> Result<(Dict, Vec<Dict>, Vec<Dict>)> {
    let e = G::entity(st, eid, 400)?;
    let files = crate::py::iter_or_empty(e.get_str("files"))?;
    let per = 2.max(limit / files.len().max(1));
    let mut lines: Vec<Dict> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    'files: for f in &files {
        for it in crate::py::iter_or_empty(crate::py::get(f, "items"))?
            .iter()
            .take(per)
        {
            let idx = get_or_none(it, "idx");
            let at_key = (get_or_none(f, "media_id").repr(), idx.repr());
            if db::i(idx).is_some_and(|x| x < 0)
                || seen.contains(&at_key)
                || !get_or_none(it, "line").truthy()
            {
                continue;
            }
            seen.insert(at_key);
            let mut d = Dict::new();
            for (k, v) in [
                ("n", int(lines.len() as i64 + 1)),
                ("media_id", get_or_none(f, "media_id").clone()),
                ("title", get_or_none(f, "name").clone()),
                ("dated", get_or_none(f, "dated").clone()),
                ("idx", idx.clone()),
                ("t", get_or_none(it, "t").clone()),
                ("who", get_or_none(it, "said_by").clone()),
                ("text", get_or_none(it, "line").clone()),
            ] {
                d.insert(s(k), v);
            }
            lines.push(d);
            if lines.len() >= limit {
                break 'files;
            }
        }
    }
    let claims = db::all(
        st,
        "SELECT c.claim, c.status, c.date, c.said_by, COALESCE(m.title, m.name) AS title FROM kg_claims c JOIN media m ON \
         m.id = c.media_id WHERE c.subject_id = ? OR c.object_id = ? ORDER BY m.dated LIMIT 30",
        &[int(eid), int(eid)],
    )?;
    Ok((e, lines, claims))
}

/// `profile(store, cfg, client, eid)`: write (or write again) the profile of an entity; kept with it.
pub fn profile(st: &Arc<Store>, cfg: &Settings, client: &mut Client, eid: i64) -> Result<Py> {
    G::ensure(st)?;
    let (info, lines, claims) = material(st, eid, 80)?;
    let e = info.get_str("entity").cloned().unwrap_or(Py::None);
    if lines.is_empty() {
        return Err(db::value_error(
            "nothing is said about it in the recordings yet",
        ));
    }
    let g = |v: &Py, k: &str| get_or_none(v, k).to_str();
    let when = |v: &Py| -> Result<String> {
        if v.truthy() {
            day(crate::py::number(v).unwrap_or(0.0))
        } else {
            Ok("undated".into())
        }
    };
    let eid_v = get_or_none(&e, "id").clone();
    let rels: Vec<String> = crate::py::iter_or_empty(info.get_str("relations"))?
        .iter()
        .take(40)
        .filter(|r| !get_or_none(r, "hidden").truthy())
        .map(|r| {
            if *get_or_none(r, "src") == eid_v {
                format!(
                    "- {} {} {}",
                    g(&e, "name"),
                    g(r, "type"),
                    g(r, "other_name")
                )
            } else {
                format!(
                    "- {} {} {}",
                    g(r, "other_name"),
                    g(r, "type"),
                    g(&e, "name")
                )
            }
        })
        .collect();
    let aliases = crate::py::iter_or_empty(info.get_str("aliases"))?;
    let mut text = format!("About: {} ({})", g(&e, "name"), g(&e, "type"));
    if !aliases.is_empty() {
        text.push_str(&format!(
            ", also called {}",
            aliases
                .iter()
                .take(8)
                .map(|a| g(a, "alias"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if get_or_none(&e, "notes").truthy() {
        text.push_str(&format!("\nYour notes: {}", g(&e, "notes")));
    }
    let mut shown = Vec::new();
    for x in &lines {
        let who = at(x, "who");
        shown.push(format!(
            "[{}] {}, {}, {}: {}",
            at(x, "n").to_str(),
            when(at(x, "dated"))?,
            at(x, "title").to_str(),
            if who.truthy() {
                who.to_str()
            } else {
                "?".into()
            },
            at(x, "text").to_str()
        ));
    }
    text.push_str(&format!("\n\nLines:\n{}", shown.join("\n")));
    if !rels.is_empty() {
        text.push_str(&format!("\n\nConnections:\n{}", rels.join("\n")));
    }
    if !claims.is_empty() {
        let lines_c: Vec<String> = claims
            .iter()
            .map(|c| {
                let status = at(c, "status").to_str();
                let how = match status.as_str() {
                    "true" => "stated",
                    "false" => "denied",
                    _ => "uncertain",
                };
                let by = at(c, "said_by");
                format!(
                    "- {} ({how}, {} in {})",
                    at(c, "claim").to_str(),
                    if by.truthy() { by.to_str() } else { "?".into() },
                    G::stem_of(at(c, "title"))
                )
            })
            .collect();
        text.push_str(&format!(
            "\n\nClaims read from the recordings:\n{}",
            lines_c.join("\n")
        ));
    }
    let max_tokens = cfg_int(cfg, "ai_max_tokens", 2000).max(1200);
    let msgs = [message("system", PROFILE), message("user", text)];
    let reply = chat(
        client,
        &msgs,
        max_tokens,
        0.2,
        &format!("profile: {}", g(&e, "name")),
    )?;
    let body = pycompat::re!(r"^```(?:markdown)?\s*|\s*```\s*$", pycompat::re::DOTALL).sub_with(
        pycompat::strip(&reply.content),
        0,
        |_| String::new(),
    );
    let known: HashSet<i64> = lines.iter().filter_map(|x| i(at(x, "n"))).collect();
    let mut dropped = 0i64;
    let body = pycompat::re!(r"\[(\d+)\]").sub_with(&body, 0, |m| {
        let n = m
            .group(1)
            .and_then(|d| pycompat::int_from_str(d).ok())
            .and_then(|b| b.to_string().parse::<i64>().ok());
        if n.is_some_and(|n| known.contains(&n)) {
            m.as_str().to_string()
        } else {
            dropped += 1;
            String::new()
        }
    });
    let body = pycompat::strip(
        &pycompat::re!(r"[ \t]+([.,;:!?])")
            .sub_with(&body, 0, |m| m.group(1).unwrap_or("").to_string()),
    )
    .to_string();
    let cited: BTreeSet<i64> = pycompat::re!(r"\[(\d+)\]")
        .find_iter(&body)
        .iter()
        .filter_map(|m| {
            m.group(1)
                .and_then(|d| pycompat::int_from_str(d).ok())
                .and_then(|b| b.to_string().parse::<i64>().ok())
        })
        .collect();
    let sources: Vec<Py> = lines
        .iter()
        .filter(|x| i(at(x, "n")).is_some_and(|n| cited.contains(&n)))
        .map(|x| {
            let mut d = Dict::new();
            for k in ["n", "media_id", "title", "dated", "idx", "t", "who", "text"] {
                d.insert(s(k), at(x, k).clone());
            }
            Py::Dict(d)
        })
        .collect();
    let written = G::now();
    let out = dict([
        ("text", s(body)),
        ("sources", Py::List(sources)),
        ("model", s(client.model.clone())),
        ("written", Py::Float(written)),
        ("dropped_citations", int(dropped)),
    ]);
    db::exec(
        st,
        "UPDATE kg_entities SET profile = ?, profiled = ? WHERE id = ?",
        &[s(db::dumps(&out)), Py::Float(written), int(eid)],
    )?;
    db::commit(st)?;
    Ok(out)
}

// --------------------------------------------------------------------------- groups

/// `summarize(store, cfg, client, gid, force)`: what a group is about, in a few sentences.
pub fn summarize(st: &Store, client: &mut Client, gid: i64, force: bool) -> Result<String> {
    let info = crate::graph_groups::members(st, gid)?;
    let g = info.get_str("group").cloned().unwrap_or(Py::None);
    if get_or_none(&g, "summary").truthy() && !force {
        return Ok(get_or_none(&g, "summary").to_str());
    }
    let members = crate::py::iter_or_empty(info.get_str("members"))?;
    let ids_of = |p: char| -> Vec<i64> {
        members
            .iter()
            .map(|m| get_or_none(m, "id").to_str())
            .filter(|id| id.starts_with(p))
            .filter_map(|id| id[1..].parse().ok())
            .collect()
    };
    let (eids, vids) = (ids_of('e'), ids_of('v'));
    let person: Vec<i64> = db::all(
        st,
        "SELECT id FROM kg_entities WHERE voice_id IN (SELECT value FROM json_each(?))",
        &[s(db::ids_json(&vids))],
    )?
    .iter()
    .filter_map(|r| i(at(r, "id")))
    .collect();
    let mut all_e = eids;
    all_e.extend(person);
    let all = s(db::ids_json(&all_e));
    let rels = db::all(
        st,
        "SELECT a.name AS a, r.type, b.name AS b FROM kg_relations r JOIN kg_entities a ON a.id = r.src JOIN kg_entities b \
         ON b.id = r.dst WHERE r.src IN (SELECT value FROM json_each(?)) AND r.dst IN (SELECT value FROM json_each(?)) \
         AND r.hidden = 0 LIMIT 60",
        &[all.clone(), all.clone()],
    )?;
    let quotes = db::all(
        st,
        "SELECT e.name, v.quote, sg.text AS line FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id LEFT JOIN \
         segments sg ON sg.media_id = v.media_id AND sg.idx = v.idx WHERE v.entity_id IN (SELECT value FROM json_each(?)) \
         AND v.idx >= 0 ORDER BY v.id DESC LIMIT 40",
        &[all],
    )?;
    let text = format!(
        "Members: {}\n\nRelations:\n{}\n\nSaid:\n{}",
        members
            .iter()
            .take(80)
            .map(|m| format!(
                "{} ({})",
                get_or_none(m, "name").to_str(),
                get_or_none(m, "type").to_str()
            ))
            .collect::<Vec<_>>()
            .join("; "),
        rels.iter()
            .map(|r| format!(
                "- {} {} {}",
                at(r, "a").to_str(),
                at(r, "type").to_str(),
                at(r, "b").to_str()
            ))
            .collect::<Vec<_>>()
            .join("\n"),
        quotes
            .iter()
            .map(|q| {
                let line = if at(q, "line").truthy() {
                    at(q, "line").to_str()
                } else {
                    text_of(at(q, "quote"))
                };
                format!("- ({}) {}", at(q, "name").to_str(), head(&line, 200))
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
    let msgs = [
        message(
            "system",
            "You describe a group in a knowledge graph built from recorded conversations: who and what it's about, in 2-4 \
             plain sentences, only from what's given.",
        ),
        message("user", text),
    ];
    let reply = chat(
        client,
        &msgs,
        400,
        0.2,
        &format!("group: {}", get_or_none(&g, "title").to_str()),
    )?;
    let summary = pycompat::strip(&reply.content).to_string();
    db::exec(
        st,
        "UPDATE kg_groups SET summary = ?, summarized = ? WHERE id = ?",
        &[s(summary.clone()), Py::Float(G::now()), int(gid)],
    )?;
    db::commit(st)?;
    Ok(summary)
}

// --------------------------------------------------------------------------- asking the graph

pub const MODES: [&str; 5] = ["auto", "passages", "local", "global", "drift"];

fn terms(question: &str) -> Vec<String> {
    let search = crate::stopwords::words("search");
    let clouds = crate::stopwords::words("clouds");
    pycompat::re!(r"[^\W_]+")
        .find_iter(&pycompat::lower(question))
        .into_iter()
        .map(|m| m.as_str().to_string())
        .filter(|w| w.chars().count() > 2 && !search.contains(w) && !clouds.contains(w))
        .take(12)
        .collect()
}

/// `named_in(store, question)`: the entities (and people) the question names, longest names first.
pub fn named_in(st: &Store, question: &str, limit: usize) -> Result<Vec<Py>> {
    let toks: Vec<(usize, usize)> = pycompat::re!(r"\w+")
        .find_iter(question)
        .iter()
        .map(|m| (m.start, m.end))
        .collect();
    let mut hits: IndexMap<String, Py> = IndexMap::new();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for n in (1..=4usize).rev() {
        if toks.len() < n {
            continue;
        }
        for i in 0..=toks.len() - n {
            let (a, b) = (toks[i].0, toks[i + n - 1].1);
            let a_c = question[..a].chars().count();
            let b_c = question[..b].chars().count();
            if taken.iter().any(|(x, y)| a_c < *y && *x < b_c) {
                continue;
            }
            let k = key(&question[a..b]);
            if k.chars().count() < 3 {
                continue;
            }
            let rows = db::all(
                st,
                "SELECT e.id, COALESCE(v.name, e.name) AS name, e.type, e.voice_id FROM kg_entities e LEFT JOIN voices v \
                 ON v.id = e.voice_id WHERE e.key = ? OR e.id IN (SELECT entity_id FROM kg_aliases WHERE key = ?) \
                 OR e.voice_id IN (SELECT id FROM voices WHERE lower(name) = ?) LIMIT 3",
                &[s(k.clone()), s(k.clone()), s(k)],
            )?;
            for r in &rows {
                hits.entry(at(r, "id").repr())
                    .or_insert_with(|| Py::Dict(r.clone()));
            }
            if !rows.is_empty() {
                taken.push((a_c, b_c));
            }
        }
    }
    Ok(hits.into_values().take(limit).collect())
}

fn overview(question: &str) -> bool {
    pycompat::re!(
        r"\b(overall|overview|themes?|main (topics|things|people|ideas)|summari[sz]e|in general|what (is|are) (this|these|the) (archive|recordings|collection) about|big picture|patterns?)\b",
        pycompat::re::IGNORECASE
    )
    .is_match(question)
}

pub fn route(question: &str, named: &[Py]) -> &'static str {
    if overview(question) {
        "global"
    } else if !named.is_empty() {
        "local"
    } else {
        "passages"
    }
}

fn file_of(title: &Py, file: &Py) -> String {
    if title.truthy() {
        title.to_str()
    } else {
        let f = text_of(file);
        match f.rsplit_once('.') {
            Some((a, _)) => a.to_string(),
            None => f,
        }
    }
}

/// `passages(store, cfg, question, media, k, collection)`: the lines matching the question, best
/// first, each with the line before and after. (A collection's own index is the original's.)
pub fn passages(st: &Store, question: &str, media: Option<&[i64]>, k: usize) -> Result<Vec<Py>> {
    let ts = terms(question);
    let mut ranked: IndexMap<(i64, i64), f64> = IndexMap::new();
    if !ts.is_empty() {
        let match_ = ts
            .iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let (mut where_, args) = G::in_("s.media_id", media);
        if media.is_none() {
            // the whole archive: music left out (it has its own page)
            where_ = crate::audioclass::not_music("s.media_id");
        }
        let mut all_args = vec![s(match_)];
        all_args.extend(args);
        let rows = db::all(
            st,
            &format!(
                "SELECT s.media_id, s.idx, bm25(segments_fts) AS score FROM segments_fts JOIN segments s ON \
                 s.id = segments_fts.rowid WHERE segments_fts MATCH ? AND {where_} ORDER BY score LIMIT 60"
            ),
            &all_args,
        )
        .unwrap_or_default();
        for (rank, r) in rows.iter().enumerate() {
            let at_ = (
                i(at(r, "media_id")).unwrap_or(0),
                i(at(r, "idx")).unwrap_or(0),
            );
            *ranked.entry(at_).or_insert(0.0) += 1.0 / (60 + rank) as f64;
        }
    }
    let mut best: Vec<((i64, i64), f64)> = ranked.into_iter().collect();
    best.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = Vec::new();
    let mut used: HashSet<(i64, i64)> = HashSet::new();
    for ((mid, idx), _) in best {
        if out.len() >= k {
            break;
        }
        if used.contains(&(mid, idx)) {
            continue;
        }
        let rows = db::all(
            st,
            "SELECT s.idx, s.t0, s.text, COALESCE(v.name, s.speaker) AS who, m.name AS file, m.title, m.dated FROM segments s \
             JOIN media m ON m.id = s.media_id LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
             LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? AND s.idx BETWEEN ? AND ? ORDER BY s.idx",
            &[int(mid), int(idx - 1), int(idx + 1)],
        )?;
        if rows.is_empty() {
            continue;
        }
        for r in &rows {
            used.insert((mid, i(at(r, "idx")).unwrap_or(0)));
        }
        let hit = rows
            .iter()
            .find(|r| i(at(r, "idx")) == Some(idx))
            .unwrap_or(&rows[0]);
        let ctx: Vec<String> = rows
            .iter()
            .map(|r| {
                let w = at(r, "who");
                format!(
                    "{}: {}",
                    if w.truthy() { w.to_str() } else { "?".into() },
                    at(r, "text").to_str()
                )
            })
            .collect();
        out.push(dict([
            ("media_id", int(mid)),
            ("idx", int(idx)),
            ("t", at(hit, "t0").clone()),
            ("who", at(hit, "who").clone()),
            ("quote", at(hit, "text").clone()),
            ("file", s(file_of(at(hit, "title"), at(hit, "file")))),
            ("dated", at(hit, "dated").clone()),
            ("context", s(ctx.join("\n"))),
        ]));
    }
    Ok(out)
}

/// `local_facts(store, named, media, per_entity)`: connections one step out, and lines said about them.
pub fn local_facts(
    st: &Store,
    named: &[Py],
    media: Option<&[i64]>,
    per_entity: i64,
) -> Result<(Vec<String>, Vec<Py>)> {
    let mut facts = Vec::new();
    let mut said = Vec::new();
    let (where_, args) = G::in_("v.media_id", media);
    for e in named {
        let id = get_or_none(e, "id").clone();
        for r in db::all(
            st,
            "SELECT a.name AS a, r.type, b.name AS b, (SELECT COUNT(*) FROM kg_evidence x WHERE x.relation_id = r.id) AS n \
             FROM kg_relations r JOIN kg_entities a ON a.id = r.src JOIN kg_entities b ON b.id = r.dst WHERE \
             (r.src = ? OR r.dst = ?) AND r.hidden = 0 ORDER BY (r.type = 'mentioned with'), n DESC LIMIT 12",
            &[id.clone(), id.clone()],
        )? {
            let n = i(at(&r, "n")).unwrap_or(0);
            facts.push(format!(
                "{} — {} — {}{}",
                at(&r, "a").to_str(),
                at(&r, "type").to_str(),
                at(&r, "b").to_str(),
                if n > 1 {
                    format!(" ({n}×)")
                } else {
                    String::new()
                }
            ));
        }
        if get_or_none(e, "voice_id").truthy() {
            let talks = db::all(
                st,
                "SELECT COALESCE(vo.name, o.label) AS name, COUNT(DISTINCT o.media_id) AS n FROM speakers me JOIN speakers o \
                 ON o.media_id = me.media_id AND o.label != me.label LEFT JOIN voices vo ON vo.id = o.voice_id WHERE \
                 me.voice_id = ? GROUP BY 1 ORDER BY n DESC LIMIT 8",
                &[get_or_none(e, "voice_id").clone()],
            )?;
            if !talks.is_empty() {
                facts.push(format!(
                    "{} talks with: {}",
                    get_or_none(e, "name").to_str(),
                    talks
                        .iter()
                        .map(|t| format!(
                            "{} ({} recordings)",
                            at(t, "name").to_str(),
                            at(t, "n").to_str()
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        let mut all_args = vec![id.clone()];
        all_args.extend(args.clone());
        all_args.push(int(per_entity));
        for r in db::all(
            st,
            &format!(
                "SELECT v.media_id, v.idx, v.t, sg.text, COALESCE(vo.name, v.speaker) AS who, m.name AS file, m.title, m.dated \
                 FROM kg_evidence v JOIN media m ON m.id = v.media_id LEFT JOIN segments sg ON sg.media_id = v.media_id AND \
                 sg.idx = v.idx LEFT JOIN speakers sp ON sp.media_id = v.media_id AND sp.label = v.speaker LEFT JOIN \
                 voices vo ON vo.id = sp.voice_id WHERE v.entity_id = ? AND v.idx >= 0 AND {where_} \
                 ORDER BY m.dated DESC LIMIT ?"
            ),
            &all_args,
        )? {
            let w = at(&r, "who");
            said.push(dict([
                ("media_id", at(&r, "media_id").clone()),
                ("idx", at(&r, "idx").clone()),
                ("t", at(&r, "t").clone()),
                ("who", w.clone()),
                ("quote", at(&r, "text").clone()),
                ("file", s(file_of(at(&r, "title"), at(&r, "file")))),
                ("dated", at(&r, "dated").clone()),
                (
                    "context",
                    s(format!(
                        "{}: {}",
                        if w.truthy() { w.to_str() } else { "?".into() },
                        at(&r, "text").to_str()
                    )),
                ),
            ]));
        }
    }
    Ok((facts, said))
}

const ANSWER: &str = "You answer questions about an archive of recorded conversations, only from the sources given. Cite each \
claim with its source tag, like [S2]; several tags are fine. If the sources don't say, say so. Answer in the \
language of the question, plainly and briefly.";

fn sources_text(sources: &[Py]) -> Result<String> {
    let mut out = Vec::new();
    for (n, x) in sources.iter().enumerate() {
        let dated = get_or_none(x, "dated");
        let when = if dated.truthy() {
            day(crate::py::number(dated).unwrap_or(0.0))?
        } else {
            String::new()
        };
        out.push(format!(
            "[S{}] {}{}:\n{}",
            n + 1,
            get_or_none(x, "file").to_str(),
            if when.is_empty() {
                String::new()
            } else {
                format!(" ({when})")
            },
            get_or_none(x, "context").to_str()
        ));
    }
    Ok(out.join("\n\n"))
}

/// `cite(answer, sources)`: the sources the answer cites, in order, and how many of its tags point at nothing.
pub fn cite(answer: &str, sources: &[Py]) -> (Vec<Py>, i64) {
    let mut used: Vec<Py> = Vec::new();
    let mut bad = 0;
    for m in pycompat::re!(r"\[S(\d+)\]").find_iter(answer) {
        let n = m
            .group(1)
            .and_then(|d| pycompat::int_from_str(d).ok())
            .and_then(|b| b.to_string().parse::<i64>().ok());
        match n {
            Some(n) if n >= 1 && (n as usize) <= sources.len() => {
                let tag = format!("S{n}");
                if !used
                    .iter()
                    .any(|u| get_or_none(u, "source").to_str() == tag)
                {
                    let mut d = match &sources[n as usize - 1] {
                        Py::Dict(d) => d.clone(),
                        _ => Dict::new(),
                    };
                    d.insert(s("source"), s(tag));
                    used.push(Py::Dict(d));
                }
            }
            _ => bad += 1,
        }
    }
    (used, bad)
}

fn keep_new(sources: &mut Vec<Py>, more: Vec<Py>) {
    let key_of = |x: &Py| {
        (
            get_or_none(x, "media_id").repr(),
            get_or_none(x, "idx").repr(),
        )
    };
    let seen: HashSet<(String, String)> = sources.iter().map(key_of).collect();
    sources.extend(more.into_iter().filter(|x| !seen.contains(&key_of(x))));
}

/// `ask(store, cfg, client, question, mode, scope, ref, k, max_followups, emit)`: an answer with
/// its citations, the entities and groups it used.
#[expect(clippy::too_many_arguments, reason = "the original's signature")]
pub fn ask(
    st: &Arc<Store>,
    client: &mut Client,
    question: &str,
    mode: &str,
    scope: &str,
    ref_: &Py,
    k: usize,
    max_followups: usize,
    emit: Progress<'_>,
) -> Result<Py> {
    let question = pycompat::strip(question).to_string();
    if question.is_empty() {
        return Err(db::value_error("ask a question"));
    }
    let mut mode = if MODES.contains(&mode) {
        mode.to_string()
    } else {
        "auto".into()
    };
    let media = G::scope_media(st, scope, ref_, None, None)?;
    if scope == "collection" {
        crate::collect::resolve(st, ref_)?;
    }
    let named = named_in(st, &question, 8)?;
    if mode == "auto" {
        mode = route(&question, &named).into();
    }
    let say = |ev: Py| {
        if let Some(e) = emit {
            e(ev);
        }
    };
    say(dict([
        ("type", s("step")),
        ("text", s(format!("Mode: {mode}"))),
    ]));
    let calls = std::cell::Cell::new(0i64);
    let talk = |client: &mut Client, msgs: &[Py], what: &str, max_tokens: i64| -> Result<String> {
        calls.set(calls.get() + 1);
        Ok(pycompat::strip(&chat(client, msgs, max_tokens, 0.2, what)?.content).to_string())
    };
    let media_ref = media.as_deref();
    let mut sources: Vec<Py> = Vec::new();
    let mut facts: Vec<String> = Vec::new();
    let mut groups_used: Vec<Py> = Vec::new();
    let mut followups: Vec<String> = Vec::new();
    if mode == "passages" || mode == "local" {
        sources = passages(st, &question, media_ref, k)?;
    }
    if mode == "local" {
        let (f, said) = local_facts(st, &named, media_ref, 4)?;
        facts = f;
        keep_new(&mut sources, said);
    }
    if mode == "global" || mode == "drift" {
        let mut gs = crate::py::iter_or_empty(Some(&crate::graph_groups::listing(st, 0, None)?))?;
        let ts = terms(&question);
        if !ts.is_empty() {
            let mut scored: Vec<(usize, Py)> = Vec::new();
            for g in &gs {
                let info =
                    crate::graph_groups::members(st, db::i(get_or_none(g, "id")).unwrap_or(0))?;
                let names: Vec<String> = crate::py::iter_or_empty(info.get_str("members"))?
                    .iter()
                    .map(|m| get_or_none(m, "name").to_str())
                    .collect();
                let text = key(&format!(
                    "{} {}",
                    get_or_none(g, "title").to_str(),
                    names.join(" ")
                ));
                let n: usize = ts.iter().map(|t| text.matches(t.as_str()).count()).sum();
                scored.push((n, g.clone()));
            }
            scored.sort_by_key(|x| std::cmp::Reverse(x.0));
            let hit: Vec<Py> = scored
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(_, g)| g)
                .collect();
            if !hit.is_empty() {
                gs = hit;
            }
        }
        for g in gs.iter().take(3) {
            let gid = db::i(get_or_none(g, "id")).unwrap_or(0);
            let summary = summarize(st, client, gid, false)?;
            calls.set(calls.get() + 1);
            groups_used.push(dict([
                ("id", get_or_none(g, "id").clone()),
                ("title", get_or_none(g, "title").clone()),
                ("summary", s(summary)),
            ]));
        }
        if groups_used.is_empty() {
            sources = passages(st, &question, media_ref, k)?;
        }
    }
    if (mode == "global" || mode == "drift") && !groups_used.is_empty() {
        let body = groups_used
            .iter()
            .map(|g| {
                format!(
                    "Group: {}\n{}",
                    get_or_none(g, "title").to_str(),
                    get_or_none(g, "summary").to_str()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let primer = talk(
            client,
            &[
                message(
                    "system",
                    "You answer from summaries of groups in a knowledge graph of recorded conversations. Answer in the \
                     language of the question.",
                ),
                message("user", format!("{body}\n\nQuestion: {question}")),
            ],
            "graph: global",
            900,
        )?;
        if mode == "global" {
            if sources.is_empty() {
                sources = passages(st, &question, media_ref, k.min(6))?;
            }
            facts = vec![format!("Overview: {primer}")];
        } else {
            let raw = talk(
                client,
                &[
                    message(
                        "system",
                        "Write up to two short follow-up questions that would make this answer more specific, one per \
                         line, nothing else.",
                    ),
                    message(
                        "user",
                        format!("Question: {question}\nFirst answer: {primer}"),
                    ),
                ],
                "graph: follow-ups",
                120,
            )?;
            followups = pycompat::splitlines(&raw)
                .into_iter()
                .filter(|x| !pycompat::strip(x).is_empty())
                .map(|x| {
                    pycompat::strip(
                        &pycompat::re!(r"^[\s\-*\d.)]+").sub_with(x, 1, |_| String::new()),
                    )
                    .to_string()
                })
                .take(max_followups)
                .collect();
            facts = vec![format!("First pass: {primer}")];
            for f in &followups {
                let n2 = named_in(st, f, 8)?;
                let mut more = passages(st, f, media_ref, 4)?;
                let (f2, said) = local_facts(st, &n2, media_ref, 2)?;
                facts.extend(f2);
                more.extend(said);
                keep_new(&mut sources, more);
            }
        }
    }
    sources.truncate(k.max(12));
    let named_py = Py::List(named.clone());
    if sources.is_empty() && facts.is_empty() {
        return Ok(dict([
            ("answer", s("Nothing in the recordings matches that.")),
            ("citations", Py::List(Vec::new())),
            ("unverified_citations", int(0)),
            ("entities", named_py),
            ("groups", Py::List(groups_used)),
            ("followups", crate::py::strs(&followups)),
            ("mode", s(mode)),
            ("model_calls", int(calls.get())),
        ]));
    }
    say(dict([
        ("type", s("step")),
        ("text", s(format!("Reading {} sources", sources.len()))),
    ]));
    let user = format!(
        "{}Sources:\n{}\n\nQuestion: {question}",
        if facts.is_empty() {
            String::new()
        } else {
            format!(
                "What the graph knows:\n{}\n\n",
                facts
                    .iter()
                    .map(|f| format!("- {f}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        },
        sources_text(&sources)?
    );
    let answer = talk(
        client,
        &[message("system", ANSWER), message("user", user)],
        "graph: answer",
        1200,
    )?;
    let (used, bad) = cite(&answer, &sources);
    Ok(dict([
        ("answer", s(answer)),
        ("citations", Py::List(used)),
        ("sources", Py::List(sources)),
        ("unverified_citations", int(bad)),
        ("entities", named_py),
        ("groups", Py::List(groups_used)),
        ("followups", crate::py::strs(&followups)),
        ("facts", crate::py::strs(&facts)),
        ("mode", s(mode)),
        ("model_calls", int(calls.get())),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(idx: i64, text: &str) -> Line {
        let mut d = Dict::new();
        d.insert(s("idx"), int(idx));
        d.insert(s("text"), s(text));
        Line {
            row: d,
            who: "Ali".into(),
            shown: format!("[{idx}] Ali: {text}"),
        }
    }

    #[test]
    fn quotes_are_found_as_said() {
        let ls = vec![
            line(0, "Hello  Hina, the Party is in LAHORE"),
            line(1, "theek hai"),
        ];
        let g = ground("“the party is in lahore”", &ls).unwrap().unwrap();
        assert_eq!(
            (g.0.shown.as_str(), g.1, g.2),
            ("[0] Ali: Hello  Hina, the Party is in LAHORE", 13, 35)
        );
        let g = ground("hello hina", &ls).unwrap().unwrap();
        assert_eq!((g.1, g.2), (0, 11));
        assert!(ground("x", &ls).unwrap().is_none());
        assert_eq!(
            ground("theek hai", &ls).unwrap().unwrap().0.shown,
            "[1] Ali: theek hai"
        );
    }

    #[test]
    fn broken_replies_give_what_is_complete() {
        let got = salvage(
            "```json\n{\"entities\": [{\"name\": \"A\"}, {\"name\": \"B\"}, {\"na",
            &["entities", "relations"],
        )
        .unwrap();
        assert_eq!(got["entities"].len(), 2);
        assert!(got["relations"].is_empty());
        let (used, bad) = cite("a [S1] b [S9] c [S1]", &[dict([("x", int(1))])]);
        assert_eq!((used.len(), bad), (1, 1));
    }
}
