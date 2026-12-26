//! A person's suggested voices and faces (the person page's Voices and Faces tabs), on a copy of the fixture's
//! catalogue: speakers that sound like them and aren't theirs, each with a clip to listen to, turned down for good and
//! taken back; faces that look like them, without the ones the user named for someone else, confirmed and turned down.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use super::{dir, fail, fixture, os};
use fusion_resources::engine;

type Route = fn(&Arc<Api>, &str, &Request) -> Option<Result<Reply>>;

fn call(
    api: &Arc<Api>,
    handler: Route,
    route: &str,
    params: &[(&str, &str)],
    query: &[(&str, &str)],
    body: Value,
) -> (u16, Value) {
    let req = Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        query: query
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
        ..Request::default()
    };
    let reply = match handler(api, route, &req) {
        Some(Ok(r)) => r,
        Some(Err(e)) => fusion_reads::api::failure(&e, ""),
        None => return (404, Value::Null),
    };
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn ids(v: &Value, key: &str) -> Vec<i64> {
    v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["id"].as_i64())
        .collect()
}

#[test]
fn voices_like_a_person_suggested_heard_and_turned_down() -> Result<()> {
    let d = dir("suggest-voices")?;
    let (_home, api) = fixture(&d)?;
    let st = engine::open(&api.db_path())?;
    let route: Route = crate::voices::route;
    // everyone else's speakers, however unlike (min -1), none of them Ali's, each with a clip of at most 8 s
    let all = crate::voices::suggestions(&st, "Ali", -1.0, 200)?;
    let found = all["suggestions"].as_array().cloned().unwrap_or_default();
    assert!(!found.is_empty(), "{all}");
    assert!(found.iter().all(|s| s["person"] != "Ali"), "{all}");
    assert!(
        found
            .windows(2)
            .all(|w| w[0]["similarity"].as_f64() >= w[1]["similarity"].as_f64()),
        "most alike first: {all}"
    );
    for s in &found {
        if let (Some(a), Some(b)) = (s["clip"]["t0"].as_f64(), s["clip"]["t1"].as_f64()) {
            assert!(b >= a && b - a <= 8.0 + 1e-9, "{s}");
        }
    }
    assert!(
        found.iter().any(|s| s["clip"].is_object()),
        "a clip to listen to: {all}"
    );
    // the default bar leaves out what's unlike
    let near = crate::voices::suggestions(&st, "Ali", crate::voices::SUGGEST_AT, 200)?;
    assert!(
        near["suggestions"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|s| s["similarity"].as_f64() >= Some(crate::voices::SUGGEST_AT)),
        "{near}"
    );
    // Ali's own speakers, each with a clip
    let (code, clips) = call(
        &api,
        route,
        "GET /api/voices/{name}/clips",
        &[("name", "ali")],
        &[],
        Value::Null,
    );
    assert_eq!(code, 200, "{clips}");
    let own = db::all(
        &st,
        "SELECT sp.id FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE v.name = 'Ali'",
        &[],
    )?;
    assert!(!own.is_empty());
    assert!(
        own.iter()
            .all(|r| clips["clips"].get(db::at(r, "id").to_str()).is_some()),
        "{clips}"
    );
    // "not Ali": never suggested again, until taken back
    let first = found[0]["id"].as_i64().ok_or_else(|| fail("no id"))?;
    let (code, said) = call(
        &api,
        route,
        "POST /api/voices/{name}/reject",
        &[("name", "Ali")],
        &[],
        json!({"ids": [first]}),
    );
    assert_eq!(code, 200, "{said}");
    let (_, again) = call(
        &api,
        route,
        "GET /api/voices/{name}/suggestions",
        &[("name", "Ali")],
        &[("min", "-1"), ("limit", "200")],
        Value::Null,
    );
    assert!(!ids(&again, "suggestions").contains(&first), "{again}");
    assert_eq!(ids(&again, "suggestions").len(), found.len() - 1, "{again}");
    let (code, _) = call(
        &api,
        route,
        "POST /api/voices/{name}/unreject",
        &[("name", "Ali")],
        &[],
        json!({"ids": [first]}),
    );
    assert_eq!(code, 200);
    let (_, back) = call(
        &api,
        route,
        "GET /api/voices/{name}/suggestions",
        &[("name", "Ali")],
        &[("min", "-1"), ("limit", "200")],
        Value::Null,
    );
    assert!(ids(&back, "suggestions").contains(&first), "{back}");
    // asking twice is the same as once; nobody by that name, or no ids, says so
    call(
        &api,
        route,
        "POST /api/voices/{name}/reject",
        &[("name", "Ali")],
        &[],
        json!({"ids": [first]}),
    );
    let (code, _) = call(
        &api,
        route,
        "POST /api/voices/{name}/reject",
        &[("name", "Ali")],
        &[],
        json!({"ids": [first]}),
    );
    assert_eq!(code, 200);
    let n = db::scalar(&st, "SELECT COUNT(*) FROM speaker_rejects", &[])?;
    assert_eq!(n, Py::Int(1.into()));
    let (code, _) = call(
        &api,
        route,
        "GET /api/voices/{name}/suggestions",
        &[("name", "Nobody At All")],
        &[],
        Value::Null,
    );
    assert_eq!(code, 404);
    let (code, _) = call(
        &api,
        route,
        "POST /api/voices/{name}/reject",
        &[("name", "Ali")],
        &[],
        json!({}),
    );
    assert_eq!(code, 400);
    // another route isn't these
    assert!(
        call(
            &api,
            route,
            "GET /api/voices/{name}/merges",
            &[("name", "Ali")],
            &[],
            Value::Null
        )
        .1
        .is_null()
    );
    Ok(())
}

