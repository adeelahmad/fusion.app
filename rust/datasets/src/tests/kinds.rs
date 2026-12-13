//! Kinds of things (ADR-098) in a copy of the fixture's catalogue, through the routes: nothing made by reading, the
//! common kinds added once, guesses, a kind picked (and the graph type with it) and undone, kinds nested and deleted
//! and brought back, typed links checked against their kinds.

use serde_json::Value;

use super::{call, fail, fixture, tables};
use fusion_config::Result;

fn check(ok: bool, what: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(fail(what)) }
}

fn n(v: &Value) -> i64 {
    v.as_i64().unwrap_or(-1)
}

/// Invented graph things, none of a type a kind covers: (name, DBpedia classes).
fn add_things(h: &super::Home) -> Result<()> {
    let st = h.api.store()?;
    for (id, name, uri_types) in [
        (101, "Acme Pty Ltd", ""),
        (102, "Bondi", "Beach,Place"),
        (103, "Weekly standup meeting", ""),
        (104, "Zorblat", ""),
    ] {
        fusion_reads::db::exec(
            &st,
            "INSERT INTO kg_entities(id, name, type, key, uri_types, created, updated) VALUES (?, ?, 'Other', ?, ?, 0, 0)",
            &[
                pycompat::Py::Int(id.into()),
                pycompat::Py::Str(name.into()),
                pycompat::Py::Str(format!("other:{}", name.to_lowercase())),
                if uri_types.is_empty() {
                    pycompat::Py::None
                } else {
                    pycompat::Py::Str(uri_types.into())
                },
            ],
        )?;
    }
    fusion_reads::db::commit(&st)?;
    Ok(())
}

fn class_id(h: &super::Home, name: &str) -> Result<i64> {
    let (_, v) = call(&h.api, "GET /api/kinds", &[], &[], "");
    v["classes"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["name"] == name))
        .and_then(|c| c["id"].as_i64())
        .ok_or_else(|| fail(format!("no kind {name}: {v}")))
}

fn kind_of(h: &super::Home, target: &str) -> Value {
    call(&h.api, "GET /api/kinds/of", &[], &[("target", target)], "").1
}

#[test]
fn reading_kinds_makes_nothing() -> Result<()> {
    let h = fixture("kinds-read")?;
    let before = tables(&h.api)?;
    let (code, v) = call(&h.api, "GET /api/kinds", &[], &[], "");
    check(
        code == 200 && v["classes"] == serde_json::json!([]),
        "no kinds",
    )?;
    check(v["seedable"] == true, "the common kinds can be added")?;
    // 6 people, a party and a city: dates never need a kind
    check(n(&v["needs"]) == 8, &format!("needs: {v}"))?;
    let (_, needs) = call(&h.api, "GET /api/kinds/needs", &[], &[], "");
    check(n(&needs["total"]) == 8, "needs total")?;
    let of = kind_of(&h, "e6");
    check(
        of["kind"].is_null() && of["thing"]["name"] == "Party",
        "a thing",
    )?;
    let (code, _) = call(&h.api, "GET /api/kinds/links", &[], &[("target", "e6")], "");
    check(code == 200, "links")?;
    check(tables(&h.api)? == before, "reading made a table")
}

#[test]
fn the_common_kinds_come_once() -> Result<()> {
    let h = fixture("kinds-seed")?;
    let (code, v) = call(&h.api, "POST /api/kinds/seed", &[], &[], "{}");
    check(code == 200, &format!("seed: {v}"))?;
    check(v["classes"].as_array().map(Vec::len) == Some(7), "7 kinds")?;
    check(
        v["relations"].as_array().map(Vec::len) == Some(6),
        "6 relations",
    )?;
    let (_, again) = call(&h.api, "POST /api/kinds/seed", &[], &[], "{}");
    check(again["classes"] == serde_json::json!([]), "nothing twice")?;
    let (_, o) = call(&h.api, "GET /api/kinds", &[], &[], "");
    check(
        n(&o["needs"]) == 0 && o["seedable"] == false,
        &format!("{o}"),
    )?;
    let things = |name: &str| {
        o["classes"]
            .as_array()
            .and_then(|cs| cs.iter().find(|c| c["name"] == name))
            .map_or(-1, |c| n(&c["things"]))
    };
    check(
        things("Person") == 6 && things("Event") == 1 && things("Place") == 1,
        "counts",
    )?;
    let of = kind_of(&h, "e7");
    check(
        of["kind"]["name"] == "Place" && of["how"] == "type",
        &format!("{of}"),
    )?;
    let of = kind_of(&h, "v2");
    check(of["kind"]["name"] == "Person", "a person is a Person")?;
    let works_on = o["relations"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["name"] == "works_on"))
        .ok_or_else(|| fail("works_on"))?;
    check(
        works_on["domain"] == "Person" && works_on["range"] == "Project",
        "works_on",
    )
}

