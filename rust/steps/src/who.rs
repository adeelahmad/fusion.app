//! "Is this Anna?": the voices and faces Fusion took for somebody, or that sound or look like them, asked about as one
//! question for each person (ADR-222). The clip that asks is the least alike, so a yes settles them all: every one at
//! least as alike, in every recording, video and picture. "Whose voice is this?" and "Who is this?" are the voices and
//! faces with no name, the ones met most first: a name settles all of them.
//!
//! Answers are written where the people's own pages write them (the speakers' voices, the voice and face indexes and
//! their "isn't them"), so what's said here is seen there. What a person said themselves is never asked again.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use fusion_catalogue::{SpeakerWas, Store};
use fusion_config::Result;
use fusion_confirm::kinds::{Asked, Kind, Said, Settled, Want};
use fusion_confirm::store::{Entry, in_txn, log, lookup_error, value_error};
use fusion_images::faces as looks;
use fusion_reads::db;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::{faces, voices};

/// People asked about at once: those heard and seen most.
const PEOPLE: usize = 60;
/// A face this much less like a person's average face than a match has to be isn't compared with all their faces.
const FAR: f32 = 0.7;

fn int(v: i64) -> Py {
    Py::Int(v.into())
}

fn num(r: &Dict, k: &str) -> Option<f64> {
    fusion_reads::py::number(db::at(r, k))
}

fn id_of(r: &Dict, k: &str) -> Option<i64> {
    db::i(db::at(r, k))
}

fn word(r: &Dict, k: &str) -> Option<String> {
    db::at(r, k)
        .str_value()
        .filter(|x| !x.is_empty())
        .map(str::to_string)
}

/// Where a voice or a face taken for somebody is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum In {
    /// A recording's speaker.
    Speaker,
    /// A speaker a workflow found in a file.
    Print,
    Face,
}

/// A voice or a face that may be somebody's.
#[derive(Debug, Clone)]
struct May {
    of: In,
    id: i64,
    alike: f64,
    /// `m12` or `x3`.
    file: String,
    row: Dict,
}

impl May {
    /// What the Same or not? models call it (`f3`, `s12`); a speaker a workflow found has no name there.
    fn key(&self) -> String {
        let of = match self.of {
            In::Face => 'f',
            In::Speaker => 's',
            In::Print => 'v',
        };
        format!("{of}{}", self.id)
    }
}

/// A person to be asked about, with a print to compare.
struct Person {
    id: i64,
    name: String,
}

fn people(st: &Store) -> Result<Vec<Person>> {
    Ok(db::all(
        st,
        "SELECT v.id, v.name, (SELECT COALESCE(SUM(seconds), 0) FROM speakers sp WHERE sp.voice_id = v.id) AS s FROM voices v \
         WHERE COALESCE(v.auto, 0) = 0 ORDER BY s DESC, v.id",
        &[],
    )?
    .iter()
    .take(PEOPLE)
    .map(|r| Person {
        id: id_of(r, "id").unwrap_or(0),
        name: word(r, "name").unwrap_or_default(),
    })
    .collect())
}

/// Who isn't who: (the voice's or face's id, the person's).
fn not(st: &Store, table: &str, col: &str) -> Result<std::collections::HashSet<(i64, i64)>> {
    Ok(db::all(
        st,
        &format!("SELECT {col} AS a, voice_id AS b FROM {table}"),
        &[],
    )?
    .iter()
    .filter_map(|r| Some((id_of(r, "a")?, id_of(r, "b")?)))
    .collect())
}

