//! Datasets in a copy of the fixture's catalogue.

use fusion_config::Result;
use serde_json::{Value, json};

use super::{call, fail, fixture, tables};
use crate::export;
use crate::keys::InstallKey;
use crate::mask::{Masker, Names};
use crate::rows::{At, Example, Row, Trace, version_digest};
use crate::schema;
use crate::source;
use crate::store::{self, Decision, Freeze, Origin};

/// Invented PII, put into the texts the tests mask: none of it may be stored.
const ORIGINALS: [&str; 7] = [
    "Khan",
    "0412 345 678",
    "priya.raman@example.com",
    "4111 1111 1111 1111",
    "GB82 WEST 1234 5698 7654 32",
    "12 Queen Street",
    "hunter2",
];

fn masker(st: &fusion_catalogue::Store, owner: &[String], slug: &str) -> Result<Masker> {
    let (names, rules, problems) = source::names(st, owner)?;
    assert!(problems.is_empty(), "{problems:?}");
    Ok(Masker::new(
        names,
        rules,
        InstallKey::from_bytes([42; 32]).dataset(slug),
    ))
}

/// Examples as `data.pairs.llm` makes them, from invented text with PII in it, masked.
fn examples(m: &Masker, dataset: &str) -> Vec<Example> {
    let raw = [
        (
            "Other 1: did Khan send the quote?\nMe: yes, call Khan on 0412 345 678 or mail priya.raman@example.com",
            "Who has the contractor's quote?",
            "Khan has it: call him on 0412 345 678.",
        ),
        (
            "Me: the card 4111 1111 1111 1111 is for the cloud bill, the refund goes to GB82 WEST 1234 5698 7654 32",
            "Which card pays the cloud bill?",
            "The card ending in the numbers I read out; refunds go to the GB82 WEST 1234 5698 7654 32 account.",
        ),
        (
            "Me: the office moved to 12 Queen Street, and the repo is https://sam:hunter2@git.example.com/x.git",
            "Where is the office now?",
            "At 12 Queen Street, and Khan has the keys.",
        ),
    ];
    raw.iter()
        .enumerate()
        .map(|(n, (context, q, a))| {
            let (context, mut pii) = m.mask("data.context", context);
            let (input, p1) = m.mask("input", q);
            let (output, p2) = m.mask("output", a);
            pii.extend(p1);
            pii.extend(p2);
            let mut row = Row::new("pair", input, output);
            row.data = json!({"context": context, "topics": ["Work and tech"]});
            row.pii = pii;
            let mut trace = Trace::default();
            trace.step("data.mask@1");
            trace.step("data.pairs.llm@1");
            trace
                .models
                .insert("pairs".into(), "llm:main/fake-1".into());
            let mut e = Example::new(
                row,
                At {
                    idx0: Some(n as i64 * 2),
                    idx1: Some(n as i64 * 2 + 1),
                    t0: Some(n as f64 * 10.0),
                    t1: Some(n as f64 * 10.0 + 8.0),
                    passage: Some(n),
                },
                trace,
                Some(dataset.into()),
            );
            e.split = Some(crate::shape::split_of("fusion-1", "ck:recording-2", 80, 10).into());
            e
        })
        .collect()
}

/// Every text the dataset tables hold, joined.
fn stored_text(st: &fusion_catalogue::Store) -> Result<String> {
    let mut all = String::new();
    for table in schema::TABLES {
        let rows = fusion_reads::db::all(st, &format!("SELECT * FROM {table}"), &[])?;
        for r in rows {
            for (_, v) in r.0.iter() {
                all.push_str(&v.to_str());
                all.push('\n');
            }
        }
    }
    Ok(all)
}