fn emb(v: [f32; 3]) -> Py {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    Py::Bytes(
        v.iter()
            .flat_map(|x| (x / n).to_le_bytes())
            .collect::<Vec<u8>>(),
    )
}

#[test]
fn faces_like_a_person_suggested_confirmed_and_turned_down() -> Result<()> {
    let d = dir("suggest-faces")?;
    let (_home, api) = fixture(&d)?;
    let st = engine::open(&api.db_path())?;
    let route: Route = crate::faces::route;
    crate::faces::ensure(&st)?;
    let pics = d.0.join("pics");
    std::fs::create_dir_all(&pics).map_err(os)?;
    let pic = pics.join("a.txt");
    std::fs::write(&pic, "a picture\n").map_err(os)?;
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
    let model = fusion_images::faces::EMBED_MODEL_NAME;
    let put = |face: &str, v: [f32; 3]| -> Result<i64> {
        db::exec(
            &st,
            "INSERT INTO face_prints(resource_id, face, model, emb) VALUES (?, ?, ?, ?)",
            &[
                Py::Int(rid.into()),
                Py::Str(face.into()),
                Py::Str(model.into()),
                emb(v),
            ],
        )?;
        db::i(&db::scalar(&st, "SELECT MAX(id) FROM face_prints", &[])?)
            .ok_or_else(|| fail("no print"))
    };
    let ali = put("face=000", [1.0, 0.0, 0.0])?;
    let alike = put("face=001", [0.9, 0.2, 0.0])?;
    let sara_named = put("face=002", [0.95, 0.1, 0.0])?;
    let sara_matched = put("face=003", [0.8, 0.3, 0.0])?;
    let unlike = put("face=004", [-1.0, 0.0, 0.0])?;
    db::commit(&st)?;
    crate::faces::name(&st, &[ali], "Ali")?;
    crate::faces::name(&st, &[sara_named, sara_matched], "Sara")?;
    db::exec(
        &st,
        "UPDATE face_prints SET how = 'matched' WHERE id = ?",
        &[Py::Int(sara_matched.into())],
    )?;
    db::commit(&st)?;
    let (code, s) = call(
        &api,
        route,
        "GET /api/faces/suggestions",
        &[],
        &[("person", "ali")],
        Value::Null,
    );
    assert_eq!(code, 200, "{s}");
    // the unnamed lookalike and the face Fusion took for Sara; not Sara's named one, Ali's own, or the unlike one
    let got = ids(&s, "suggestions");
    assert_eq!(got.len(), 2, "{s}");
    assert!(got.contains(&alike) && got.contains(&sara_matched), "{s}");
    assert!(
        !got.contains(&unlike) && !got.contains(&sara_named) && !got.contains(&ali),
        "{s}"
    );
    assert!(
        s["suggestions"][0]["similarity"].as_f64() >= s["suggestions"][1]["similarity"].as_f64(),
        "{s}"
    );
    // "not Ali": gone, and Sara's match is left as it is
    let (code, _) = call(
        &api,
        route,
        "POST /api/faces/reject",
        &[],
        &[],
        json!({"prints": [alike], "name": "Ali"}),
    );
    assert_eq!(code, 200);
    let (_, s) = call(
        &api,
        route,
        "GET /api/faces/suggestions",
        &[],
        &[("person", "Ali")],
        Value::Null,
    );
    assert_eq!(ids(&s, "suggestions"), vec![sara_matched], "{s}");
    // confirmed: Sara's match becomes Ali's, named
    crate::faces::name(&st, &[sara_matched], "Ali")?;
    let theirs = crate::faces::prints(&st, Some("Ali"), None, None, 10)?;
    assert_eq!(ids(&theirs, "prints").len(), 2, "{theirs}");
    let (_, s) = call(
        &api,
        route,
        "GET /api/faces/suggestions",
        &[],
        &[("person", "Ali")],
        Value::Null,
    );
    assert!(ids(&s, "suggestions").is_empty(), "{s}");
    // taken back
    let (code, _) = call(
        &api,
        route,
        "POST /api/faces/unreject",
        &[],
        &[],
        json!({"prints": [alike], "name": "Ali"}),
    );
    assert_eq!(code, 200);
    let (_, s) = call(
        &api,
        route,
        "GET /api/faces/suggestions",
        &[],
        &[("person", "Ali")],
        Value::Null,
    );
    assert_eq!(ids(&s, "suggestions"), vec![alike], "{s}");
    // rejecting a face that was matched to them takes the name off
    db::exec(
        &st,
        "UPDATE face_prints SET voice_id = (SELECT voice_id FROM face_prints WHERE id = ?), how = 'matched' WHERE id = ?",
        &[Py::Int(ali.into()), Py::Int(alike.into())],
    )?;
    db::commit(&st)?;
    crate::faces::reject(&st, &[alike], "Ali")?;
    let p = crate::faces::prints(&st, None, None, Some(rid), 10)?;
    let row = p["prints"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["id"] == alike)
        .cloned()
        .unwrap_or_default();
    assert_eq!(row["person"], Value::Null, "{p}");
    // a person nobody has a face for: nothing to suggest; no person or no name says so
    let (code, s) = call(
        &api,
        route,
        "GET /api/faces/suggestions",
        &[],
        &[("person", "Hina")],
        Value::Null,
    );
    assert_eq!((code, ids(&s, "suggestions").len()), (200, 0), "{s}");
    assert_eq!(
        call(
            &api,
            route,
            "GET /api/faces/suggestions",
            &[],
            &[],
            Value::Null
        )
        .0,
        400
    );
    assert_eq!(
        call(
            &api,
            route,
            "POST /api/faces/reject",
            &[],
            &[],
            json!({"prints": [alike]})
        )
        .0,
        400
    );
    Ok(())
}