/// Everybody's voices that aren't said to be theirs yet, the most alike first: those Fusion put under their name, and
/// unnamed ones that sound like them more than like anybody else.
fn voices_of(st: &Store, people: &[Person]) -> Result<HashMap<i64, Vec<May>>> {
    voices::ensure(st)?;
    let mut prints = Vec::new();
    for p in people {
        if let Some(v) = voices::person_print(st, &p.name)? {
            prints.push((p.id, v));
        }
    }
    let mut out: HashMap<i64, Vec<May>> = HashMap::new();
    if prints.is_empty() {
        return Ok(out);
    }
    let music = fusion_reads::audioclass::not_music("sp.media_id");
    let rows = db::all(
        st,
        &format!(
            "SELECT sp.id, sp.media_id, sp.label, sp.seconds, sp.centroid, sp.model, sp.voice_id, COALESCE(v.auto, 0) AS auto, \
             m.name AS file, m.title, m.has_video FROM speakers sp JOIN media m ON m.id = sp.media_id LEFT JOIN voices v \
             ON v.id = sp.voice_id WHERE sp.centroid IS NOT NULL AND COALESCE(sp.grouped, 0) != 2 AND {music}"
        ),
        &[],
    )?;
    let found = db::all(
        st,
        "SELECT vp.id, vp.resource_id, vp.speaker AS label, vp.seconds, vp.emb AS centroid, vp.model, vp.voice_id, \
         COALESCE(v.auto, 0) AS auto, vp.t0, vp.t1, r.name AS file, r.title, r.kind = 'video' AS has_video FROM voice_prints vp \
         JOIN resources r ON r.id = vp.resource_id LEFT JOIN voices v ON v.id = vp.voice_id WHERE COALESCE(vp.confirmed, 0) = 0 \
         AND r.state != 'trashed' AND (r.media_id IS NULL OR NOT EXISTS (SELECT 1 FROM speakers sp WHERE sp.media_id = \
         r.media_id AND sp.centroid IS NOT NULL))",
        &[],
    )?;
    let said_not = [
        not(st, "speaker_rejects", "speaker_id")?,
        not(st, "voice_print_rejects", "print_id")?,
    ];
    for (of, k, rows) in [(In::Speaker, 0, rows), (In::Print, 1, found)] {
        for r in rows {
            let Ok(v) = fusion_catalogue::vec::vec(db::at(&r, "centroid")) else {
                continue;
            };
            let id = id_of(&r, "id").unwrap_or(0);
            let model = db::at(&r, "model").to_str();
            let alike = |q: &[f32]| (q.len() == v.len()).then(|| voices::alike_as(&model, q, &v));
            // (whose name it's under already is who it's asked about)
            let named = id_of(&r, "voice_id").filter(|_| id_of(&r, "auto") == Some(0));
            let best = match named {
                Some(n) => prints
                    .iter()
                    .find(|p| p.0 == n)
                    .and_then(|p| Some((n, alike(&p.1)?))),
                None => prints
                    .iter()
                    .filter(|p| !said_not[k].contains(&(id, p.0)))
                    .filter_map(|p| Some((p.0, alike(&p.1)?)))
                    .filter(|x| x.1 >= voices::SUGGEST_AT)
                    .max_by(|a, b| a.1.total_cmp(&b.1)),
            };
            let Some((who, alike)) = best else {
                continue;
            };
            let file = if of == In::Speaker {
                format!("m{}", id_of(&r, "media_id").unwrap_or(0))
            } else {
                format!("x{}", id_of(&r, "resource_id").unwrap_or(0))
            };
            out.entry(who).or_default().push(May {
                of,
                id,
                alike,
                file,
                row: r,
            });
        }
    }
    Ok(sorted(out))
}

fn sorted(mut all: HashMap<i64, Vec<May>>) -> HashMap<i64, Vec<May>> {
    for l in all.values_mut() {
        l.sort_by(|a, b| b.alike.total_cmp(&a.alike).then(a.id.cmp(&b.id)));
    }
    all
}

/// What was compared last, and what it depends on: a library has faces by the hundred thousand, and Review asks often.
static COMPARED: Mutex<Option<(String, Faces)>> = Mutex::new(None);
type Faces = Arc<HashMap<i64, Vec<May>>>;

/// All that decides what [`compare`] says, as words.
fn as_it_is(st: &Store, people: &[Person], min: f32) -> Result<String> {
    let r = db::one(
        st,
        "SELECT COUNT(*) AS a, MAX(id) AS b, COUNT(voice_id) AS c, TOTAL(voice_id) AS d, TOTAL(how = 'named') AS e, TOTAL(score) \
         AS f, TOTAL(id * (voice_id IS NULL)) AS g, (SELECT COUNT(*) || ' ' || TOTAL(print_id * 7 + voice_id) FROM face_rejects) \
         AS h, (SELECT COUNT(*) FROM resources WHERE state = 'trashed') AS i FROM face_prints",
        &[],
    )?;
    let who: Vec<i64> = people.iter().map(|p| p.id).collect();
    Ok(format!(
        "{} {min} {who:?} {}",
        st.path,
        r.map_or(Value::Null, |r| pycompat::to_json(&Py::Dict(r)))
    ))
}

fn faces_of(st: &Store, people: &[Person]) -> Result<Faces> {
    if !faces::here(st)? {
        return Ok(Faces::default());
    }
    let min = Path::new(&st.path)
        .parent()
        .map_or(looks::GROUP_AT, |home| faces::load(home).group_at);
    let key = as_it_is(st, people, min)?;
    let last = || COMPARED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((k, v)) = last().as_ref()
        && *k == key
    {
        return Ok(Arc::clone(v));
    }
    let v = Arc::new(compare(st, people, min)?);
    *last() = Some((key, Arc::clone(&v)));
    Ok(v)
}

