//! Search over every kind of file (ADR-141), on a copy of the fixture's catalogue with a few invented files added: the
//! operators and tools on recordings and files alike, the tabs' counts, the order, and what each result shows.

use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use super::{dir, fail, fixture};

fn call(api: &Arc<Api>, route: &str, query: &[(&str, &str)]) -> (u16, Value) {
    let req = Request {
        method: "GET".into(),
        query: query
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        ..Request::default()
    };
    let reply = match crate::finder::route(api, route, &req) {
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

fn all(api: &Arc<Api>, query: &[(&str, &str)]) -> Result<Value> {
    let (status, v) = call(api, "GET /api/search/all", query);
    if status != 200 {
        return Err(fail(format!("{query:?}: {status} {v}")));
    }
    Ok(v)
}

fn refs(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["ref"].as_str().map(String::from))
        .collect();
    out.sort();
    out
}

fn count(v: &Value, tab: &str) -> i64 {
    v["tabs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["id"] == json!(tab))
        .and_then(|t| t["count"].as_i64())
        .unwrap_or(-1)
}

/// A report (x9001), a picture (x9002), a web page (x9003), an email (x9004) and the text read in a recording's video
/// (x9005 is recording 2).
pub fn with_files(api: &Arc<Api>) -> Result<()> {
    let st = api.store()?;
    fusion_resources::schema::ensure(&st)?;
    let row = |sql: &str, args: Vec<Py>| db::exec(&st, sql, &args).map(|_| ());
    let text = |t: &str| Py::Str(t.into());
    for (id, kind, name, title, ext, path, url, dated, pages, media) in [
        (
            9001,
            "document",
            "report.pdf",
            "Annual budget report",
            ".pdf",
            "/data/Work/report.pdf",
            "",
            1_718_000_000.0,
            12,
            0,
        ),
        (
            9002,
            "image",
            "IMG_1.jpg",
            "",
            ".jpg",
            "/data/Pictures/IMG_1.jpg",
            "",
            1_690_000_000.0,
            0,
            0,
        ),
        (
            9003,
            "webpage",
            "rent.html",
            "Paying rent",
            ".html",
            "",
            "https://www.example.com/help/rent?x=1",
            1_700_000_000.0,
            0,
            0,
        ),
        (
            9004,
            "email",
            "msg.eml",
            "Invoice for May",
            ".eml",
            "",
            "",
            1_716_000_000.0,
            0,
            0,
        ),
        (
            9005,
            "audio",
            "2024-04-15 Budget meeting.wav",
            "",
            ".wav",
            "",
            "",
            1_713_175_200.0,
            0,
            2,
        ),
    ] {
        row(
            "DELETE FROM resources WHERE media_id = ?",
            vec![Py::Int(i64::from(media).into())],
        )?;
        row(
            "INSERT INTO resources(id, uid, kind, name, title, ext, path, url, dated, pages, media_id, state, language, \
             size, first_seen, updated) VALUES (?, 'u' || ?, ?, ?, NULLIF(?, ''), ?, NULLIF(?, ''), NULLIF(?, ''), ?, \
             NULLIF(?, 0), NULLIF(?, 0), 'ok', 'en', 2000000, 1, 1)",
            vec![
                Py::Int(id.into()),
                Py::Int(id.into()),
                text(kind),
                text(name),
                text(title),
                text(ext),
                text(path),
                text(url),
                Py::Float(dated),
                Py::Int(i64::from(pages).into()),
                Py::Int(i64::from(media).into()),
            ],
        )?;
    }
    for (id, kind, page, body) in [
        (
            9001,
            "page",
            3,
            "The budget for the Lahore office covers rent, travel and nothing else.",
        ),
        (
            9001,
            "page",
            7,
            "Rent went up. The landlord <b>agreed</b> to wait.",
        ),
        (9002, "ocr", 0, "PARKING Lahore Fort"),
        (
            9003,
            "body",
            0,
            "How to pay your rent by card, and what a landlord may ask.",
        ),
        (9004, "subject", 0, "Invoice for May"),
        (9004, "body", 0, "Here is the invoice for the office."),
        (9005, "ocr", 0, "Quarterly zebra slide"),
    ] {
        row(
            "INSERT INTO resource_text(resource_id, kind, page, text) VALUES (?, ?, NULLIF(?, 0), ?)",
            vec![
                Py::Int(i64::from(id).into()),
                text(kind),
                Py::Int(i64::from(page).into()),
                text(body),
            ],
        )?;
    }
    for (id, source, producer, data) in [
        (
            9004,
            "embedded",
            "email.parse@1",
            json!({"email": {"from": ["Sara Malik <sara@mail.example.org>"], "to": ["ali@example.net"], "subject": "Invoice for May", "attachments": ["may.pdf"]}}),
        ),
        (9001, "user", "user", json!({"tags": ["Receipts"]})),
        (9005, "user", "user", json!({"tags": ["receipts"]})),
    ] {
        row(
            "INSERT INTO resource_facts(resource_id, source, producer, data, at) VALUES (?, ?, ?, ?, 1)",
            vec![
                Py::Int(i64::from(id).into()),
                text(source),
                text(producer),
                Py::Str(data.to_string()),
            ],
        )?;
    }
    row(
        "INSERT INTO resource_people(resource_id, voice_id, relation, by, at) SELECT 9001, id, 'about', 'you', 1 FROM \
         voices WHERE name = 'Hina'",
        vec![],
    )?;
    db::commit(&st)
}

#[test]
fn properties_given_to_files_are_searched() -> Result<()> {
    let d = dir("finder-properties")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let st = api.store()?;
    for (rid, set) in [
        (
            9001,
            json!({"client": "Acme Ltd", "budget": 1200, "due": "2027-03-01", "paid": true}),
        ),
        (9002, json!({"Client": "Bright", "budget": 300})),
    ] {
        let change = fusion_flow::MetaChange {
            set: set.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        };
        fusion_resources::metadata::change(&st, rid, &change, "user")?;
    }
    for (q, want) in [
        ("client:acme", vec!["x9001"]),
        ("budget>1000", vec!["x9001"]),
        ("budget<=300", vec!["x9002"]),
        ("due<2027-06-01", vec!["x9001"]),
        ("paid:yes", vec!["x9001"]),
        ("client:nobody", vec![]),
    ] {
        let v = all(&api, &[("q", q)])?;
        assert_eq!(refs(&v), want, "{q}: {v}");
    }
    let p = fusion_resources::metadata::properties(&st, "", 50)?;
    assert_eq!(p["properties"][0]["resources"], json!(2), "{p}");
    let keys: Vec<_> = p["properties"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| x["key"].clone())
        .collect();
    assert!(
        !keys.contains(&json!("tags")) && keys.contains(&json!("due")),
        "{p}"
    );
    // a name nobody uses is still searched as a word
    let v = all(&api, &[("q", "nosuch:budget")])?;
    assert!(refs(&v).contains(&"x9001".to_string()), "{v}");
    Ok(())
}

#[test]
fn one_list_over_everything() -> Result<()> {
    let d = dir("finder")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let v = all(&api, &[("q", "budget")])?;
    // two recordings named for it and the report, then a call that only says it
    assert_eq!(refs(&v), ["m2", "m3", "m5", "x9001"], "{v}");
    assert_eq!(v["results"][3]["ref"], json!("m3"));
    assert_eq!(
        (
            count(&v, "all"),
            count(&v, "recordings"),
            count(&v, "documents")
        ),
        (4, 3, 1)
    );
    let report = v["results"]
        .as_array()
        .and_then(|l| l.iter().find(|r| r["ref"] == json!("x9001")))
        .cloned()
        .unwrap_or_default();
    assert_eq!(report["title"], json!("Annual budget report"));
    assert_eq!(report["href"], json!("/resource/x9001"));
    assert_eq!(report["by"], json!(["words"]));
    assert_eq!(report["people"], json!([{"name": "Hina", "how": "seen"}]));
    assert_eq!(report["snippets"][0]["page"], json!(3));
    assert_eq!(
        report["snippets"][0]["parts"][1],
        json!({"t": "budget", "hit": true})
    );
    // a tab shows its own, with every tab's count as it was
    let v = all(&api, &[("q", "budget"), ("tab", "documents")])?;
    assert_eq!(
        (refs(&v), count(&v, "all"), v["total"].as_i64()),
        (vec!["x9001".to_string()], 4, Some(1))
    );
    // words read in a recording's pictures find it too
    let v = all(&api, &[("q", "zebra")])?;
    assert_eq!(refs(&v), ["m2"]);
    assert_eq!(v["results"][0]["snippets"][0]["source"], json!("ocr"));
    // pages don't overlap and end
    let one = all(&api, &[("q", "budget"), ("per", "2")])?;
    let two = all(&api, &[("q", "budget"), ("per", "2"), ("page", "2")])?;
    assert_eq!(
        (one["more"].clone(), two["more"].clone()),
        (json!(true), json!(false))
    );
    let mut both = refs(&one);
    both.extend(refs(&two));
    both.sort();
    assert_eq!(both, ["m2", "m3", "m5", "x9001"]);
    // nothing typed, nothing shown; a tab by itself is browsed, newest first
    assert_eq!(all(&api, &[])?["total"], json!(0));
    let v = all(&api, &[("tab", "documents")])?;
    assert_eq!(
        (v["results"][0]["ref"].clone(), v["sort"].clone()),
        (json!("x9001"), json!("newest"))
    );
    // an order alone lists everything; what doesn't say when it was made goes by when it was added
    let st = api.store()?;
    db::exec(
        &st,
        "UPDATE resources SET dated = NULL, first_seen = 4000000000 WHERE id = 9002",
        &[],
    )?;
    db::commit(&st)?;
    let v = all(&api, &[("sort", "newest"), ("per", "50")])?;
    assert_eq!(v["total"], json!(9), "{:?}", refs(&v));
    let first = &v["results"][0];
    assert_eq!(
        (&first["ref"], &first["dated"], &first["added"]),
        (&json!("x9002"), &Value::Null, &json!(4_000_000_000.0))
    );
    Ok(())
}

#[test]
fn operators_and_tools_on_every_kind() -> Result<()> {
    let d = dir("finder-ops")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    for (q, want) in [
        ("rent -landlord", vec![]),
        ("rent landlord", vec!["x9001", "x9003"]),
        ("\"rent by card\"", vec!["x9003"]),
        ("\"budget * office\"", vec!["x9001"]),
        ("office AROUND(1) covers", vec!["x9001"]),
        ("office AROUND(1) nothing", vec![]),
        ("intitle:invoice", vec!["x9004"]),
        ("intext:landlord", vec!["x9001", "x9003"]),
        ("inurl:help", vec!["x9003"]),
        ("site:example.com", vec!["x9003"]),
        ("site:mail.example.org", vec!["x9004"]),
        ("site:ample.com", vec![]),
        ("filetype:pdf", vec!["x9001"]),
        ("filetype:jpeg", vec!["x9002"]),
        ("type:email", vec!["x9004"]),
        ("lahore type:picture", vec!["x9002"]),
        ("from:sara", vec!["x9004"]),
        ("to:ali@example.net subject:may", vec!["x9004"]),
        ("tag:receipts", vec!["m2", "x9001"]),
        ("person:Hina budget", vec!["x9001"]),
        (
            "person:Ali filetype:wav after:2024-05-15 before:2024-05-25",
            vec!["m3"],
        ),
        ("budget 2023..2023", vec!["m5"]),
        ("budget folder:Work", vec!["x9001"]),
        ("size>1MB type:page", vec!["x9003"]),
        ("speaker:Ali type:document", vec![]),
        ("(invoice OR parking) -type:email", vec!["x9002"]),
        ("lang:english landlord", vec!["x9001", "x9003"]),
    ] {
        let v = all(&api, &[("q", q), ("per", "50")])?;
        assert_eq!(refs(&v), want, "{q}: {}", v["warning"]);
    }
    for (tools, want) in [
        (vec![("type", "document")], vec!["x9001"]),
        (
            vec![("q", "budget"), ("from", "2024-05-01")],
            vec!["m3", "x9001"],
        ),
        (vec![("q", "budget"), ("to", "2023")], vec!["m5"]),
        (
            vec![("q", "budget"), ("lang", "english"), ("max", "2.25")],
            vec!["m2"],
        ),
        (vec![("q", "budget"), ("person", "Hina")], vec!["x9001"]),
        (vec![("q", "budget"), ("when", "day")], vec![]),
        (vec![("tag", "Receipts"), ("type", "recording")], vec!["m2"]),
    ] {
        assert_eq!(refs(&all(&api, &tools)?), want, "{tools:?}");
    }
    // as written: a word cut short no longer finds the whole one
    assert_eq!(refs(&all(&api, &[("q", "landlo")])?), ["x9001", "x9003"]);
    assert!(refs(&all(&api, &[("q", "landlo"), ("exact", "1")])?).is_empty());
    // by date
    let v = all(&api, &[("q", "budget"), ("sort", "oldest")])?;
    assert_eq!(v["results"][0]["ref"], json!("m5"));
    // nothing asked is nothing found, unless it's the whole library that's wanted: by date, or as it came in
    assert_eq!(all(&api, &[])?["total"], json!(0));
    let whole = all(&api, &[("every", "1"), ("per", "100")])?;
    let tabs: i64 = whole["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| !["all", "people"].contains(&t["id"].as_str().unwrap()))
        .map(|t| t["count"].as_i64().unwrap())
        .sum();
    assert_eq!(whole["total"], json!(tabs));
    assert_eq!(whole["sort"], json!("newest"));
    // the library lists what a search leaves out too: the music, and what failed
    let st = api.store()?;
    db::exec(
        &st,
        "INSERT OR REPLACE INTO media_class(media_id, auto) VALUES (2, 'music')",
        &[],
    )?;
    db::commit(&st)?;
    let with_music = all(&api, &[("every", "1"), ("per", "100")])?;
    assert_eq!(with_music["total"], whole["total"]);
    let said = all(&api, &[("q", "budget"), ("type", "recording")])?;
    assert!(!refs(&said).contains(&"m2".to_string()), "{said}");
    db::exec(&st, "DELETE FROM media_class WHERE media_id = 2", &[])?;
    db::commit(&st)?;
    let came = all(&api, &[("every", "1"), ("sort", "added"), ("per", "100")])?;
    assert_eq!(came["total"], whole["total"]);
    let at: Vec<f64> = came["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["added"].as_f64().unwrap())
        .collect();
    assert!(at.windows(2).all(|w| w[0] >= w[1]), "{at:?}");
    // what can't be read: a tool says so, the box searches the words
    assert_eq!(
        call(
            &api,
            "GET /api/search/all",
            &[("q", "x"), ("from", "someday")]
        )
        .0,
        400
    );
    assert_eq!(
        call(&api, "GET /api/search/all", &[("q", "x"), ("tab", "maps")]).0,
        400
    );
    let v = all(&api, &[("q", "budget duration:soon")])?;
    assert!(
        v["warning"]
            .as_str()
            .is_some_and(|w| w.contains("searched for instead")),
        "{v}"
    );
    Ok(())
}

#[test]
fn people_things_and_suggestions() -> Result<()> {
    let d = dir("finder-people")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let v = all(&api, &[("q", "hina")])?;
    assert_eq!(v["people"][0]["name"], json!("Hina"));
    assert_eq!(
        (v["people"][0]["files"].clone(), count(&v, "people")),
        (json!(1), 1)
    );
    let v = all(&api, &[("q", "Lahore")])?;
    assert_eq!(v["things"][0]["name"], json!("Lahore"), "{v}");
    let suggest = |q: &str| -> Vec<String> {
        call(&api, "GET /api/search/complete", &[("q", q)]).1["suggestions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["q"].as_str().map(String::from))
            .collect()
    };
    assert_eq!(suggest("rent person:hi"), ["rent person:Hina "]);
    assert_eq!(suggest("-type:pic"), ["-type:picture "]);
    assert!(
        suggest("tag:rec").contains(&"tag:Receipts ".to_string())
            || suggest("tag:rec").contains(&"tag:receipts ".to_string())
    );
    assert!(suggest("budget filet").contains(&"budget filetype:".to_string()));
    // a search made is offered again
    assert!(
        suggest("lah").iter().any(|q| q == "Lahore"),
        "{:?}",
        suggest("lah")
    );
    let (_, l) = call(&api, "GET /api/search/language", &[]);
    assert_eq!(l["tabs"].as_array().map(Vec::len), Some(7));
    let (_, c) = call(
        &api,
        "GET /api/search/compose",
        &[("all", "rent"), ("none", "draft")],
    );
    assert_eq!(c["q"], json!("rent -draft"));
    Ok(())
}

/// Texts by what they're about: rent, food, or neither.
fn fake_embed(
    _: &str,
    _: &std::path::Path,
    texts: &[String],
) -> Option<std::result::Result<Vec<Vec<f32>>, String>> {
    Some(Ok(texts
        .iter()
        .map(|t| {
            let t = t.to_lowercase();
            let has = |w: &[&str]| f32::from(u8::from(w.iter().any(|w| t.contains(w))));
            let v = [
                has(&["rent", "landlord", "lease"]),
                has(&["supper", "khana", "anday"]),
                0.05,
            ];
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.iter().map(|x| x / n).collect()
        })
        .collect()))
}

#[test]
fn meaning_adds_what_words_miss() -> Result<()> {
    let d = dir("finder-meaning")?;
    let (home, api) = fixture(&d)?;
    with_files(&api)?;
    fusion_reads::rag::set_local_embed(fake_embed);
    super::reconfigure(
        &home,
        "embed_provider: ",
        "embed_provider: fastembed\nembed_provider_before: ",
    )
    .or_else(|_| {
        let cfg = home.join("config.yml");
        let text = std::fs::read_to_string(&cfg).map_err(super::os)?;
        std::fs::write(&cfg, format!("{text}\nembed_provider: fastembed\n")).map_err(super::os)
    })?;
    // before anything is read by meaning, it says so and the words still answer
    let v = all(&api, &[("q", "lease")])?;
    assert_eq!(
        (refs(&v).len(), v["meaning"]["state"].clone()),
        (0, json!("not_indexed"))
    );
    let (st, cfg) = (api.store()?, api.cfg()?);
    let emb = fusion_reads::rag::Embedder::new(&cfg, &home)?;
    for id in [9001, 9003, 9004] {
        fusion_reads::rag_texts::build_one(&st, &emb, id, true)?;
    }
    let v = all(&api, &[("q", "lease")])?;
    assert_eq!(refs(&v), ["x9001", "x9003"], "{v}");
    assert_eq!(
        (v["meaning"]["state"].clone(), v["results"][0]["by"].clone()),
        (json!("used"), json!(["meaning"]))
    );
    assert!(
        v["results"][0]["snippets"][0]["parts"][0]["t"]
            .as_str()
            .is_some_and(|t| !t.is_empty())
    );
    // it keeps to what the search asks beside its words
    assert_eq!(refs(&all(&api, &[("q", "lease type:page")])?), ["x9003"]);
    assert_eq!(refs(&all(&api, &[("q", "lease -card")])?), ["x9001"]);
    assert_eq!(
        refs(&all(&api, &[("q", "lease"), ("type", "email")])?).len(),
        0
    );
    // and stays away when the words are asked for as written, or by themselves, or by date
    for extra in [("exact", "1"), ("by", "words"), ("sort", "newest")] {
        assert_eq!(
            refs(&all(&api, &[("q", "lease"), extra])?).len(),
            0,
            "{extra:?}"
        );
    }
    assert_eq!(refs(&all(&api, &[("q", "\"lease\"")])?).len(), 0);
    // what words and meaning both find comes first
    let v = all(&api, &[("q", "landlord card")])?;
    assert_eq!(
        (
            v["results"][0]["ref"].clone(),
            v["results"][0]["by"].clone()
        ),
        (json!("x9003"), json!(["words", "meaning"]))
    );
    Ok(())
}

#[test]
fn what_an_answer_is_written_from() -> Result<()> {
    let d = dir("finder-sources")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let st = api.store()?;
    let ask = crate::finder::Ask::new("what is the annual budget report about?");
    let got = crate::finder::sources::sources(&api, &st, &ask, 5, 3000)?;
    assert!(!got.is_empty() && got.len() <= 5);
    assert_eq!(got[0]["ref"], "x9001", "{got:?}");
    assert!(got[0]["text"].as_str().is_some_and(|t| t.len() > 10));
    // a file's key phrases hold the words more densely than its pages: the page is what's read and shown
    let app = crate::App::bare(api.clone());
    let read = || crate::llm::text_of_ids(&app, None, Some(9001)).map(|f| f.text());
    let before = read().map_err(|e| fail(&e.message))?;
    db::exec(
        &st,
        "INSERT INTO resource_text(resource_id, kind, text) VALUES (9001, 'keyword', 'rent, budget, travel')",
        &[],
    )?;
    db::commit(&st)?;
    let after = read().map_err(|e| fail(&e.message))?;
    assert_eq!(
        before, after,
        "a node reads the file, not what Fusion wrote about it"
    );
    for q in ["rent travel budget", "how much rent?"] {
        let got = crate::finder::sources::sources(&api, &st, &crate::finder::Ask::new(q), 5, 3000)?;
        let one = got.iter().find(|g| g["ref"] == "x9001");
        let one = one.ok_or_else(|| fail("the report isn't found"))?;
        for k in ["text", "snippet"] {
            assert!(
                one[k]
                    .as_str()
                    .is_some_and(|t| t.contains("Rent went up") || t.contains("covers rent")),
                "{q} {k}: {one}"
            );
        }
    }
    // files with any of the words come after those with all of them, once each
    let ask = crate::finder::Ask::new("budget invoice zebra");
    let got = crate::finder::sources::sources(&api, &st, &ask, 8, 3000)?;
    let refs: Vec<&str> = got.iter().filter_map(|g| g["ref"].as_str()).collect();
    assert!(
        refs.contains(&"x9001") && refs.contains(&"x9004"),
        "{refs:?}"
    );
    let mut once = refs.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), refs.len());
    // a recording: the lines around the one found
    let rec = got
        .iter()
        .find(|g| g["ref"].as_str().is_some_and(|r| r.starts_with('m')));
    assert!(rec.is_none_or(|r| r["t0"].is_number() && r["text"].as_str().is_some_and(|t| !t.is_empty())));
    Ok(())
}

/// Files put in a page of notes: their cards by ref, in the order asked, and who mentions them (`/api/refs?to=`).
#[test]
fn files_in_a_page_and_what_mentions_them() -> Result<()> {
    let d = dir("finder-embedded")?;
    let (_, api) = fixture(&d)?;
    with_files(&api)?;
    let (_, v) = call(
        &api,
        "GET /api/search/all",
        &[("refs", "x9002,m2,x9001,x424242,zz,x9002")],
    );
    let got: Vec<_> = v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| (r["ref"].clone(), r["type"].clone()))
        .collect();
    assert_eq!(
        got,
        [
            (json!("x9002"), json!("picture")),
            (json!("m2"), json!("recording")),
            (json!("x9001"), json!("document"))
        ],
        "{v}"
    );
    let st = api.store()?;
    let links = pycompat::json_loads(r#"["x9001", "h4", "day:2027-01-01", "c1", "junk", "m2"]"#)
        .map_err(|e| fail(format!("{e:?}")))?;
    fusion_reads::pages::put(
        &st,
        "m2",
        &fusion_reads::pages::Changes {
            state: None,
            text: Some(Py::Str("see the report".into())),
            title: Some(Py::Str("Plan".into())),
            mode: None,
            links: Some(links),
        },
    )?;
    fusion_reads::metadata::add_note(
        &st,
        2,
        "as in [@Annual budget report](/resource/x9001)",
        None,
        Some(4.5),
        None,
    )?;
    let to = |r: &str| -> Result<Value> {
        let req = Request {
            method: "GET".into(),
            query: vec![("to".into(), r.into())],
            ..Request::default()
        };
        let r = fusion_reads::api::handle(&api, "GET /api/refs", &req)?;
        Ok(serde_json::from_slice(&r.bytes()).unwrap_or_default())
    };
    let v = to("x9001")?;
    assert_eq!(v["refs"][0]["href"], json!("/notes/m2"), "{v}");
    assert_eq!(v["refs"][0]["page_title"], json!("Plan"));
    assert_eq!(v["refs"][1]["href"], json!("/file/2?t=4"), "{v}");
    assert_eq!(
        v["refs"][1]["page_title"],
        json!("as in @Annual budget report")
    );
    for r in ["h4", "day:2027-01-01", "c1"] {
        assert_eq!(to(r)?["refs"].as_array().map(Vec::len), Some(1), "{r}");
    }
    for r in ["junk", "m2", "x9002"] {
        assert_eq!(to(r)?["refs"], json!([]), "{r}");
    }
    // a file's own page of notes is named by the file
    let named = fusion_reads::fieldsets::resolve(&st, &["x9001".into(), "x7".into()])?;
    assert_eq!(named.len(), 1);
    Ok(())
}