/// A print of `dim` numbers pointing mostly along `axis`, nudged by `nudge` along the next one.
fn along(dim: usize, axis: usize, nudge: f32) -> Py {
    let mut v = vec![0.0f32; dim];
    v[axis % dim] = 1.0;
    v[(axis + 1) % dim] = nudge;
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    Py::Bytes(v.iter().flat_map(|x| (x / n).to_le_bytes()).collect())
}

#[test]
fn faces_matched_to_strangers_are_matched_again_by_the_new_rules() -> Result<()> {
    // invented prints (ADR-091): Ali named on three good faces; under the old rules Fusion had taken a stranger for
    // Ali (through one rough face it had learnt as his example) and a tiny blurred face too
    let d = dir("rematch-faces")?;
    let (home, api) = fixture(&d)?;
    let st = engine::open(&api.db_path())?;
    let route: Route = crate::faces::route;
    crate::faces::ensure(&st)?;
    let pics = d.0.join("pics");
    std::fs::create_dir_all(&pics).map_err(os)?;
    let mut rids = Vec::new();
    for n in 0..6 {
        let pic = pics.join(format!("p{n}.txt"));
        std::fs::write(&pic, format!("picture {n}\n")).map_err(os)?;
        let got = pycompat::to_json(&fusion_resources::model::find_path(
            &st,
            &pic.to_string_lossy(),
            true,
        )?);
        rids.push(
            got["ref"]
                .as_str()
                .and_then(|s| s.strip_prefix('x'))
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or_else(|| fail(format!("{got}")))?,
        );
    }
    let model = fusion_images::faces::EMBED_MODEL_NAME;
    let good = json!({"quality": {"sharp": true, "frontal": true, "size": 96.0}});
    let rough = json!({"quality": {"sharp": false, "frontal": true, "size": 22.0}});
    let put = |rid: i64, emb: Py, q: &Value| -> Result<i64> {
        db::exec(
            &st,
            "INSERT INTO face_prints(resource_id, face, model, emb, quality) VALUES (?, 'face=000', ?, ?, ?)",
            &[
                Py::Int(rid.into()),
                Py::Str(model.into()),
                emb,
                Py::Str(q.to_string()),
            ],
        )?;
        db::i(&db::scalar(&st, "SELECT MAX(id) FROM face_prints", &[])?)
            .ok_or_else(|| fail("no print"))
    };
    let ali: Vec<i64> = vec![
        put(rids[0], along(8, 0, 0.0), &good)?,
        put(rids[1], along(8, 0, 0.1), &good)?,
        put(rids[2], along(8, 0, -0.1), &good)?,
    ];
    let learnt_rough = put(rids[3], along(8, 4, 0.0), &rough)?;
    let stranger = put(rids[4], along(8, 4, 0.05), &good)?;
    let ali_again = put(rids[5], along(8, 0, 0.05), &good)?;
    db::commit(&st)?;
    crate::faces::name(&st, &ali, "Ali")?;
    // the old rules' doing: the rough face learnt as Ali's example, the stranger matched through it
    for id in [learnt_rough, stranger] {
        db::exec(
            &st,
            "UPDATE face_prints SET voice_id = (SELECT voice_id FROM face_prints WHERE id = ?), how = 'matched', \
             example = 1 WHERE id = ?",
            &[Py::Int(ali[0].into()), Py::Int(id.into())],
        )?;
    }
    db::commit(&st)?;
    // a file from before has no rules: the page offers to match again
    std::fs::write(
        home.join(crate::faces::FILE),
        r#"{"recognize": true, "name_at": 0.4, "learn_at": 0.6, "group_at": 0.45}"#,
    )
    .map_err(os)?;
    assert_eq!(crate::faces::load(&home).rules, 1);
    let (code, done) = call(
        &api,
        route,
        "POST /api/faces/rematch",
        &[],
        &[],
        Value::Null,
    );
    assert_eq!(code, 200, "{done}");
    assert_eq!(crate::faces::load(&home).rules, crate::faces::RULES);
    let theirs = ids(
        &crate::faces::prints(&st, Some("Ali"), None, None, 50)?,
        "prints",
    );
    // Ali keeps his named faces and gets the one that is really him; the stranger and the rough face are not his
    assert!(ali.iter().all(|a| theirs.contains(a)), "{theirs:?}");
    assert!(theirs.contains(&ali_again), "{theirs:?} {done}");
    assert!(
        !theirs.contains(&stranger) && !theirs.contains(&learnt_rough),
        "{theirs:?}"
    );
    assert_eq!(done["changed"], 3, "{done}");
    // the rough face is in no group (too rough to tell); the stranger is in one of her own
    let o = crate::faces::overview(&st, &crate::faces::load(&home))?;
    assert_eq!(
        (o["unsure"].as_i64(), o["groups"].as_array().map(Vec::len)),
        (Some(1), Some(1)),
        "{o}"
    );
    // a rough face named by hand is theirs, but not an example to match others by
    crate::faces::name(&st, &[learnt_rough], "Sara")?;
    let ex = db::i(&db::scalar(
        &st,
        "SELECT example FROM face_prints WHERE id = ?",
        &[Py::Int(learnt_rough.into())],
    )?);
    assert_eq!(ex, Some(0));
    // the stranger's group: lookalikes to add (Ali's matched face, not his named ones), and taken out of the group
    let g = o["groups"][0]["group"].as_i64().unwrap_or(0);
    let (code, s) = call(
        &api,
        route,
        "GET /api/faces/suggestions",
        &[],
        &[("group", &g.to_string()), ("min", "0")],
        Value::Null,
    );
    assert_eq!(code, 200, "{s}");
    let got = ids(&s, "suggestions");
    assert!(
        got.contains(&ali_again) && !got.contains(&ali[0]) && !got.contains(&stranger),
        "{s}"
    );
    // Ali's suggestions at a low bar: the stranger, below his own faces' score; at a high bar, none
    let (_, s) = call(
        &api,
        route,
        "GET /api/faces/suggestions",
        &[],
        &[("person", "Ali"), ("min", "0.9")],
        Value::Null,
    );
    assert!(ids(&s, "suggestions").is_empty(), "{s}");
    // Ali's matched face added to the group (no longer his), then the stranger taken out of it
    let (code, u) = call(
        &api,
        route,
        "POST /api/faces/group",
        &[],
        &[],
        json!({"prints": [ali_again, ali[0]], "group": g}),
    );
    // his named face is left as it is
    assert_eq!((code, u["faces"].as_i64()), (200, Some(1)), "{u}");
    let members = ids(
        &crate::faces::prints(&st, None, Some(g), None, 50)?,
        "prints",
    );
    assert!(
        members.contains(&ali_again) && members.contains(&stranger),
        "{members:?}"
    );
    let (code, u) = call(
        &api,
        route,
        "POST /api/faces/group",
        &[],
        &[],
        json!({"prints": [stranger]}),
    );
    assert_eq!((code, u["faces"].as_i64()), (200, Some(1)), "{u}");
    let members = ids(
        &crate::faces::prints(&st, None, Some(g), None, 50)?,
        "prints",
    );
    assert_eq!(members, vec![ali_again]);
    Ok(())
}