/// The same with faces: those Fusion matched to them, and unnamed good ones that look like them.
fn compare(st: &Store, people: &[Person], min: f32) -> Result<HashMap<i64, Vec<May>>> {
    let mut out: HashMap<i64, Vec<May>> = HashMap::new();
    let mut known = Vec::new();
    for p in people {
        let ex = faces::person_examples(st, p.id)?;
        if let Some(mean) = looks::mean(&ex) {
            known.push((p.id, mean, ex));
        }
    }
    if known.is_empty() {
        return Ok(out);
    }
    let rows = db::all(
        st,
        "SELECT fp.id, fp.resource_id, fp.face, fp.derivative_id, fp.box, fp.quality, fp.voice_id, fp.how, fp.score, fp.emb, \
         r.media_id, r.kind, COALESCE(m.name, r.name) AS file, COALESCE(m.title, r.title) AS title FROM face_prints fp JOIN \
         resources r ON r.id = fp.resource_id LEFT JOIN media m ON m.id = r.media_id WHERE fp.model = ? AND r.state != 'trashed' \
         AND (fp.voice_id IS NULL OR COALESCE(fp.how, '') != 'named')",
        &[Py::Str(looks::EMBED_MODEL_NAME.into())],
    )?;
    let said_not = not(st, "face_rejects", "print_id")?;
    for mut r in rows {
        let id = id_of(&r, "id").unwrap_or(0);
        let v = faces::seen(db::at(&r, "emb"));
        let score = |ex: &[Vec<f32>]| {
            looks::scores(ex.iter().map(|e| (0, e.as_slice())), &v)
                .first()
                .map_or(-1.0, |b| b.1)
        };
        let best = match id_of(&r, "voice_id") {
            Some(n) => known.iter().find(|k| k.0 == n).map(|k| {
                (
                    n,
                    num(&r, "score").unwrap_or_else(|| f64::from(score(&k.2))),
                )
            }),
            None if faces::good(&r) => known
                .iter()
                .filter(|k| !said_not.contains(&(id, k.0)) && looks::cosine(&k.1, &v) >= min * FAR)
                .map(|k| (k.0, f64::from(score(&k.2))))
                .filter(|x| x.1 >= f64::from(min))
                .max_by(|a, b| a.1.total_cmp(&b.1)),
            None => None,
        };
        if let Some((who, alike)) = best {
            db::set(&mut r, "emb", Py::None);
            let file = id_of(&r, "media_id").map_or_else(
                || format!("x{}", id_of(&r, "resource_id").unwrap_or(0)),
                |m| format!("m{m}"),
            );
            out.entry(who).or_default().push(May {
                of: In::Face,
                id,
                alike,
                file,
                row: r,
            });
        }
    }
    Ok(sorted(out))
}

fn files(l: &[&May]) -> i64 {
    let mut f: Vec<&str> = l.iter().map(|m| m.file.as_str()).collect();
    f.sort_unstable();
    f.dedup();
    f.len() as i64
}

fn clip_of(st: &Store, m: &May) -> Result<Value> {
    let r = &m.row;
    let name = word(r, "title").or_else(|| word(r, "file"));
    let sure = json!((m.alike * 1000.0).round() / 1000.0);
    if m.of == In::Face {
        let video = word(r, "kind").as_deref() == Some("video") || m.file.starts_with('m');
        let at = faces::time_of(&word(r, "face").unwrap_or_default());
        return Ok(
            json!({"find": m.id, "ref": m.file, "kind": if video { "video" } else { "picture" }, "file": word(r, "kind"),
            "name": name, "t0": at, "t1": null, "page": null, "box": null, "text": null, "confidence": sure, "node": "image.faces",
            "image": id_of(r, "derivative_id").map(|d| format!("/api/resources/x{}/derivatives/{d}/file",
                                                              id_of(r, "resource_id").unwrap_or(0)))}),
        );
    }
    let at = if m.of == In::Speaker {
        voices::clip(
            st,
            id_of(r, "media_id").unwrap_or(0),
            &word(r, "label").unwrap_or_default(),
            m.id,
        )?
    } else {
        num(r, "t0").zip(num(r, "t1"))
    };
    Ok(
        json!({"find": m.id, "ref": m.file, "kind": "sound", "file": if db::at(r, "has_video").truthy() { "video" } else { "audio" },
        "name": name, "t0": at.map_or(0.0, |a| a.0), "t1": at.map(|a| a.1), "page": null, "box": null, "text": null,
        "confidence": sure, "node": "voices", "image": null}),
    )
}

/// `person-<2 × the person>` is about their voice, one more about their face.
fn number(person: i64, face: bool) -> i64 {
    person * 2 + i64::from(face)
}

/// The marks of a question: whether somebody said no to one, and whether it's put off (`confirm_groups`).
fn marks(st: &Store, topic: &str) -> Result<HashMap<String, (bool, bool)>> {
    Ok(db::all(
        st,
        "SELECT concept, no_at IS NOT NULL AS no, later IS NOT NULL AS later FROM confirm_groups WHERE topic = ? AND who = ''",
        &[Py::Str(topic.into())],
    )?
    .iter()
    .map(|r| {
        (
            word(r, "concept").unwrap_or_default(),
            (id_of(r, "no") == Some(1), id_of(r, "later") == Some(1)),
        )
    })
    .collect())
}

