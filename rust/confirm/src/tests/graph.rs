//! The names and the links of the fixture's knowledge graph, asked about.

use super::*;

impl Home {
    fn thing(&self, name: &str, kind: &str) -> i64 {
        self.sql(
            "INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES (?, ?, ?, 'llm', 1.0, 1.0)",
            &[text(name), text(kind), text(&fusion_reads::dbpedia::key(name))],
        )
    }

    fn said(&self, media: i64, thing: Option<i64>, link: Option<i64>, idx: i64) {
        self.sql(
            "INSERT INTO kg_evidence(media_id, entity_id, relation_id, idx, t, quote, origin, how, created) \
             VALUES (?, ?, ?, ?, ?, 'q', 'llm', 'mention', 1.0)",
            &[int(media), thing.map_or(Py::None, int), link.map_or(Py::None, int), int(idx), Py::Float(idx as f64)],
        );
    }

    fn one(&self, sql: &str) -> i64 {
        self.st
            .with(|db| crate::store::count(db, sql, &[]))
            .unwrap()
    }

    fn find(&self, ask: &str, guess: &str) -> Option<Value> {
        self.ask(&[("ask", ask), ("n", "100")])["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["guess"] == guess)
            .cloned()
    }
}

#[test]
fn the_name_said_most_is_asked_about_first() {
    let h = home("names");
    let v = h.ask(&[("ask", "name"), ("n", "100")]);
    let n: Vec<i64> = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["covers"]["finds"].as_i64().unwrap())
        .collect();
    assert!(n.len() > 3 && n.windows(2).all(|w| w[0] >= w[1]), "{n:?}");
    // (a person named by their voice is confirmed already, and dates come from the calendar)
    let voiced =
        h.one("SELECT COUNT(*) FROM kg_entities WHERE voice_id IS NOT NULL OR type = 'Date'");
    assert!(voiced > 0);
    assert_eq!(
        v["total"].as_i64().unwrap(),
        h.one("SELECT COUNT(*) FROM kg_entities") - voiced
    );
    let q = &v["questions"][0];
    assert!(q["question"].as_str().unwrap().starts_with("Is "), "{q}");
    assert!(
        q["clip"]["text"].as_str().unwrap().len() > 3
            && q["clip"]["ref"].as_str().unwrap().starts_with('m'),
        "{q}"
    );
    // one file's, and by topic
    let some = h.ask(&[
        ("ask", "name"),
        ("topic", "names"),
        ("ref", &format!("x{}", h.recording(1))),
    ]);
    assert!(some["total"].as_i64().unwrap() < v["total"].as_i64().unwrap());
    let (s, _) = h.call(
        "GET /api/questions",
        &[],
        &[("topic", "nothing")],
        &Value::Null,
    );
    assert_eq!(s, 400);
}