#[test]
fn guesses_are_taken_and_undone() -> Result<()> {
    let h = fixture("kinds-guess")?;
    add_things(&h)?;
    call(&h.api, "POST /api/kinds/seed", &[], &[], "{}");
    let (_, needs) = call(&h.api, "GET /api/kinds/needs", &[], &[], "");
    check(n(&needs["total"]) == 4, &format!("{needs}"))?;
    let guess = |t: &str| {
        needs["items"]
            .as_array()
            .and_then(|is| is.iter().find(|i| i["target"] == t))
            .map(|i| i["guess"].clone())
            .unwrap_or(Value::Null)
    };
    check(
        guess("e101")["name"] == "Organisation" && guess("e101")["how"] == "alias",
        "acme",
    )?;
    check(
        guess("e102")["name"] == "Place" && guess("e102")["how"] == "dbpedia",
        "bondi",
    )?;
    check(guess("e103")["name"] == "Event", "standup")?;
    check(guess("e104").is_null(), "no guess")?;
    let (_, done) = call(&h.api, "POST /api/kinds/guesses", &[], &[], "{}");
    let classed = done["classed"].as_array().cloned().unwrap_or_default();
    check(classed.len() == 3, &format!("{done}"))?;
    check(
        kind_of(&h, "e102")["how"] == "dbpedia",
        "picked from a guess",
    )?;
    let (_, needs) = call(&h.api, "GET /api/kinds/needs", &[], &[], "");
    check(n(&needs["total"]) == 1, "one left")?;
    let targets: Vec<Value> = classed.iter().map(|c| c["target"].clone()).collect();
    let body = serde_json::json!({"targets": targets, "class_id": null}).to_string();
    let (code, _) = call(&h.api, "PUT /api/kinds/classify", &[], &[], &body);
    check(code == 200, "undo")?;
    let (_, needs) = call(&h.api, "GET /api/kinds/needs", &[], &[], "");
    check(n(&needs["total"]) == 4, "back")
}

#[test]
fn a_picked_kind_sets_the_type_and_comes_undone() -> Result<()> {
    let h = fixture("kinds-pick")?;
    call(&h.api, "POST /api/kinds/seed", &[], &[], "{}");
    let place = class_id(&h, "Place")?;
    let body = serde_json::json!({"target": "e6", "class_id": place}).to_string();
    let (code, v) = call(&h.api, "PUT /api/kinds/classify", &[], &[], &body);
    check(code == 200, &format!("{v}"))?;
    check(v["classed"][0]["type_before"] == "Event", &format!("{v}"))?;
    let of = kind_of(&h, "e6");
    check(
        of["kind"]["name"] == "Place" && of["how"] == "you",
        "picked",
    )?;
    check(
        of["thing"]["detail"] == "Location",
        "the graph type follows",
    )?;
    let body = serde_json::json!({"target": "e6", "class_id": null, "type": "Event"}).to_string();
    call(&h.api, "PUT /api/kinds/classify", &[], &[], &body);
    let of = kind_of(&h, "e6");
    check(
        of["kind"]["name"] == "Event" && of["how"] == "type",
        &format!("undone: {of}"),
    )
}

