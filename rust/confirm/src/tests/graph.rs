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
    // (nor is a relative or an occasion on its own a name to say yes to)
    let plain = h.one("SELECT COUNT(*) FROM kg_entities WHERE name = 'Party'");
    assert_eq!(plain, 1);
    assert_eq!(
        v["total"].as_i64().unwrap(),
        h.one("SELECT COUNT(*) FROM kg_entities") - voiced - plain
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
    // linked another way: theirs is made, the one that was read is hidden, and Undo puts both back
    let q = h.find("link", "Tomas works at Bakery").unwrap();
    assert_eq!(
        q["link"],
        json!({"a": {"id": a, "name": "Tomas", "person": q["link"]["a"]["person"]},
               "b": {"id": b, "name": "Bakery", "person": null}, "what": "works at"})
    );
    let owns = "SELECT COUNT(*) FROM kg_relations WHERE type = 'owns' AND origin = 'yours'";
    let other = h.say(&q["id"], &json!({"answer": "other", "value": "Owns"}));
    assert_eq!(h.one(owns), 1);
    assert_eq!(
        h.one(&format!("SELECT hidden FROM kg_relations WHERE id = {l}")),
        1
    );
    h.undo(&other);
    assert_eq!(h.one(owns), 0);
    assert!(h.find("link", "Tomas works at Bakery").is_some());
    // the same with somebody else in their place
    let c = h.thing("Marta", "Person");
    let marta = format!(
        "SELECT COUNT(*) FROM kg_relations WHERE type = 'works at' AND src = {c} AND dst = {b} AND origin = 'yours'"
    );
    let who = h.say(&q["id"], &json!({"answer": "other", "who": c}));
    assert_eq!(h.one(&marta), 1);
    h.undo(&who);
    assert_eq!(h.one(&marta), 0);
    let (s, _) = h.call(
        "POST /api/questions/{id}/answer",
        &[("id", &format!("link-{l}"))],
        &[],
        &json!({"answer": "other"}),
    );
    assert_eq!(s, 400);
}

/// Two recordings where a name nobody knows was heard badly, twice after the same word, and a word heard well elsewhere.
fn misheard(h: &Home) {
    fusion_reads::unsure::SCHEMA.ensure(&h.st).unwrap();
    let dir = h._dir.0.join("in");
    std::fs::create_dir_all(&dir).unwrap();
    h.sql(
        "UPDATE media SET path = ?1 || '/' || name, dir = ?1",
        &[text(&dir.to_string_lossy())],
    );
    for (media, idx, line) in [
        (1, 0, "We walked to Grenich, then on to the quay."),
        (1, 1, "Is grenich far?"),
        (2, 0, "The quay at grenich was shut."),
        (2, 1, "I like the quay in winter."),
        (2, 2, "They sold the quay to someone."),
    ] {
        h.sql(
            "UPDATE segments SET text = ? WHERE media_id = ? AND idx = ?",
            &[text(line), int(media), int(idx)],
        );
    }
    for (media, word, before, after, p) in [
        (1, "Grenich,", "to", "then", 0.4),
        (1, "grenich", "Is", "far?", 0.2),
        (2, "grenich", "at", "was", 0.3),
        (1, "quay.", "the", "", 0.3),
        (2, "quay", "The", "at", 0.35),
        // (a line that was put right since, and a word nobody needs asking about)
        (2, "grenich", "old", "town", 0.1),
        (2, "the", "like", "quay", 0.1),
        // (a note about a sound isn't a word)
        (2, "*Gunshot*", "", "", 0.1),
        (2, "[music]", "", "", 0.1),
    ] {
        h.sql(
            "INSERT INTO unsure_words(media_id, word, before, after, p) VALUES (?, ?, ?, ?, ?)",
            &[
                int(media),
                text(word),
                text(before),
                text(after),
                Py::Float(p),
            ],
        );
    }
}

impl Home {
    fn says(&self, media: i64, idx: i64) -> String {
        self.st
            .with(|db| {
                db.first(
                    "SELECT text FROM segments WHERE media_id = ? AND idx = ?",
                    &[int(media), int(idx)],
                )
            })
            .unwrap()
            .unwrap()
            .values[0]
            .to_str()
    }
}