/// Sets or clears one: `no_at` or `later`.
fn mark(st: &Store, topic: &str, concept: i64, col: &str, on: bool) -> Result<()> {
    let col = if col == "later" { "later" } else { "no_at" };
    let c = concept.to_string();
    in_txn(st, |d| {
        let g = fusion_confirm::store::group(d, topic, &c, "")?;
        let v = if on {
            Py::Float(fusion_confirm::store::now())
        } else {
            Py::None
        };
        d.execute(
            &format!("UPDATE confirm_groups SET {col} = ? WHERE id = ?"),
            &[v, int(g)],
        )?;
        Ok(())
    })
}

/// Which of the clips wanted a voice or a face is; `want.resource`'s file as both its names.
fn wanted(st: &Store, want: &Want) -> Result<impl Fn(&May) -> bool> {
    let clips = want.clips.clone();
    let only = match want.resource {
        Some(r) => {
            let m = db::one(st, "SELECT media_id FROM resources WHERE id = ?", &[int(r)])?
                .and_then(|x| id_of(&x, "media_id"));
            Some((format!("x{r}"), m.map(|m| format!("m{m}"))))
        }
        None => None,
    };
    Ok(move |m: &May| {
        let kind = match m.of {
            In::Face
                if m.file.starts_with('x') && word(&m.row, "kind").as_deref() == Some("image") =>
            {
                "picture"
            }
            In::Face => "video",
            _ => "sound",
        };
        (clips.is_empty() || clips.iter().any(|c| c == kind))
            && only
                .as_ref()
                .is_none_or(|(x, me)| m.file == *x || Some(&m.file) == me.as_ref())
    })
}

pub struct IsPerson;

impl IsPerson {
    /// The person, whether it's about their face, and what waits, the most alike first.
    fn one(st: &Store, id: i64) -> Result<(Person, bool, Vec<May>)> {
        let gone = || lookup_error(format!("there's no question person-{id}"));
        let (vid, face) = (id / 2, id % 2 == 1);
        let p = people(st)?
            .into_iter()
            .find(|p| p.id == vid)
            .ok_or_else(gone)?;
        // (everybody's, as asked: a voice is the one's it's most like)
        let all = people(st)?;
        let of = if face {
            faces_of(st, &all)?
        } else {
            Arc::new(voices_of(st, &all)?)
        };
        let l = of
            .get(&vid)
            .cloned()
            .filter(|l| !l.is_empty())
            .ok_or_else(gone)?;
        Ok((p, face, l))
    }
}

/// The clip that asks: the least alike, or the middle one once somebody said no.
fn asks<'a>(l: &[&'a May], said_no: bool) -> Option<&'a May> {
    let i = if said_no {
        l.len() / 2
    } else {
        l.len().saturating_sub(1)
    };
    l.get(i).copied()
}