#[test]
fn readers_make_nothing() -> Result<()> {
    let h = fixture("readers")?;
    let before = tables(&h.api)?;
    assert_eq!(schema::here(&*h.api.store()?)?.version, 0);
    for (route, params, query) in [
        ("GET /api/datasets", vec![], vec![]),
        (
            "GET /api/datasets/{id}",
            vec![("id", "work-tech-qa")],
            vec![],
        ),
        (
            "GET /api/datasets/{id}/review",
            vec![("id", "work-tech-qa")],
            vec![],
        ),
        ("GET /api/datasets/{id}/versions", vec![("id", "1")], vec![]),
        ("GET /api/ontology/{kind}", vec![("kind", "topics")], vec![]),
        (
            "GET /api/ontology/{kind}",
            vec![("kind", "classes")],
            vec![("x", "1")],
        ),
    ] {
        let (status, body) = call(&h.api, route, &params, &query, "");
        assert!(status == 200 || status == 404, "{route}: {status} {body}");
    }
    let (status, body) = call(&h.api, "GET /api/datasets", &[], &[], "");
    assert_eq!((status, body["datasets"].clone()), (200, json!([])));
    assert_eq!(body["builtin"][0]["slug"], json!("work-tech-qa"));
    assert_eq!(tables(&h.api)?, before, "a GET made a table");
    let (status, _) = call(
        &h.api,
        "GET /api/ontology/{kind}",
        &[("kind", "nope")],
        &[],
        "",
    );
    assert_eq!(status, 404);
    Ok(())
}

#[test]
fn the_schema_steps() -> Result<()> {
    let h = fixture("schema")?;
    let st = h.api.store()?;
    let listing = |st: &fusion_catalogue::Store| -> Result<Vec<String>> {
        Ok(fusion_reads::db::all(
            st,
            "SELECT type, name, sql FROM sqlite_master WHERE name LIKE 'onto%' OR name LIKE 'dataset%' OR name = 'pii_rules' \
             ORDER BY name",
            &[],
        )?
        .iter()
        .map(|r| format!("{}|{}|{}", r.0[0].1.to_str(), r.0[1].1.to_str(), r.0[2].1.to_str()))
        .collect())
    };
    // one step at a time, then the rest: the same as all at once
    let done = schema::SCHEMA.upgrade(&st, 1)?;
    assert_eq!(done.version, 1);
    assert!(
        tables(&h.api)?.contains(&"onto_topics".to_string())
            && !tables(&h.api)?.contains(&"datasets".to_string())
    );
    schema::SCHEMA.forget(&st);
    assert_eq!(schema::ensure(&st)?, 2);
    let stepwise = listing(&st)?;
    let h2 = fixture("schema2")?;
    let st2 = h2.api.store()?;
    assert_eq!(schema::ensure(&st2)?, 2);
    assert_eq!(listing(&st2)?, stepwise);
    for t in schema::TABLES {
        assert!(tables(&h2.api)?.contains(&t.to_string()), "{t}");
    }
    // again: nothing to do
    schema::SCHEMA.forget(&st2);
    let again = schema::SCHEMA.ensure(&st2)?;
    assert!(again.ran.is_empty() && again.version == 2, "{again:?}");
    // a newer build's catalogue is left alone
    fusion_reads::db::exec(
        &st2,
        "UPDATE meta SET value = '3' WHERE key = ?",
        &[pycompat::Py::Str(schema::KEY.into())],
    )?;
    fusion_reads::db::commit(&st2)?;
    schema::SCHEMA.forget(&st2);
    let newer = schema::SCHEMA.ensure(&st2)?;
    assert!(newer.newer && newer.version == 3, "{newer:?}");
    Ok(())
}

#[test]
fn the_owner_and_the_names() -> Result<()> {
    let h = fixture("owner")?;
    let st = h.api.store()?;
    // Ali's voice is voice 2 (the graph's Ali is linked to it)
    assert_eq!(source::owner_voices(&st, &["ali".into()])?, vec![2]);
    assert_eq!(
        source::owner_voices(&st, &["Nobody".into()])?,
        Vec::<i64>::new()
    );
    assert!(source::owner_voices(&st, &[])?.is_empty());
    // recording 2: Ali is S1
    let sel = source::lines(&st, 2, &[2])?;
    assert_eq!(sel.lines.len(), 36);
    assert_eq!(sel.me_lines, 18);
    assert_eq!(sel.others, 1);
    assert_eq!(sel.lines[0].who, "me");
    assert_eq!(sel.lines[1].who, "other 1");
    assert!(
        sel.lines
            .iter()
            .all(|l| !l.who.contains("S1") && !l.who.contains("Ali"))
    );
    let m = masker(&st, &["Ali".into()], "work-tech-qa")?;
    assert!(
        m.names.len() >= 6,
        "the graph's people and places: {}",
        m.names.len()
    );
    let (text, spans) = m.mask(
        "text",
        "Other 1: yes, I will call Khan sahab tomorrow; Ali and Sara are in Lahore.",
    );
    assert!(
        !text.contains("Khan")
            && !text.contains("Ali")
            && !text.contains("Sara")
            && !text.contains("Lahore"),
        "{text}"
    );
    assert!(
        text.starts_with("Other 1: yes, I will call [PERSON_"),
        "{text}"
    );
    assert_eq!(spans.iter().filter(|s| s.kind == "place").count(), 1);
    // a date, an event: not names
    let (same, _) = m.mask("text", "Party is in Apr 2024, on Friday.");
    assert_eq!(same, "Party is in Apr 2024, on Friday.");
    Ok(())
}