#[test]
fn a_name_is_kept_taken_out_or_put_right() {
    let h = home("name-answers");
    let (a, b) = (h.thing("Tomas", "Person"), h.thing("Bakery", "Person"));
    for i in 0..3 {
        h.said(1, Some(a), None, i);
        h.said(2, Some(b), None, i);
    }
    let q = h.find("name", "Tomas").unwrap();
    assert_eq!(q["question"], "Is Tomas a person?");
    assert_eq!(q["covers"]["finds"], 3);
    let yes = h.say(&q["id"], &json!({"answer": "yes"}));
    assert_eq!(
        (yes["settled"].as_i64(), yes["files"].as_i64()),
        (Some(3), Some(1))
    );
    assert_eq!(
        h.one(&format!("SELECT kept FROM kg_entities WHERE id = {a}")),
        1
    );
    assert!(h.find("name", "Tomas").is_none());
    h.undo(&yes);
    let q = h.find("name", "Tomas").unwrap();

    // not a name: out of the graph with all it had, and all of it back
    let no = h.say(&q["id"], &json!({"answer": "no"}));
    assert_eq!(
        h.one(&format!("SELECT COUNT(*) FROM kg_entities WHERE id = {a}")),
        0
    );
    assert_eq!(h.one("SELECT COUNT(*) FROM kg_bans"), 1);
    h.undo(&no);
    assert_eq!(h.one("SELECT COUNT(*) FROM kg_bans"), 0);
    assert_eq!(h.find("name", "Tomas").unwrap()["covers"]["finds"], 3);

    // another kind of thing
    let q = h.find("name", "Bakery").unwrap();
    let other = h.say(
        &q["id"],
        &json!({"answer": "other", "value": "organization"}),
    );
    assert_eq!(
        h.one(&format!(
            "SELECT COUNT(*) FROM kg_entities WHERE id = {b} AND type = 'Organization' AND kept = 1"
        )),
        1
    );
    h.undo(&other);
    assert_eq!(
        h.find("name", "Bakery").unwrap()["question"],
        "Is Bakery a person?"
    );

    // the right name, and one the graph has already
    let id = h.find("name", "Bakery").unwrap()["id"].clone();
    let named = h.say(&id, &json!({"answer": "other", "value": "Bakersson"}));
    assert_eq!(
        h.one(&format!(
            "SELECT COUNT(*) FROM kg_entities WHERE id = {b} AND name = 'Bakersson' AND kept = 1"
        )),
        1
    );
    h.undo(&named);
    assert_eq!(
        h.one(&format!(
            "SELECT COUNT(*) FROM kg_aliases WHERE entity_id = {b}"
        )),
        0
    );
    let same = h.say(&id, &json!({"answer": "other", "value": "Tomas"}));
    assert_eq!(
        h.one(&format!("SELECT COUNT(*) FROM kg_entities WHERE id = {b}")),
        0
    );
    h.undo(&same);
    assert_eq!(h.find("name", "Bakery").unwrap()["covers"]["finds"], 3);

    // put off: after everything else
    let later = h.say(
        &h.find("name", "Bakery").unwrap()["id"],
        &json!({"answer": "unsure"}),
    );
    let v = h.ask(&[("ask", "name"), ("n", "100")]);
    assert_eq!(asked(&v).last().unwrap(), "Is Bakery a person?");
    h.undo(&later);
    assert_eq!(
        h.one("SELECT COUNT(*) FROM confirm_groups WHERE later IS NOT NULL"),
        0
    );
}

#[test]
fn a_link_a_model_read_is_confirmed_or_hidden() {
    let h = home("links");
    assert_eq!(
        h.ask(&[("ask", "link")])["total"],
        0,
        "mentioned together isn't a claim"
    );
    let (a, b) = (
        h.thing("Tomas", "Person"),
        h.thing("Bakery", "Organization"),
    );
    let l = h.sql(
        "INSERT INTO kg_relations(src, dst, type, origin, created, updated) VALUES (?, ?, 'works at', 'llm', 1.0, 1.0)",
        &[int(a), int(b)],
    );
    h.said(1, None, Some(l), 0);
    h.said(2, None, Some(l), 1);
    let q = h.find("link", "Tomas works at Bakery").unwrap();
    assert_eq!(q["question"], "Is this right: Tomas works at Bakery?");
    assert_eq!(
        (q["covers"]["finds"].as_i64(), q["covers"]["files"].as_i64()),
        (Some(2), Some(2))
    );
    let yes = h.say(&q["id"], &json!({"answer": "yes"}));
    assert!(h.find("link", "Tomas works at Bakery").is_none());
    h.undo(&yes);
    let no = h.say(
        &h.find("link", "Tomas works at Bakery").unwrap()["id"],
        &json!({"answer": "no"}),
    );
    assert_eq!(
        h.one(&format!("SELECT hidden FROM kg_relations WHERE id = {l}")),
        1
    );
    h.undo(&no);
    assert!(h.find("link", "Tomas works at Bakery").is_some());
    let (s, _) = h.call(
        "POST /api/questions/{id}/answer",
        &[("id", &format!("link-{l}"))],
        &[],
        &json!({"answer": "other", "value": "x"}),
    );
    assert_eq!(s, 400);
}