impl Kind for IsPerson {
    fn ask(&self) -> &'static str {
        "person"
    }

    fn topics(&self) -> &'static [&'static str] {
        &["people"]
    }

    fn questions(&self, st: &Store, want: &Want) -> Result<Asked> {
        let all = people(st)?;
        let marks = marks(st, "people")?;
        let wanted = wanted(st, want)?;
        let mut out = Asked::default();
        let mut found = Vec::new();
        for (face, of) in [
            (false, Arc::new(voices_of(st, &all)?)),
            (true, faces_of(st, &all)?),
        ] {
            for p in &all {
                let l: Vec<May> = of
                    .get(&p.id)
                    .into_iter()
                    .flatten()
                    .filter(|m| wanted(m))
                    .cloned()
                    .collect();
                if !l.is_empty() {
                    out.total += 1;
                    out.finds += l.len() as i64;
                    found.push((p, face, l));
                }
            }
        }
        found.sort_by_key(|x| std::cmp::Reverse(x.2.len()));
        for (p, face, l) in found.iter().take(want.n) {
            let id = number(p.id, *face);
            let (no, later) = marks.get(&id.to_string()).copied().unwrap_or_default();
            let refs: Vec<&May> = l.iter().collect();
            let Some(c) = asks(&refs, no) else {
                continue;
            };
            let covers: Vec<&May> = refs
                .iter()
                .copied()
                .filter(|m| m.alike >= c.alike)
                .collect();
            let n = covers.len() as i64;
            let what = if *face { "looks" } else { "sounds" };
            let clip = clip_of(st, c)?;
            let kind = clip["kind"].as_str().unwrap_or("sound").to_string();
            // (others beside it, for picking out those that aren't: the least alike of what a yes covers)
            let beside: Vec<Value> = if want.members > 1 && covers.len() > 1 {
                covers
                    .iter()
                    .rev()
                    .take(want.members)
                    .map(|m| clip_of(st, m))
                    .collect::<Result<_>>()?
            } else {
                Vec::new()
            };
            let mut q = json!({"id": format!("person-{id}"), "ask": "person", "topic": "people", "question": format!("Is this {}?", p.name),
                       "guess": p.name, "why": format!("It {what} {}% like them.", (c.alike * 100.0).round() as i64), "person": p.name,
                       "others": [], "clip": clip, "covers": {"finds": n, "files": files(&covers), "kinds": {kind: n}}});
            if beside.len() > 1 {
                q["members"] = json!(beside);
            }
            out.questions
                .push((if later { 0 } else { l.len() as i64 }, q));
        }
        Ok(out)
    }

    fn answer(&self, st: &Store, id: i64, said: &Said) -> Result<Settled> {
        let (p, face, l) = Self::one(st, id)?;
        let marks = marks(st, "people")?;
        let no = marks.get(&id.to_string()).is_some_and(|m| m.0);
        let refs: Vec<&May> = l.iter().collect();
        let c = match said.find {
            Some(f) => refs.iter().copied().find(|m| m.id == f),
            None => asks(&refs, no),
        }
        .ok_or_else(|| {
            value_error("that question has changed since it was asked: ask for the next one")
        })?;
        // (the clips the person was shown and said aren't them: what's learnt from, with the one asked about)
        let left: Vec<String> = refs
            .iter()
            .filter(|m| said.answer == "yes" && said.leave_out.contains(&m.id))
            .map(|m| m.key())
            .collect();
        let mut before = json!({"mark": id});
        let settled: Vec<&May> = match said.answer.as_str() {
            "yes" => {
                let theirs: Vec<&May> = refs
                    .iter()
                    .copied()
                    .filter(|m| m.alike >= c.alike && !said.leave_out.contains(&m.id))
                    .collect();
                // (left out: said not to be them)
                let out: Vec<&May> = refs
                    .iter()
                    .copied()
                    .filter(|m| said.leave_out.contains(&m.id))
                    .collect();
                before["was"] = was(st, &[theirs.clone(), out.clone()].concat())?;
                if !out.is_empty() {
                    before["not"] = json!({"person": p.name, "ids": ids(&out)});
                    take(st, &out, &p.name)?;
                }
                give(st, &theirs, &p.name)?;
                theirs.into_iter().chain(out).collect()
            }
            "no" => {
                let theirs: Vec<&May> = refs
                    .iter()
                    .copied()
                    .filter(|m| m.alike <= c.alike)
                    .collect();
                before["was"] = was(st, &theirs)?;
                before["not"] = json!({"person": p.name, "ids": ids(&theirs)});
                take(st, &theirs, &p.name)?;
                mark(st, "people", id, "no_at", true)?;
                before["no"] = json!(!no);
                theirs
            }
            "other" => {
                let v = said
                    .value
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| value_error("value: who it is"))?;
                if v.eq_ignore_ascii_case(&p.name) {
                    return Err(value_error(format!("“{v}” is what was asked: answer yes")));
                }
                before["was"] = was(st, &[c])?;
                give(st, &[c], v)?;
                vec![c]
            }
            "unsure" => {
                before["later"] = json!(true);
                Vec::new()
            }
            a => {
                return Err(value_error(format!(
                    "answer: yes, no, other or unsure, not {a}"
                )));
            }
        };
        mark(st, "people", id, "later", said.answer == "unsure")?;
        in_txn(st, |d| {
            log(
                d,
                &Entry {
                    ask: "person",
                    question: &format!("Is this {}?", p.name),
                    topic: "people",
                    answer: &said.answer,
                    value: said.value.as_deref(),
                    guess: json!({"value": p.name, "confidence": c.alike, "node": if face { "image.faces" } else { "voices" },
                                  "shown": c.key(), "left_out": left}),
                    settled: settled.len() as i64,
                    files: files(&settled),
                    before,
                    via: &said.via,
                },
            )
        })
    }

    fn undo(&self, st: &Store, before: &Value) -> Result<()> {
        let id = before["mark"].as_i64().unwrap_or(0);
        if let Some(name) = before["not"]["person"].as_str() {
            let l = |k: &str| -> Vec<i64> {
                before["not"]["ids"][k]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .collect()
            };
            if !l("speakers").is_empty() {
                voices::unreject(st, name, &l("speakers"))?;
            }
            voices::reject_prints(st, name, &l("prints"), true)?;
            if !l("faces").is_empty() {
                faces::unreject(st, &l("faces"), name)?;
            }
        }
        put_back(st, &before["was"])?;
        if before["no"] == json!(true) {
            mark(st, "people", id, "no_at", false)?;
        }
        if before["later"] == json!(true) {
            mark(st, "people", id, "later", false)?;
        }
        Ok(())
    }

    fn people(&self, st: &Store) -> Result<Vec<Value>> {
        let all = people(st)?;
        let faces_here = faces::here(st)?;
        voices::ensure(st)?;
        let of = [voices_of(st, &all)?, (*faces_of(st, &all)?).clone()];
        // (said by the person: a speaker they named, a print they confirmed, a face they named)
        let mut said: HashMap<i64, i64> = HashMap::new();
        let mut count = |sql: &str| -> Result<()> {
            for r in db::all(st, sql, &[])? {
                if let Some(v) = id_of(&r, "v") {
                    *said.entry(v).or_default() += id_of(&r, "n").unwrap_or(0);
                }
            }
            Ok(())
        };
        count(
            "SELECT voice_id AS v, COUNT(*) AS n FROM speakers WHERE grouped = 2 GROUP BY voice_id",
        )?;
        count(
            "SELECT voice_id AS v, COUNT(*) AS n FROM voice_prints WHERE confirmed = 1 GROUP BY voice_id",
        )?;
        let mut pictures: HashMap<i64, String> = HashMap::new();
        if faces_here {
            count(
                "SELECT voice_id AS v, COUNT(*) AS n FROM face_prints WHERE how = 'named' GROUP BY voice_id",
            )?;
            for r in db::all(
                st,
                "SELECT voice_id AS v, resource_id AS r, derivative_id AS d, MAX(quality) FROM face_prints WHERE how = 'named' \
                 AND derivative_id IS NOT NULL GROUP BY voice_id",
                &[],
            )? {
                if let (Some(v), Some(x), Some(d)) =
                    (id_of(&r, "v"), id_of(&r, "r"), id_of(&r, "d"))
                {
                    pictures.insert(v, format!("/api/resources/x{x}/derivatives/{d}/file"));
                }
            }
        }
        let mut out: Vec<Value> = all
            .iter()
            .map(|p| {
                let n = |k: usize| of[k].get(&p.id).map_or(0, |l| l.len() as i64);
                let (heard, seen) = (n(0), n(1));
                // (whichever has more waiting is asked about first)
                let ask =
                    (heard + seen > 0).then(|| format!("person-{}", number(p.id, seen > heard)));
                json!({"id": p.id, "name": p.name, "known": said.get(&p.id).copied().unwrap_or(0),
                       "waiting": heard + seen, "question": ask, "face": pictures.get(&p.id)})
            })
            .filter(|p| p["known"] != json!(0) || p["waiting"] != json!(0))
            .collect();
        out.sort_by_key(|p| {
            std::cmp::Reverse(p["known"].as_i64().unwrap_or(0) + p["waiting"].as_i64().unwrap_or(0))
        });
        Ok(out)
    }
}