#[test]
fn rows_go_in_masked_and_versions_freeze() -> Result<()> {
    let h = fixture("versions")?;
    let st = h.api.store()?;
    let m = masker(&st, &["Ali".into()], "work-tech-qa")?;
    let ex = examples(&m, "work-tech-qa");
    // the same name, the same pseudonym, everywhere in the dataset
    let khan: Vec<String> = ex
        .iter()
        .flat_map(|e| {
            e.row
                .pii
                .iter()
                .filter(|p| p.rule == "graph.person")
                .map(|p| p.mask.clone())
        })
        .collect();
    assert!(
        khan.len() >= 3 && khan.iter().all(|k| k == &khan[0]),
        "{khan:?}"
    );
    let other_install = Masker::new(
        m.names.clone(),
        Vec::new(),
        InstallKey::from_bytes([43; 32]).dataset("work-tech-qa"),
    );
    let (elsewhere, _) = other_install.mask("x", "Khan");
    assert_ne!(elsewhere, khan[0], "another install, another pseudonym");

    let resource = fusion_resources::model::for_media(&st, 2)?;
    let origin = Origin {
        resource_id: resource,
        media_id: Some(2),
        run: Some("run-1".into()),
        flow: Some("dataset-work-tech@1".into()),
    };
    let staged = store::stage(&st, "work-tech-qa", &ex, &origin, store::REVIEW)?;
    assert_eq!((staged.version, staged.added), (1, 3));
    let d = store::find(&st, "work-tech-qa")?.ok_or_else(|| fail("no dataset"))?;
    assert_eq!(d.title, "Work and tech Q&A (my voice)");

    // no original anywhere in the dataset tables
    let all = stored_text(&st)?;
    for o in ORIGINALS {
        assert!(!all.contains(o), "{o:?} is stored");
    }
    assert!(
        all.contains("[PERSON_")
            && all.contains("[CARD]")
            && all.contains("[SECRET]")
            && all.contains("[ADDRESS]")
    );

    let v1 = store::version(&st, d.id, 1)?.ok_or_else(|| fail("no v1"))?;
    assert_eq!(store::freeze(&st, &v1, false)?, Freeze::Waiting(3));
    let decided = store::decide(
        &st,
        &v1,
        &[
            Decision {
                row: ex[0].digest.clone(),
                keep: true,
                note: None,
            },
            Decision {
                row: ex[1].digest.clone(),
                keep: false,
                note: Some("a card number, even masked".into()),
            },
        ],
        None,
        "owner",
    )?;
    assert_eq!(
        (decided.changed, decided.resources.clone()),
        (2, Vec::<i64>::new())
    );
    let decided = store::decide(&st, &v1, &[], Some((resource, true)), "owner")?;
    assert_eq!((decided.changed, decided.resources), (1, vec![resource]));
    let Freeze::Frozen {
        digest,
        counts,
        already,
    } = store::freeze(&st, &v1, false)?
    else {
        return Err(fail("not frozen"));
    };
    assert!(!already);
    assert_eq!(
        (counts["kept"].clone(), counts["dropped"].clone()),
        (json!(2), json!(1))
    );
    let split = ex[0].split.clone().unwrap_or_default();
    let want = version_digest(&[
        (ex[0].digest.clone(), split.clone()),
        (ex[2].digest.clone(), split.clone()),
    ]);
    assert_eq!(digest, want);
    // frozen again: the same digest, checked against its rows
    let v1 = store::version(&st, d.id, 1)?.ok_or_else(|| fail("no v1"))?;
    assert_eq!(
        store::freeze(&st, &v1, false)?,
        Freeze::Frozen {
            digest: digest.clone(),
            counts: counts.clone(),
            already: true
        }
    );
    assert!(
        store::decide(&st, &v1, &[], Some((resource, false)), "owner")
            .is_err_and(|e| e.kind == "PermissionError")
    );

    // the same rows again: a new draft from v1, nothing new, decisions kept; frozen, the same digest
    let again = store::stage(&st, "work-tech-qa", &ex, &origin, store::REVIEW)?;
    assert_eq!((again.version, again.added), (2, 0));
    assert_eq!(
        again.members.get(&ex[1].digest).map(|m| m.0.as_str()),
        Some(store::DROPPED)
    );
    let v2 = store::version(&st, d.id, 2)?.ok_or_else(|| fail("no v2"))?;
    let Freeze::Frozen { digest: d2, .. } = store::freeze(&st, &v2, false)? else {
        return Err(fail("v2 not frozen"));
    };
    assert_eq!(
        d2, digest,
        "the same rows in the same splits: the same digest"
    );
    assert!(store::new_version(&st, d.id, Some(1), Some("again"))?.version == 3);
    assert!(store::new_version(&st, d.id, None, None).is_err_and(|e| e.kind == "FileExistsError"));

    // exported, read back, checked; asked again: the same files
    let e = export::export(&st, &h.home(), &d, &v1, "jsonl")?;
    assert!(!e.already && e.files.iter().map(|f| f.rows).sum::<usize>() == 2);
    let dir = export::dir_for(&h.home(), "work-tech-qa", 1);
    assert_eq!(e.dir, dir);
    let jsonl =
        fusion_crypt::door::read_to_string(dir.join(&e.files[0].name)).map_err(super::os)?;
    let mut kept = Vec::new();
    for line in jsonl.lines() {
        let v: Value = serde_json::from_str(line).map_err(|x| fail(x.to_string()))?;
        let row = Row::from_value(&v).map_err(fail)?;
        assert_eq!(json!(row.digest()), v["id"]);
        assert_eq!(v["source"][0]["recording"], json!("m2"));
        kept.push((row.digest(), v["split"].as_str().unwrap_or("").to_string()));
        for o in ORIGINALS {
            assert!(!line.contains(o), "{o:?} exported");
        }
    }
    assert_eq!(version_digest(&kept), digest);
    let manifest: Value = serde_json::from_str(
        &fusion_crypt::door::read_to_string(dir.join("manifest.json")).map_err(super::os)?,
    )
    .map_err(|x| fail(x.to_string()))?;
    assert_eq!(manifest["digest"], json!(digest));
    assert!(export::export(&st, &h.home(), &d, &v1, "jsonl")?.already);
    // the same rows as Parquet, beside it
    let p = export::export(&st, &h.home(), &d, &v1, "parquet")?;
    assert_eq!(p.digest, e.digest);
    assert!(p.files.iter().all(|f| f.name.ends_with(".parquet")));
    // a file changed on disk: exported again
    std::fs::write(dir.join(&e.files[0].name), "{}\n").map_err(super::os)?;
    let redone = export::export(&st, &h.home(), &d, &v1, "jsonl")?;
    assert!(!redone.already);
    assert!(export::check_files(&export::Jsonl, &dir, &redone.files, &digest).is_ok());
    // only frozen versions; only known formats
    let v3 = store::version(&st, d.id, 3)?.ok_or_else(|| fail("no v3"))?;
    assert!(
        export::export(&st, &h.home(), &d, &v3, "jsonl")
            .is_err_and(|e| e.kind == "PermissionError")
    );
    assert!(export::export(&st, &h.home(), &d, &v1, "csv").is_err_and(|e| e.kind == "ValueError"));
    Ok(())
}