#[test]
fn a_misheard_name_is_put_right_everywhere_and_back() {
    let h = home("words");
    misheard(&h);
    h.thing("Greenwich", "Location");
    let v = h.ask(&[("ask", "word")]);
    assert_eq!(v["total"], 2, "{v}");
    let q = &v["questions"][0];
    assert_eq!(q["question"], "Did they say “grenich”?");
    assert_eq!(q["clip"]["text"], "Is grenich far?");
    assert_eq!(q["clip"]["word"], json!([3, 10]));
    assert_eq!(q["others"], json!(["Greenwich"]));
    assert_eq!(q["covers"]["files"], 2);
    // it was never sure of it anywhere: every place it doubted is put right, each as it's written there
    let done = h.say(
        &q["id"],
        &json!({"answer": "other", "value": "Greenwich", "find": q["clip"]["find"]}),
    );
    assert_eq!((&done["settled"], &done["files"]), (&json!(3), &json!(2)));
    assert_eq!(h.says(1, 0), "We walked to Greenwich, then on to the quay.");
    assert_eq!(h.says(1, 1), "Is Greenwich far?");
    assert_eq!(h.says(2, 0), "The quay at Greenwich was shut.");
    assert_eq!(asked(&h.ask(&[("ask", "word")])), ["Did they say “quay”?"]);
    // a line changed again since keeps what it says now
    h.sql(
        "UPDATE segments SET text = 'Is Greenwich far away?' WHERE media_id = 1 AND idx = 1",
        &[],
    );
    h.undo(&done);
    assert_eq!(h.says(1, 0), "We walked to Grenich, then on to the quay.");
    assert_eq!(h.says(1, 1), "Is Greenwich far away?");
    assert_eq!(h.ask(&[("ask", "word")])["total"], 2);
}

#[test]
fn a_word_it_knows_is_changed_only_where_its_the_same_mistake() {
    let h = home("words-known");
    misheard(&h);
    let q = h.find("word", "quay").unwrap();
    let done = h.say(
        &q["id"],
        &json!({"answer": "other", "value": "key", "find": q["clip"]["find"]}),
    );
    // (the other place has "the" before it too)
    assert_eq!(done["settled"], 2);
    assert_eq!(h.says(1, 0), "We walked to Grenich, then on to the key.");
    assert_eq!(
        h.says(2, 1),
        "I like the quay in winter.",
        "it was sure there"
    );
    h.undo(&done);
    assert_eq!(h.says(1, 0), "We walked to Grenich, then on to the quay.");
    // right after all: not doubted any more, nor later
    let q = h.find("word", "quay").unwrap();
    let yes = h.say(
        &q["id"],
        &json!({"answer": "yes", "find": q["clip"]["find"]}),
    );
    assert_eq!(yes["settled"], 2);
    assert!(h.find("word", "quay").is_none());
    h.undo(&yes);
    let q = h.find("word", "quay").unwrap();
    let put_off = h.say(&q["id"], &json!({"answer": "unsure"}));
    assert_eq!(put_off["settled"], 0);
    let (s, _) = h.call(
        "POST /api/questions/{id}/answer",
        &[("id", q["id"].as_str().unwrap())],
        &[],
        &json!({"answer": "no"}),
    );
    assert_eq!(s, 400);
}

#[test]
fn your_ai_has_a_name_and_grows_with_what_it_was_taught() {
    let h = home("your-ai");
    let see = || h.call("GET /api/your-ai", &[], &[], &Value::Null).1;
    let v = see();
    assert_eq!(
        (&v["name"], &v["size"], &v["knows"], &v["next"]),
        (&json!(null), &json!(1), &json!(0), &json!(10))
    );
    let f = h.file("a.mp4", "video");
    let items: Vec<Value> = (0..12)
        .map(|n| json!({"label": "dog", "confidence": 0.7 + f64::from(n) / 100.0, "t0": n}))
        .collect();
    h.found(f, "objects", "image.detect@2", 10.0, &json!(items));
    let q = h.ask(&[])["questions"][0].clone();
    let done = h.say(
        &q["id"],
        &json!({"answer": "yes", "find": q["clip"]["find"]}),
    );
    let v = h
        .call(
            "POST /api/your-ai",
            &[],
            &[],
            &json!({"name": "Pip", "colour": "mint"}),
        )
        .1;
    assert_eq!(
        (&v["name"], &v["size"], &v["knows"]),
        (&json!("Pip"), &json!(2), &json!(12))
    );
    assert_eq!(v["today"], json!({"settled": 12, "answers": 1}));
    assert_eq!(
        v["right"],
        json!([{"topic": "things", "right": 1, "answered": 1}])
    );
    // an answer taken back is taken off what it knows, but it never gets smaller
    h.undo(&done);
    let v = see();
    assert_eq!((&v["size"], &v["knows"]), (&json!(2), &json!(0)));
    let (s, t) = h.call("GET /api/questions/people", &[], &[], &Value::Null);
    assert_eq!((s, t), (200, json!({"people": [], "links": []})));
}