fn ids(l: &[&May]) -> Value {
    let of = |x: In| {
        l.iter()
            .filter(|m| m.of == x)
            .map(|m| m.id)
            .collect::<Vec<_>>()
    };
    json!({"speakers": of(In::Speaker), "prints": of(In::Print), "faces": of(In::Face)})
}

fn pick(l: &[&May], of: In) -> Vec<i64> {
    l.iter().filter(|m| m.of == of).map(|m| m.id).collect()
}

const PRINT_WAS: &str = "id, voice_id, score, confirmed";
const FACE_WAS: &str = "id, voice_id, how, score, example, grp";

/// Voices and faces as they are: what Undo puts back.
fn was(st: &Store, l: &[&May]) -> Result<Value> {
    let rows = |table: &str, cols: &str, of: In| -> Result<Value> {
        let ids = pick(l, of);
        let mut out = Vec::new();
        for id in ids {
            out.extend(
                db::one(
                    st,
                    &format!("SELECT {cols} FROM {table} WHERE id = ?"),
                    &[int(id)],
                )?
                .map(|r| pycompat::to_json(&Py::Dict(r))),
            );
        }
        Ok(Value::Array(out))
    };
    let speakers: Vec<Value> = st
        .speakers_as_they_are(&pick(l, In::Speaker))?
        .iter()
        .map(|w| json!([w.id, w.voice, w.grouped]))
        .collect();
    Ok(
        json!({"speakers": speakers, "prints": rows("voice_prints", PRINT_WAS, In::Print)?,
              "faces": rows("face_prints", FACE_WAS, In::Face)?}),
    )
}

fn py(v: &Value) -> Py {
    fusion_resources::model::py_of_json(v)
}