#[test]
fn kinds_nest_and_come_back_after_a_delete() -> Result<()> {
    let h = fixture("kinds-nest")?;
    add_things(&h)?;
    call(&h.api, "POST /api/kinds/seed", &[], &[], "{}");
    let org = class_id(&h, "Organisation")?;
    let body =
        serde_json::json!({"name": "Company", "parent_id": org, "aliases": "pty, ltd"}).to_string();
    let (code, c) = call(&h.api, "POST /api/kinds/classes", &[], &[], &body);
    check(code == 200, &format!("{c}"))?;
    let company = n(&c["id"]);
    check(c["aliases"] == serde_json::json!(["pty", "ltd"]), "aliases")?;
    let (code, _) = call(&h.api, "POST /api/kinds/classes", &[], &[], &body);
    check(code == 400, "the same name twice")?;
    let loop_ = serde_json::json!({"parent_id": company}).to_string();
    let org_s = org.to_string();
    let (code, _) = call(
        &h.api,
        "PATCH /api/kinds/classes/{id}",
        &[("id", &org_s)],
        &[],
        &loop_,
    );
    check(code == 400, "a loop is refused")?;
    let body = serde_json::json!({"target": "e101", "class_id": company}).to_string();
    call(&h.api, "PUT /api/kinds/classify", &[], &[], &body);
    let of = kind_of(&h, "e101");
    check(
        of["kind"]["path"] == serde_json::json!(["Organisation", "Company"]),
        &format!("{of}"),
    )?;
    let company_s = company.to_string();
    let (code, gone) = call(
        &h.api,
        "DELETE /api/kinds/classes/{id}",
        &[("id", &company_s)],
        &[],
        "",
    );
    check(code == 200, &format!("{gone}"))?;
    // picking Company made its graph type Organization (from the kind above it), so it's an Organisation by type now
    let after = kind_of(&h, "e101");
    check(
        after["kind"]["name"] == "Organisation" && after["how"] == "type",
        &format!("after: {after}"),
    )?;
    let (code, back) = call(
        &h.api,
        "POST /api/kinds/restore",
        &[],
        &[],
        &gone.to_string(),
    );
    check(code == 200 && n(&back["id"]) == company, &format!("{back}"))?;
    check(
        kind_of(&h, "e101")["kind"]["name"] == "Company",
        "its things are back",
    )?;
    let bad = serde_json::json!({"name": "Odd", "graph_types": ["Spaceship"]}).to_string();
    let (code, _) = call(&h.api, "POST /api/kinds/classes", &[], &[], &bad);
    check(code == 400, "an unknown graph type")
}