#[test]
fn the_routes() -> Result<()> {
    let h = fixture("routes")?;
    let api = &h.api;
    let (s, b) = call(
        api,
        "POST /api/datasets",
        &[],
        &[],
        r#"{"slug": "Bad Name"}"#,
    );
    assert_eq!(s, 400, "{b}");
    let (s, b) = call(
        api,
        "POST /api/datasets",
        &[],
        &[],
        r#"{"slug": "notes-qa", "title": "Notes", "task": "sft"}"#,
    );
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["dataset"]["slug"], json!("notes-qa"));
    let (s, _) = call(
        api,
        "POST /api/datasets",
        &[],
        &[],
        r#"{"slug": "notes-qa"}"#,
    );
    assert_eq!(s, 409);
    let (s, b) = call(
        api,
        "PATCH /api/datasets/{id}",
        &[("id", "notes-qa")],
        &[],
        r#"{"slug": "other"}"#,
    );
    assert_eq!(s, 400, "{b}");
    let (s, b) = call(
        api,
        "PATCH /api/datasets/{id}",
        &[("id", "notes-qa")],
        &[],
        r#"{"title": "Notes Q&A"}"#,
    );
    assert_eq!(
        (s, b["dataset"]["title"].clone()),
        (200, json!("Notes Q&A"))
    );

    // rows from a run, reviewed through the routes
    let st = api.store()?;
    let m = masker(&st, &["Ali".into()], "notes-qa")?;
    let ex = examples(&m, "notes-qa");
    let resource = fusion_resources::model::for_media(&st, 5)?;
    store::stage(
        &st,
        "notes-qa",
        &ex,
        &Origin {
            resource_id: resource,
            media_id: Some(5),
            ..Origin::default()
        },
        store::REVIEW,
    )?;
    let (s, q) = call(
        api,
        "GET /api/datasets/{id}/review",
        &[("id", "notes-qa")],
        &[("limit", "2")],
        "",
    );
    assert_eq!(s, 200, "{q}");
    assert_eq!(
        (q["version"].clone(), q["waiting"].clone()),
        (json!(1), json!(3))
    );
    assert_eq!(q["groups"][0]["recording"], json!("m5"));
    assert_eq!(q["rows"].as_array().map(Vec::len), Some(2));
    assert!(q["next"].is_number());
    for o in ORIGINALS {
        assert!(!q.to_string().contains(o), "{o:?} shown");
    }
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/versions/{v}/freeze",
        &[("id", "notes-qa"), ("v", "1")],
        &[],
        "",
    );
    assert_eq!((s, b["waiting"].clone()), (409, json!(3)));
    let first = q["rows"][0]["digest"].as_str().unwrap_or("").to_string();
    let body =
        json!({"decisions": [{"row": first, "keep": false, "note": "off topic"}]}).to_string();
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/review",
        &[("id", "notes-qa")],
        &[],
        &body,
    );
    assert_eq!((s, b["changed"].clone()), (200, json!(1)), "{b}");
    let body = json!({"rest": {"recording": "m5", "keep": true}}).to_string();
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/review",
        &[("id", "notes-qa")],
        &[],
        &body,
    );
    assert_eq!(
        (s, b["changed"].clone(), b["decided_resources"].clone()),
        (200, json!(2), json!([resource])),
        "{b}"
    );
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/versions/{v}/freeze",
        &[("id", "notes-qa"), ("v", "1")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{b}");
    let digest = b["digest"].clone();
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/versions/{v}/freeze",
        &[("id", "notes-qa"), ("v", "1")],
        &[],
        "",
    );
    assert_eq!(
        (s, b["digest"].clone(), b["already"].clone()),
        (200, digest.clone(), json!(true))
    );
    let (s, b) = call(
        api,
        "POST /api/datasets/{id}/versions/{v}/export",
        &[("id", "notes-qa"), ("v", "1")],
        &[],
        r#"{"format": "jsonl"}"#,
    );
    assert_eq!(s, 200, "{b}");
    let file = b["export"]["files"][0]["name"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let (s, _) = call(
        api,
        "GET /api/datasets/{id}/versions/{v}/exports/{format}/{file}",
        &[
            ("id", "notes-qa"),
            ("v", "1"),
            ("format", "jsonl"),
            ("file", &file),
        ],
        &[],
        "",
    );
    assert_eq!(s, 200);
    let (s, _) = call(
        api,
        "GET /api/datasets/{id}/versions/{v}/exports/{format}/{file}",
        &[
            ("id", "notes-qa"),
            ("v", "1"),
            ("format", "jsonl"),
            ("file", "../../pytts.db"),
        ],
        &[],
        "",
    );
    assert_eq!(s, 404, "only an export's own files");
    let (s, b) = call(
        api,
        "GET /api/datasets/{id}/versions/{v}",
        &[("id", "notes-qa"), ("v", "1")],
        &[],
        "",
    );
    assert_eq!(
        (
            s,
            b["version"]["checked"].clone(),
            b["version"]["digest"].clone()
        ),
        (200, json!(true), digest)
    );
    let (s, b) = call(
        api,
        "GET /api/datasets/{id}/versions/{v}/rows",
        &[("id", "notes-qa"), ("v", "1")],
        &[("state", "kept")],
        "",
    );
    assert_eq!((s, b["rows"].as_array().map(Vec::len)), (200, Some(2)));
    let (s, b) = call(
        api,
        "GET /api/datasets/{id}/decisions",
        &[("id", "notes-qa")],
        &[],
        "",
    );
    assert_eq!((s, b["decisions"].as_array().map(Vec::len)), (200, Some(3)));

    // the ontology
    let (s, b) = call(
        api,
        "POST /api/ontology/{kind}",
        &[("kind", "topics")],
        &[],
        r#"{"name": "Work and tech", "keywords": ["deploy", "budget"], "area": "area"}"#,
    );
    assert_eq!(s, 200, "{b}");
    let id = b["id"].as_i64().unwrap_or(0).to_string();
    let (s, _) = call(
        api,
        "POST /api/ontology/{kind}",
        &[("kind", "topics")],
        &[],
        r#"{"name": "work and TECH"}"#,
    );
    assert_eq!(s, 409);
    let (s, b) = call(
        api,
        "GET /api/ontology/{kind}",
        &[("kind", "topics")],
        &[],
        "",
    );
    assert_eq!(
        (s, b["items"][0]["keywords"].clone()),
        (200, json!(["deploy", "budget"]))
    );
    let (s, _) = call(
        api,
        "PATCH /api/ontology/{kind}/{oid}",
        &[("kind", "topics"), ("oid", &id)],
        &[],
        r#"{"state": "rejected"}"#,
    );
    assert_eq!(s, 200);
    let (s, _) = call(
        api,
        "PATCH /api/ontology/{kind}/{oid}",
        &[("kind", "topics"), ("oid", &id)],
        &[],
        r#"{"state": "maybe"}"#,
    );
    assert_eq!(s, 400);
    let (s, _) = call(
        api,
        "DELETE /api/ontology/{kind}/{oid}",
        &[("kind", "topics"), ("oid", &id)],
        &[],
        "",
    );
    assert_eq!(s, 200);
    let (s, b) = call(
        api,
        "DELETE /api/datasets/{id}",
        &[("id", "notes-qa")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{b}");
    assert!(
        b["exports_kept"].is_string(),
        "the exported files stay: {b}"
    );
    let (s, _) = call(
        api,
        "GET /api/datasets/{id}",
        &[("id", "notes-qa")],
        &[],
        "",
    );
    assert_eq!(s, 404);
    let left = fusion_reads::db::scalar(&st, "SELECT COUNT(*) FROM dataset_rows", &[])?;
    assert_eq!(
        left.to_str(),
        "0",
        "rows no version holds go with the dataset"
    );
    Ok(())
}

#[test]
fn names_from_a_list_rule() {
    let mut names = Names::new();
    let rule = crate::mask::Rule::from_row(
        "clients",
        "list",
        "[\"Globex Corporation\", \"Initech\"]",
        crate::mask::How::Pseudonym,
        &mut names,
    );
    let Ok(Some(list)) = rule else {
        panic!("a list rule")
    };
    let re = crate::mask::Rule::from_row(
        "ticket",
        "regex",
        r"\bTICKET-\d+\b",
        crate::mask::How::Redact,
        &mut names,
    );
    let Ok(Some(re)) = re else {
        panic!("a regex rule")
    };
    let m = Masker::new(
        names,
        vec![list, re],
        InstallKey::from_bytes([1; 32]).dataset("d"),
    );
    let (text, spans) = m.mask("t", "Initech raised TICKET-42 about Globex Corporation.");
    assert!(
        text.starts_with("[CLIENTS_") && text.contains("[TICKET]") && !text.contains("Globex"),
        "{text}"
    );
    assert_eq!(spans.len(), 3);
    assert!(
        crate::mask::Rule::from_row(
            "bad",
            "regex",
            "(",
            crate::mask::How::Redact,
            &mut Names::new()
        )
        .is_err()
    );
}