fn put_back(st: &Store, was: &Value) -> Result<()> {
    let speakers: Vec<SpeakerWas> = was["speakers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            Some(SpeakerWas {
                id: w[0].as_i64()?,
                voice: serde_json::from_value(w[1].clone()).ok()?,
                grouped: w[2].as_i64().unwrap_or(1),
            })
        })
        .collect();
    if !speakers.is_empty() {
        st.put_speakers_back(&speakers)?;
        renamed(st, &speakers.iter().map(|s| s.id).collect::<Vec<_>>())?;
    }
    for (table, cols) in [("voice_prints", PRINT_WAS), ("face_prints", FACE_WAS)] {
        let k = if table == "voice_prints" {
            "prints"
        } else {
            "faces"
        };
        for r in was[k].as_array().into_iter().flatten() {
            let cols: Vec<&str> = cols.split(", ").skip(1).collect();
            let set: Vec<String> = cols
                .iter()
                .map(|c| {
                    // (a voice that went since: nobody's)
                    if *c == "voice_id" {
                        "voice_id = (SELECT id FROM voices WHERE id = ?)".into()
                    } else {
                        format!("{c} = ?")
                    }
                })
                .collect();
            let mut args: Vec<Py> = cols.iter().map(|c| py(&r[*c])).collect();
            args.push(py(&r["id"]));
            db::exec(
                st,
                &format!("UPDATE {table} SET {} WHERE id = ?", set.join(", ")),
                &args,
            )?;
        }
    }
    db::commit(st)
}

/// The recordings whose speakers changed: the names beside the files written again, as naming on their page does.
fn renamed(st: &Store, speakers: &[i64]) -> Result<()> {
    let mut media = Vec::new();
    for s in speakers {
        media.extend(
            db::one(st, "SELECT media_id FROM speakers WHERE id = ?", &[int(*s)])?
                .and_then(|r| id_of(&r, "media_id")),
        );
    }
    media.sort_unstable();
    media.dedup();
    for m in media.into_iter().take(500) {
        fusion_reads::catalog::write_sidecars(st, m)?;
    }
    Ok(())
}

/// These are this person, said by the user.
fn give(st: &Store, l: &[&May], name: &str) -> Result<()> {
    let speakers = pick(l, In::Speaker);
    if !speakers.is_empty() {
        st.name_speakers(name, &speakers)?;
        renamed(st, &speakers)?;
    }
    let faces = pick(l, In::Face);
    if !faces.is_empty() {
        faces::name(st, &faces, name)?;
    }
    let prints = pick(l, In::Print);
    if !prints.is_empty() {
        voices::confirm(st, name, &prints, false, None)?;
    }
    Ok(())
}

/// These aren't: never taken for them again.
fn take(st: &Store, l: &[&May], name: &str) -> Result<()> {
    let speakers = pick(l, In::Speaker);
    if !speakers.is_empty() {
        voices::reject(st, name, &speakers)?;
        // (those under their name lose it; the last of them keeps the person's name for the next question)
        let mine: Vec<i64> = l
            .iter()
            .filter(|m| {
                m.of == In::Speaker
                    && id_of(&m.row, "auto") == Some(0)
                    && id_of(&m.row, "voice_id").is_some()
            })
            .map(|m| m.id)
            .collect();
        if !mine.is_empty() {
            st.unname_speakers(&mine)?;
            renamed(st, &mine)?;
        }
    }
    voices::reject_prints(st, name, &pick(l, In::Print), false)?;
    let faces = pick(l, In::Face);
    if !faces.is_empty() {
        faces::reject(st, &faces, name)?;
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ nobody's yet

/// "Whose voice is this?" and "Who is this?": `value` is the name.
pub struct Whose {
    face: bool,
}

pub static WHOSE_VOICE: Whose = Whose { face: false };
pub static WHOSE_FACE: Whose = Whose { face: true };

impl Whose {
    fn asked(&self) -> &'static str {
        if self.face {
            "Who is this?"
        } else {
            "Whose voice is this?"
        }
    }

    fn topic(&self) -> &'static str {
        if self.face {
            "unnamed-faces"
        } else {
            "unnamed-voices"
        }
    }

    /// What nobody named, together: (the voice's or the group's number, its members).
    fn groups(&self, st: &Store) -> Result<Vec<(i64, Vec<May>)>> {
        let mut out: Vec<(i64, Vec<May>)> = Vec::new();
        let rows = if self.face {
            if !faces::here(st)? {
                return Ok(out);
            }
            db::all(
                st,
                "SELECT fp.grp AS g, fp.id, fp.resource_id, fp.face, fp.derivative_id, fp.quality, r.media_id, r.kind, \
                 COALESCE(m.name, r.name) AS file, COALESCE(m.title, r.title) AS title FROM face_prints fp JOIN resources r ON \
                 r.id = fp.resource_id LEFT JOIN media m ON m.id = r.media_id WHERE fp.voice_id IS NULL AND fp.grp IS NOT NULL \
                 AND r.state != 'trashed' ORDER BY fp.grp, fp.id",
                &[],
            )?
        } else {
            let music = fusion_reads::audioclass::not_music("sp.media_id");
            // (a recording of a dog or a bell has "speakers" too, and nobody in it to name)
            let words = fusion_confirm::words::spoken("sg.text");
            db::all(
                st,
                &format!(
                    "SELECT sp.voice_id AS g, sp.id, sp.media_id, sp.label, sp.seconds, sp.voice_id, 1 AS auto, m.name AS file, \
                     m.title, m.has_video FROM speakers sp JOIN voices v ON v.id = sp.voice_id JOIN media m ON m.id = \
                     sp.media_id WHERE v.auto = 1 AND {music} AND EXISTS (SELECT 1 FROM segments sg WHERE sg.media_id = \
                     sp.media_id AND {words}) ORDER BY sp.voice_id, sp.seconds DESC, sp.id"
                ),
                &[],
            )?
        };
        for r in rows {
            let g = id_of(&r, "g").unwrap_or(0);
            let of = if self.face { In::Face } else { In::Speaker };
            let file = id_of(&r, "media_id").map_or_else(
                || format!("x{}", id_of(&r, "resource_id").unwrap_or(0)),
                |m| format!("m{m}"),
            );
            let m = May {
                of,
                id: id_of(&r, "id").unwrap_or(0),
                alike: 1.0,
                file,
                row: r,
            };
            match out.last_mut() {
                Some(l) if l.0 == g => l.1.push(m),
                _ => out.push((g, vec![m])),
            }
        }
        // (a good face shows who it is)
        if self.face {
            for (_, l) in &mut out {
                l.sort_by_key(|m| !faces::good(&m.row));
            }
        }
        out.sort_by_key(|x| std::cmp::Reverse(x.1.len()));
        Ok(out)
    }
}

