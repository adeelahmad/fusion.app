use serde_json::{Value, json};

use super::{Home, call, home, person};

fn tie(h: &Home, who: &str, other: &str, word: &str) -> (u16, Value) {
    call(
        h,
        "POST /api/family/ties",
        &[],
        &json!({"person": who, "other": other, "word": word}).to_string(),
    )
}

fn family(h: &Home) -> Value {
    call(h, "GET /api/family", &[], "").1
}

/// What `who` is to `to`.
fn word(h: &Home, who: &str, to: &str) -> String {
    for t in family(h)["ties"].as_array().unwrap() {
        for (a, b, w) in [
            ("src_name", "dst_name", "src_word"),
            ("dst_name", "src_name", "dst_word"),
        ] {
            if t[a] == who && t[b] == to {
                return t[w].as_str().unwrap().to_string();
            }
        }
    }
    String::new()
}

#[test]
fn one_answer_reads_both_ways() {
    let h = home("Sam Rivers");
    person(&h.api.store().unwrap(), "Sam Rivers");
    // the others are nobody yet: they're made
    assert_eq!(tie(&h, "Sam Rivers", "Omar Rivers", "beta").0, 200);
    assert_eq!(
        (
            word(&h, "Omar Rivers", "Sam Rivers"),
            word(&h, "Sam Rivers", "Omar Rivers")
        ),
        ("beta".into(), "parent".into())
    );
    assert_eq!(tie(&h, "Omar Rivers", "Sam Rivers", "father").0, 200);
    assert_eq!(
        (
            word(&h, "Omar Rivers", "Sam Rivers"),
            word(&h, "Sam Rivers", "Omar Rivers")
        ),
        ("beta".into(), "father".into())
    );
    assert_eq!(family(&h)["ties"].as_array().unwrap().len(), 1);
    assert_eq!(family(&h)["me"], "Sam Rivers");
    for (w, back) in [
        ("wife", "partner"),
        ("aunt", "niece or nephew"),
        ("doctor", "patient"),
        ("chess rival", "knows each other"),
    ] {
        let who = format!("Ann {w}");
        tie(&h, "Sam Rivers", &who, w);
        assert_eq!(
            (
                word(&h, &who, "Sam Rivers").as_str(),
                word(&h, "Sam Rivers", &who).as_str()
            ),
            (w, back)
        );
    }
}

#[test]
fn a_new_word_takes_the_old_ones_place_and_loops_are_refused() {
    let h = home("");
    tie(&h, "Omar", "Ann", "sister");
    tie(&h, "Omar", "Ann", "mother");
    let f = family(&h);
    assert_eq!(
        (
            f["ties"].as_array().unwrap().len(),
            &f["ties"][0]["relation"]
        ),
        (1, &json!("parent_of"))
    );
    tie(&h, "Ann", "Rose", "mother");
    let (s, v) = tie(&h, "Rose", "Omar", "father");
    assert_eq!(s, 400, "{v}");
    assert_eq!(tie(&h, "Rose", " rose ", "sister").0, 400);
    assert_eq!(tie(&h, "Rose", "Ann", " ").0, 400);
}

#[test]
fn what_follows_is_asked_never_assumed() {
    let h = home("");
    tie(&h, "Omar", "Ann", "mother");
    tie(&h, "Omar", "Lily", "sister");
    tie(&h, "Ann", "Sam", "husband");
    let ask = |h: &Home| {
        family(h)["maybe"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                format!(
                    "{} {} {}",
                    m["other"].as_str().unwrap(),
                    m["word"].as_str().unwrap(),
                    m["person"].as_str().unwrap()
                )
            })
            .collect::<Vec<_>>()
    };
    let q = ask(&h);
    assert!(
        q.contains(&"Ann mother Lily".to_string()) && q.contains(&"Sam parent Omar".to_string()),
        "{q:?}"
    );
    assert_eq!(family(&h)["ties"].as_array().unwrap().len(), 3);
    let (s, _) = call(
        &h,
        "POST /api/family/no",
        &[],
        r#"{"person": "Omar", "other": "Sam", "relation": "parent_of"}"#,
    );
    assert_eq!(s, 200);
    assert!(!ask(&h).contains(&"Sam parent Omar".to_string()));
    // shared parents: siblings are asked about too
    let h = home("");
    tie(&h, "Omar", "Ann", "mother");
    tie(&h, "Lily", "Ann", "mother");
    assert_eq!(ask(&h).len(), 1);
    assert_eq!(family(&h)["maybe"][0]["relation"], "sibling_of");
}

#[test]
fn a_relationship_taken_away_says_how_to_put_it_back() {
    let h = home("");
    tie(&h, "Omar", "Ann", "mother");
    let id = family(&h)["ties"][0]["id"].to_string();
    let (s, v) = call(&h, "DELETE /api/family/ties/{id}", &[("id", &id)], "");
    assert_eq!(
        (s, v),
        (
            200,
            json!({"person": "Omar", "other": "Ann", "word": "mother"})
        )
    );
    assert_eq!(family(&h)["ties"], json!([]));
    assert_eq!(
        call(&h, "DELETE /api/family/ties/{id}", &[("id", &id)], "").0,
        404
    );
}

#[test]
fn a_merge_keeps_family_and_documents_and_unmerge_gives_them_back() {
    let h = home("");
    let st = h.api.store().unwrap();
    tie(&h, "Omar", "Ann Rivers", "mother");
    tie(&h, "Omar", "Ann", "mother");
    tie(&h, "Ann", "Rose", "mother");
    let id = super::file(&st, "document", "a.pdf", "Report Card\nStudent: Omar").to_string();
    let p = [("id", id.as_str())];
    let (s, v) = call(&h, "PUT /api/papers/{id}", &p, r#"{"people": ["Ann"]}"#);
    assert_eq!(s, 200, "{v}");
    let ties = |h: &Home| {
        family(h)["ties"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["src"] != t["dst"])
            .map(|t| {
                format!(
                    "{} {} {}",
                    t["src_name"].as_str().unwrap(),
                    t["src_word"].as_str().unwrap(),
                    t["dst_name"].as_str().unwrap()
                )
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    fusion_catalogue::people::prepare(&st, "Ann", "Ann Rivers").unwrap();
    st.rename_voice("Ann", "Ann Rivers").unwrap();
    // neither has a recording: the person kept is still there
    assert_eq!(
        ties(&h).into_iter().collect::<Vec<_>>(),
        ["Ann Rivers mother Omar", "Rose mother Ann Rivers"]
    );
    assert_eq!(
        call(&h, "GET /api/papers/{id}", &p, "").1["people"],
        json!(["Ann Rivers"])
    );
    let m = st
        .merges(&pycompat::Py::Str("Ann Rivers".into()), false)
        .unwrap();
    st.unmerge(m[0].get_str("id").unwrap(), &pycompat::Py::None)
        .unwrap();
    assert_eq!(
        ties(&h).into_iter().collect::<Vec<_>>(),
        [
            "Ann Rivers mother Omar",
            "Ann parent Omar",
            "Rose mother Ann"
        ]
    );
    assert_eq!(
        call(&h, "GET /api/papers/{id}", &p, "").1["people"],
        json!(["Ann"])
    );
}