#[test]
fn links_fit_their_kinds() -> Result<()> {
    let h = fixture("kinds-links")?;
    call(&h.api, "POST /api/kinds/seed", &[], &[], "{}");
    let link = |src: &str, rel: &str, dst: &str| {
        let body = serde_json::json!({"src": src, "relation": rel, "dst": dst}).to_string();
        call(&h.api, "POST /api/kinds/links", &[], &[], &body)
    };
    let (code, l) = link("e15", "attended", "e6");
    check(code == 200 && l["relation"] == "attended", &format!("{l}"))?;
    let (code, v) = link("e7", "attended", "e6");
    check(code == 400, "a place attends nothing")?;
    check(
        v.to_string().contains("Lahore is a Place"),
        &format!("says why: {v}"),
    )?;
    let (code, _) = link("e15", "knows", "e15");
    check(code == 400, "not to itself")?;
    let (code, _) = link("e15", "nonsense", "e5");
    check(code == 404, "no such relation")?;
    link("e15", "knows", "e5");
    let (_, ls) = call(&h.api, "GET /api/kinds/links", &[], &[("target", "e6")], "");
    check(
        ls["in"][0]["thing"]["name"] == "Ali" && ls["in"][0]["relation"] == "attended",
        &format!("{ls}"),
    )?;
    // the graph's own "attended" edge is offered as a link once it isn't one yet
    {
        let st = h.api.store()?;
        fusion_reads::db::exec(
            &st,
            "INSERT OR IGNORE INTO kg_relations(src, dst, type, created, updated) VALUES (15, 6, 'attended', 0, 0)",
            &[],
        )?;
        fusion_reads::db::commit(&st)?;
    }
    let (_, ls) = call(&h.api, "GET /api/kinds/links", &[], &[("target", "e6")], "");
    check(
        ls["suggested"] == serde_json::json!([]),
        &format!("already linked: {ls}"),
    )?;
    let id = n(&l["id"]).to_string();
    let (code, _) = call(
        &h.api,
        "DELETE /api/kinds/links/{id}",
        &[("id", &id)],
        &[],
        "",
    );
    check(code == 200, "unlinked")?;
    let (_, ls) = call(&h.api, "GET /api/kinds/links", &[], &[("target", "e6")], "");
    check(ls["in"] == serde_json::json!([]), "gone")?;
    check(
        ls["suggested"][0]["relation"] == "attended"
            && ls["suggested"][0]["thing"]["name"] == "Ali",
        &format!("offered from the graph: {ls}"),
    )?;
    // a relation deleted takes its links, and Undo brings both back
    let (_, o) = call(&h.api, "GET /api/kinds", &[], &[], "");
    let knows = o["relations"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["name"] == "knows"))
        .map(|r| n(&r["id"]).to_string())
        .ok_or_else(|| fail("knows"))?;
    let (_, gone) = call(
        &h.api,
        "DELETE /api/kinds/relations/{id}",
        &[("id", &knows)],
        &[],
        "",
    );
    check(
        gone["links"].as_array().map(Vec::len) == Some(1),
        &format!("{gone}"),
    )?;
    call(
        &h.api,
        "POST /api/kinds/restore",
        &[],
        &[],
        &gone.to_string(),
    );
    let (_, ls) = call(
        &h.api,
        "GET /api/kinds/links",
        &[],
        &[("target", "e15")],
        "",
    );
    check(ls["out"][0]["relation"] == "knows", &format!("{ls}"))?;
    let (code, _) = call(&h.api, "GET /api/kinds/of", &[], &[("target", "zz")], "");
    check(code == 400, "a bad target")?;
    let body = serde_json::json!({"target": "e6", "class_id": 9999}).to_string();
    let (code, _) = call(&h.api, "PUT /api/kinds/classify", &[], &[], &body);
    check(code == 404, "no such kind")
}

#[test]
fn the_ai_guesses_kinds_once_until_kinds_change() -> Result<()> {
    let h = fixture("kinds-ai")?;
    add_things(&h)?;
    call(&h.api, "POST /api/kinds/seed", &[], &[], "{}");
    let event = class_id(&h, "Event")?;
    let st = h.api.store()?;
    let calls = std::cell::Cell::new(0);
    let mut ask = |_: &str, user: &str| -> Result<String> {
        calls.set(calls.get() + 1);
        let n = user
            .lines()
            .skip_while(|l| *l != "Names:")
            .skip(1)
            .position(|l| l.contains("Zorblat"))
            .map_or(0, |p| p + 1);
        Ok(format!(
            "{{\"items\": [{{\"n\": {n}, \"kind\": {event}, \"sure\": 0.7, \"why\": \"a festival\"}}]}}"
        ))
    };
    let out = crate::kinds::ai_round(&st, &mut ask, "test-model", 5, None)?;
    let got = |k: &str| fusion_reads::py::get(&out, k).and_then(fusion_reads::db::i);
    // only Zorblat has no cheap guess
    check(
        got("asked") == Some(1) && got("guessed") == Some(1),
        &format!("{out:?}"),
    )?;
    let again = crate::kinds::ai_round(&st, &mut ask, "test-model", 5, None)?;
    check(
        fusion_reads::py::get(&again, "asked").and_then(fusion_reads::db::i) == Some(0)
            && calls.get() == 1,
        "asked once",
    )?;
    let (_, needs) = call(&h.api, "GET /api/kinds/needs", &[], &[], "");
    let z = needs["items"]
        .as_array()
        .and_then(|is| is.iter().find(|i| i["name"] == "Zorblat"))
        .cloned()
        .unwrap_or(Value::Null);
    check(
        z["guess"]["how"] == "ai" && z["guess"]["name"] == "Event",
        &format!("{z}"),
    )?;
    let (_, done) = call(&h.api, "POST /api/kinds/guesses", &[], &[], "{}");
    check(
        done["classed"].as_array().map(Vec::len) == Some(4),
        &format!("{done}"),
    )?;
    Ok(())
}