impl Kind for Whose {
    fn ask(&self) -> &'static str {
        if self.face { "face" } else { "voice" }
    }

    fn topics(&self) -> &'static [&'static str] {
        &["people"]
    }

    fn questions(&self, st: &Store, want: &Want) -> Result<Asked> {
        let marks = marks(st, self.topic())?;
        let wanted = wanted(st, want)?;
        let mut out = Asked::default();
        for (g, l) in self.groups(st)? {
            let l: Vec<&May> = l.iter().filter(|m| wanted(m)).collect();
            let Some(c) = l.first() else {
                continue;
            };
            out.total += 1;
            let n = l.len() as i64;
            out.finds += n;
            if out.questions.len() >= want.n {
                continue;
            }
            let later = marks.get(&g.to_string()).is_some_and(|m| m.1);
            let mut clip = clip_of(st, c)?;
            clip["confidence"] = Value::Null;
            let kind = clip["kind"].as_str().unwrap_or("sound").to_string();
            out.questions.push((
                if later { 0 } else { n },
                json!({"id": format!("{}-{g}", self.ask()), "ask": self.ask(), "topic": "people", "question": self.asked(),
                       "guess": null, "why": "Nobody has named them yet.", "person": null, "others": [], "clip": clip,
                       "covers": {"finds": n, "files": files(&l), "kinds": {kind: n}}}),
            ));
        }
        Ok(out)
    }

    fn answer(&self, st: &Store, id: i64, said: &Said) -> Result<Settled> {
        let (_, l) = self
            .groups(st)?
            .into_iter()
            .find(|x| x.0 == id)
            .ok_or_else(|| lookup_error(format!("there's no question {}-{id}", self.ask())))?;
        let l: Vec<&May> = l
            .iter()
            .filter(|m| !said.leave_out.contains(&m.id))
            .collect();
        let mut before = json!({"mark": id});
        let n = match said.answer.as_str() {
            "other" => {
                let v = said
                    .value
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| value_error("value: their name"))?;
                before["was"] = was(st, &l)?;
                give(st, &l, v)?;
                l.len() as i64
            }
            "unsure" => {
                before["later"] = json!(true);
                0
            }
            a => {
                return Err(value_error(format!(
                    "answer: other, with their name as the value, or unsure, not {a}"
                )));
            }
        };
        mark(st, self.topic(), id, "later", said.answer == "unsure")?;
        in_txn(st, |d| {
            log(
                d,
                &Entry {
                    ask: self.ask(),
                    question: self.asked(),
                    topic: "people",
                    answer: &said.answer,
                    value: said.value.as_deref(),
                    guess: json!({"shown": l.first().map(|m| m.key())}),
                    settled: n,
                    files: if n > 0 { files(&l) } else { 0 },
                    before,
                    via: &said.via,
                },
            )
        })
    }

    fn undo(&self, st: &Store, before: &Value) -> Result<()> {
        put_back(st, &before["was"])?;
        if before["later"] == json!(true) {
            mark(
                st,
                self.topic(),
                before["mark"].as_i64().unwrap_or(0),
                "later",
                false,
            )?;
        }
        Ok(())
    }
}

/// These kinds of question, known to `/api/questions` (once, as the app starts).
pub fn register() {
    fusion_confirm::kinds::add(&IsPerson);
    fusion_confirm::kinds::add(&WHOSE_VOICE);
    fusion_confirm::kinds::add(&WHOSE_FACE);
}