/// Speakers a workflow found (`voice.index`), in a file that isn't a recording: suggested with the recordings', named
/// and turned down, and what the person said stands when the workflow runs again.
#[test]
fn voices_a_workflow_found_are_suggested_too() -> Result<()> {
    use crate::voices::{self, NAME_AT, Print, SUGGEST_AT};
    let d = dir("suggest-prints")?;
    let (_home, api) = fixture(&d)?;
    let st = engine::open(&api.db_path())?;
    let route: Route = voices::route;
    let docs = d.0.join("docs");
    std::fs::create_dir_all(&docs).map_err(os)?;
    let clip = docs.join("visit.txt");
    std::fs::write(&clip, "a visit\n").map_err(os)?;
    let rid = super::search::added(&st, &clip)?;
    let ali = voices::person_print(&st, "Ali")?.ok_or_else(|| fail("Ali has no voice"))?;
    let print = |v: &[f32]| Print {
        speaker: "S1".into(),
        model: "demo".into(),
        vector: v.to_vec(),
    };
    // a bar no voice reaches: kept, named after nobody
    let index = |v: &[f32], at: f64| {
        voices::index(
            &st,
            rid,
            &[print(v)],
            &[Some(12.0)],
            &[Some((3.0, 9.0))],
            at,
        )
    };
    let id = index(&ali, 1.1)?[0].0;
    let ask = |who: &str| -> Result<Vec<Value>> {
        Ok(
            voices::suggestions(&st, who, SUGGEST_AT, 200)?["suggestions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["print"].is_i64())
                .cloned()
                .collect(),
        )
    };
    let said = |path: &str, body: Value| call(&api, route, path, &[("name", "Ali")], &[], body);
    let found = ask("Ali")?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["print"], json!(id));
    assert_eq!(found[0]["ref"], json!(format!("x{rid}")));
    assert_eq!(found[0]["clip"], json!({"t0": 3.0, "t1": 9.0}));
    assert_eq!(found[0]["person"], Value::Null);
    // it's Ali: no longer suggested, the file is one of his, and a run that finds nobody close enough keeps it
    let (code, done) = said("POST /api/voices/{name}/prints", json!({"prints": [id]}));
    assert_eq!((code, done["changed"].clone()), (200, json!(1)), "{done}");
    assert!(ask("Ali")?.is_empty());
    let theirs = fusion_resources::people::of_person(&st, "Ali", None, 50)?;
    let theirs = pycompat::to_json(&theirs);
    assert_eq!(theirs["items"][0]["how"], json!("heard in it"), "{theirs}");
    assert_eq!(index(&ali, 1.1)?[0].2.as_deref(), Some("Ali"));
    // and counts in the people graph, with someone else heard in the same file
    let hina = voices::person_print(&st, "Hina")?.ok_or_else(|| fail("Hina has no voice"))?;
    let together = || -> Result<i64> {
        let (names, pairs) = fusion_reads::people_graph::read(&st)?;
        let is = |i: usize, who: &str| names.get(i).is_some_and(|n| n == who);
        Ok(pairs
            .iter()
            .filter(|(a, b, _)| is(*a, "Ali") && is(*b, "Hina") || is(*a, "Hina") && is(*b, "Ali"))
            .map(|(_, _, n)| *n)
            .sum())
    };
    let before = together()?;
    let two = [
        print(&ali),
        Print {
            speaker: "S2".into(),
            ..print(&hina)
        },
    ];
    let named = voices::index(&st, rid, &two, &[None, None], &[None, None], 0.99)?;
    assert_eq!(named[1].2.as_deref(), Some("Hina"));
    assert_eq!(together()?, before + 1);
    index(&ali, 1.1)?;
    assert_eq!(together()?, before);
    // taken back: nobody's, suggested again
    let (code, _) = said(
        "POST /api/voices/{name}/prints",
        json!({"prints": [id], "undo": true}),
    );
    assert_eq!(code, 200);
    assert_eq!(ask("Ali")?.len(), 1);
    // not Ali: never suggested, nor named after him by a later run, however alike
    let (code, _) = said("POST /api/voices/{name}/reject", json!({"prints": [id]}));
    assert_eq!(code, 200);
    assert!(ask("Ali")?.is_empty());
    assert_ne!(index(&ali, NAME_AT)?[0].2.as_deref(), Some("Ali"));
    // until it's taken back
    let (code, _) = said("POST /api/voices/{name}/unreject", json!({"prints": [id]}));
    assert_eq!(code, 200);
    assert_eq!(index(&ali, NAME_AT)?[0].2.as_deref(), Some("Ali"));
    // another voice under the same label: what was said about the old one doesn't hold for it
    said("POST /api/voices/{name}/prints", json!({"prints": [id]}));
    let other: Vec<f32> = ali.iter().map(|x| -x).collect();
    assert_eq!(index(&other, 0.99)?[0].2, None);
    let (code, _) = said("POST /api/voices/{name}/prints", json!({}));
    assert_eq!(code, 400);
    Ok(())
}
