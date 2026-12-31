//! "Is this Anna?" on a copy of the fixture's catalogue: a yes about the least alike settles all of a person's, a no
//! never asks about it again, Undo puts everything back; and a voice or a face nobody named, named once for all.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_confirm::kinds::{Kind, Said, Want};
use fusion_reads::api::Api;
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use super::{dir, fail, fixture, os};
use crate::who::{IsPerson, WHOSE_FACE, WHOSE_VOICE};
use fusion_resources::engine;

fn emb(x: f32, y: f32) -> Py {
    let n = x.hypot(y);
    Py::Bytes(
        [x / n, y / n, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    )
}

fn ask(k: &dyn Kind, st: &Store) -> Result<Vec<Value>> {
    let want = Want {
        n: 20,
        members: 6,
        ..Want::default()
    };
    Ok(k.questions(st, &want)?
        .questions
        .into_iter()
        .map(|q| q.1)
        .collect())
}

fn number(q: &Value) -> i64 {
    q["id"]
        .as_str()
        .and_then(|s| s.rsplit('-').next())
        .and_then(|s| s.parse().ok())
        .unwrap_or(-1)
}

fn said(answer: &str, value: Option<&str>, q: &Value) -> Said {
    Said {
        answer: answer.into(),
        value: value.map(str::to_string),
        find: q["clip"]["find"].as_i64(),
        leave_out: Vec::new(),
        via: "review".into(),
        all: serde_json::Map::new(),
    }
}

/// Everything an answer may change, as words.
fn state(st: &Store) -> Result<String> {
    let mut out = String::new();
    for q in [
        "SELECT sp.id, sp.voice_id, sp.grouped, v.name FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id ORDER BY sp.id",
        "SELECT id, voice_id, how, score, grp FROM face_prints ORDER BY id",
        "SELECT speaker_id, voice_id FROM speaker_rejects ORDER BY 1, 2",
        "SELECT print_id, voice_id FROM face_rejects ORDER BY 1, 2",
    ] {
        for r in db::all(st, q, &[])? {
            out += &pycompat::to_json(&Py::Dict(r)).to_string();
            out.push('\n');
        }
    }
    Ok(out)
}

fn last_undo(api: &Arc<Api>, st: &Store) -> Result<()> {
    let n = db::i(&db::scalar(st, "SELECT MAX(id) FROM confirm_answers", &[])?);
    let req = fusion_reads::api::Request {
        method: "POST".into(),
        body: json!({"undo": n}).to_string().into_bytes(),
        ..Default::default()
    };
    match fusion_confirm::api::route(api, "POST /api/questions/undo", &req) {
        Some(r) => r.map(|_| ()),
        None => Err(fail("no such route")),
    }
}

/// The tables, as the app has them once it has started and looked.
fn ready(st: &Store) -> Result<()> {
    crate::voices::ensure(st)?;
    crate::faces::ensure(st)?;
    // (naming writes the names beside a recording: not beside the repository's own)
    let here = std::path::Path::new(&st.path)
        .parent()
        .ok_or_else(|| fail("no home"))?
        .join("in");
    std::fs::create_dir_all(&here).map_err(os)?;
    let here = Py::Str(here.to_string_lossy().into_owned());
    db::exec(
        st,
        "UPDATE media SET path = ?1 || '/' || name, dir = ?1",
        &[here],
    )?;
    fusion_confirm::gather::catch_up(st, fusion_confirm::gather::A_LOOK).map(|_| ())
}

/// Four recordings' speakers: one said to be Anna's, two alike, one unlike.
fn voices(st: &Store) -> Result<Vec<i64>> {
    ready(st)?;
    db::exec(
        st,
        "UPDATE speakers SET voice_id = NULL, grouped = 0, centroid = NULL, seconds = 1",
        &[],
    )?;
    db::exec(st, "DELETE FROM voices", &[])?;
    let rows = db::all(
        st,
        "SELECT MIN(id) AS id FROM speakers GROUP BY media_id ORDER BY 1 LIMIT 4",
        &[],
    )?;
    let ids: Vec<i64> = rows.iter().filter_map(|r| db::i(db::at(r, "id"))).collect();
    assert_eq!(
        ids.len(),
        4,
        "the fixture has four recordings with speakers"
    );
    for (id, (x, y)) in ids
        .iter()
        .zip([(1.0, 0.0), (1.0, 0.2), (1.0, 0.6), (-1.0, 0.1)])
    {
        db::exec(
            st,
            "UPDATE speakers SET centroid = ?, model = 'test', seconds = 20 WHERE id = ?",
            &[
                Py::Bytes(fusion_catalogue::vec::blob(&[x, y, 0.0])),
                Py::Int((*id).into()),
            ],
        )?;
    }
    db::commit(st)?;
    st.name_speakers("Anna", &ids[..1])?;
    Ok(ids)
}

#[test]
fn a_yes_settles_a_persons_voices_everywhere_and_undo_puts_them_back() -> Result<()> {
    let d = dir("who-voices")?;
    let (_home, api) = fixture(&d)?;
    fusion_confirm::register();
    crate::who::register();
    let st = engine::open(&api.db_path())?;
    let ids = voices(&st)?;
    let q = ask(&IsPerson, &st)?;
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(q[0]["question"], "Is this Anna?");
    assert_eq!(q[0]["covers"]["finds"], 2);
    assert_eq!(
        q[0]["clip"]["find"].as_i64(),
        Some(ids[2]),
        "the least alike asks"
    );
    let before = state(&st)?;
    let n = number(&q[0]);
    let s = IsPerson.answer(&st, n, &said("yes", None, &q[0]))?;
    assert_eq!((s.settled, s.files), (2, 2));
    assert!(ask(&IsPerson, &st)?.is_empty());
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    // no: that one never again, and the next clip is the middle of the rest
    IsPerson.answer(&st, n, &said("no", None, &q[0]))?;
    let q = ask(&IsPerson, &st)?;
    assert_eq!(q[0]["clip"]["find"].as_i64(), Some(ids[1]), "{q:?}");
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    // somebody else
    let q = ask(&IsPerson, &st)?;
    IsPerson.answer(&st, n, &said("other", Some("Bella"), &q[0]))?;
    let who = db::scalar(
        &st,
        "SELECT v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.id = ?",
        &[Py::Int(ids[2].into())],
    )?;
    assert_eq!(who.to_str(), "Bella");
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    Ok(())
}

#[test]
fn voices_fusion_put_under_a_name_are_asked_about_and_unnamed_ones_named_once() -> Result<()> {
    let d = dir("who-auto")?;
    let (_home, api) = fixture(&d)?;
    fusion_confirm::register();
    crate::who::register();
    let st = engine::open(&api.db_path())?;
    let ids = voices(&st)?;
    st.group_speakers(None, 0.70, 8.0, false)?;
    // (the two alike went under Anna by themselves; the unlike one is somebody unknown)
    let q = ask(&IsPerson, &st)?;
    assert_eq!(q[0]["covers"]["finds"], 2, "{q:?}");
    let before = state(&st)?;
    IsPerson.answer(&st, number(&q[0]), &said("no", None, &q[0]))?;
    let left = db::scalar(
        &st,
        "SELECT voice_id FROM speakers WHERE id = ?",
        &[Py::Int(ids[2].into())],
    )?;
    assert!(matches!(left, Py::None), "no longer Anna's");
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    // a recording where nothing was said, only heard, has nobody to name
    db::exec(
        &st,
        "CREATE TEMP TABLE said AS SELECT id, text FROM segments",
        &[],
    )?;
    db::exec(&st, "UPDATE segments SET text = '*Gunshot*'", &[])?;
    assert!(ask(&WHOSE_VOICE, &st)?.is_empty());
    db::exec(
        &st,
        "UPDATE segments SET text = (SELECT text FROM said WHERE said.id = segments.id)",
        &[],
    )?;
    let q = ask(&WHOSE_VOICE, &st)?;
    assert_eq!(q.len(), 1, "{q:?}");
    WHOSE_VOICE.answer(&st, number(&q[0]), &said("other", Some("Carl"), &q[0]))?;
    assert!(ask(&WHOSE_VOICE, &st)?.is_empty());
    assert!(
        !ask(&IsPerson, &st)?.iter().any(|q| q["person"] == "Carl"),
        "what a person said isn't asked again"
    );
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    Ok(())
}

#[test]
fn faces_are_asked_about_the_same_way() -> Result<()> {
    let d = dir("who-faces")?;
    let (_home, api) = fixture(&d)?;
    fusion_confirm::register();
    crate::who::register();
    let st = engine::open(&api.db_path())?;
    ready(&st)?;
    let mut faces = Vec::new();
    for (i, (x, y)) in [(1.0, 0.0), (1.0, 0.2), (1.0, 0.5), (-1.0, 0.0), (-1.0, 0.1)]
        .into_iter()
        .enumerate()
    {
        let pic = d.0.join(format!("p{i}.txt"));
        std::fs::write(&pic, format!("picture {i}\n")).map_err(os)?;
        let got = pycompat::to_json(&fusion_resources::model::find_path(
            &st,
            &pic.to_string_lossy(),
            true,
        )?);
        let rid: i64 = got["ref"]
            .as_str()
            .and_then(|s| s.strip_prefix('x'))
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| fail(format!("{got}")))?;
        db::exec(
            &st,
            "INSERT INTO face_prints(resource_id, face, model, emb, quality) VALUES (?, 'face=000', ?, ?, ?)",
            &[
                Py::Int(rid.into()),
                Py::Str(fusion_images::faces::EMBED_MODEL_NAME.into()),
                emb(x, y),
                Py::Str(
                    json!({"sharpness": 1.0, "frontal": 1.0, "size": 200, "score": 0.9})
                        .to_string(),
                ),
            ],
        )?;
        faces.push(
            db::i(&db::scalar(&st, "SELECT MAX(id) FROM face_prints", &[])?)
                .ok_or_else(|| fail("no print"))?,
        );
    }
    db::commit(&st)?;
    db::exec(&st, "UPDATE speakers SET centroid = NULL", &[])?;
    db::commit(&st)?;
    crate::faces::name(&st, &faces[..1], "Anna")?;
    db::exec(
        &st,
        "UPDATE face_prints SET voice_id = (SELECT id FROM voices WHERE name = 'Anna'), how = 'matched', score = .5 WHERE id = ?",
        &[Py::Int(faces[2].into())],
    )?;
    db::exec(
        &st,
        "UPDATE face_prints SET grp = 7 WHERE id IN (?, ?)",
        &[Py::Int(faces[3].into()), Py::Int(faces[4].into())],
    )?;
    db::commit(&st)?;
    let before = state(&st)?;
    let q: Vec<Value> = ask(&IsPerson, &st)?;
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(q[0]["clip"]["find"].as_i64(), Some(faces[2]), "{q:?}");
    let n = number(&q[0]);
    assert_eq!(n % 2, 1, "about a face");
    let covered = q[0]["covers"]["finds"].as_i64();
    let s = IsPerson.answer(&st, n, &said("yes", None, &q[0]))?;
    assert_eq!(Some(s.settled), covered);
    // (which clip they were shown is kept: it's what the Same or not? model learns from)
    let guess = db::scalar(
        &st,
        "SELECT guess FROM confirm_answers ORDER BY id DESC LIMIT 1",
        &[],
    )?
    .to_str();
    let guess: Value = serde_json::from_str(&guess).map_err(|e| fail(e.to_string()))?;
    assert_eq!(guess["shown"], json!(format!("f{}", faces[2])), "{guess}");
    assert!(ask(&IsPerson, &st)?.is_empty());
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    IsPerson.answer(&st, n, &said("no", None, &q[0]))?;
    assert!(
        !ask(&IsPerson, &st)?
            .iter()
            .any(|q| q["clip"]["find"].as_i64() == Some(faces[2]))
    );
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    let q = ask(&WHOSE_FACE, &st)?;
    assert_eq!((q.len(), &q[0]["covers"]["finds"]), (1, &json!(2)), "{q:?}");
    WHOSE_FACE.answer(&st, number(&q[0]), &said("other", Some("Dora"), &q[0]))?;
    assert!(ask(&WHOSE_FACE, &st)?.is_empty());
    last_undo(&api, &st)?;
    assert_eq!(state(&st)?, before);
    Ok(())
}
