//! The name review on invented Roman Urdu / Punjabi lines (never real data): a copy of the HTTP fixture's
//! catalogue (invented people Hina, Ali, Sara) with one more invented recording.

use std::sync::Arc;

use fusion_catalogue::Store;

use super::*;
use crate::db::{self, at, i};
use crate::py::{int, s};

struct Gone(std::path::PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (Gone, Arc<Store>) {
    let base = std::env::var("TMPDIR")
        .unwrap_or_else(|_| format!("{}/scratch/tmp", std::env::var("HOME").unwrap_or_default()));
    let dir = std::path::Path::new(&base).join(format!(
        "review-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
    std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
    let st = Store::new(&dir.join("pytts.db").to_string_lossy())
        .and_then(Store::open)
        .unwrap_or_else(|e| panic!("{}", e.message));
    (Gone(dir), Arc::new(st))
}

/// Invented lines, as speech-to-text writes Roman Urdu and Punjabi: a capital at each line's start and often
/// mid-line after a pause.
const LINES: [&str; 8] = [
    "Main ghar pe hoon, Ali. Hoon zara late. Dekhi tum ne woh video?",
    "Haan Dekhi. Kaha tha na Bahar mat jao, baarish hai.",
    "Ali ne Kaha Karachi wali flight kal hai, Dubai se hoke.",
    "Acha phir Ghar aa jao, Hina ne biryani banayi hai.",
    "Tumara Banda kidhar hai? Woh Office mein Baise hi baitha hai.",
    "Sara bata rahi thi Naila Thailand ja rahi hai agle mahine.",
    "Pakistan mein Bade log aise hi karte hain, Sare ke sare.",
    "Chale phir, Bataan baad mein.",
];

fn add_recording(st: &Store) -> i64 {
    let mid = db::exec(
        st,
        "INSERT INTO media(path, name, title) VALUES ('/invented/gup-shup.wav', 'gup-shup.wav', 'Gup shup')",
        &[],
    )
    .unwrap_or_else(|e| panic!("{e}"))
    .lastrowid;
    for (k, line) in LINES.iter().enumerate() {
        db::exec(
            st,
            "INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES (?, ?, ?, ?, ?, ?)",
            &[
                int(mid),
                int(k as i64),
                Py::Float(k as f64 * 5.0),
                Py::Float(k as f64 * 5.0 + 4.0),
                s(if k % 2 == 0 { "S1" } else { "S2" }),
                s(*line),
            ],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }
    for (label, voice) in [("S1", "Ali"), ("S2", "Sara")] {
        db::exec(
            st,
            "INSERT INTO speakers(media_id, label, voice_id) VALUES (?, ?, (SELECT id FROM voices WHERE name = ?))",
            &[int(mid), s(label), s(voice)],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }
    db::commit(st).unwrap_or_else(|e| panic!("{e}"));
    mid
}

fn names_of(st: &Store, mid: i64) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = db::all(
        st,
        "SELECT DISTINCT e.name, e.type FROM kg_evidence x JOIN kg_entities e ON e.id = x.entity_id WHERE \
         x.media_id = ? AND e.hidden = 0",
        &[int(mid)],
    )
    .unwrap_or_else(|e| panic!("{e}"))
    .iter()
    .map(|r| (str_or_empty(at(r, "name")), pstr(at(r, "type"))))
    .collect();
    v.sort();
    v
}

fn build(st: &Arc<Store>, mid: i64) {
    crate::graph_build::catch_up(st, None, 25, Some(vec![mid]), true, None)
        .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn everyday_words_are_not_names_but_places_and_people_are() {
    let (_d, st) = fixture();
    let mid = add_recording(&st);
    build(&st, mid);
    let got = names_of(&st, mid);
    let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
    for junk in [
        "Hoon",
        "Dekhi",
        "Kaha",
        "Bahar",
        "Ghar",
        "Tumara",
        "Banda",
        "Baise",
        "Bade",
        "Sare",
        "Chale",
        "Bataan",
        "zara",
        "Woh Office",
        "Naila Thailand",
    ] {
        assert!(!names.contains(&junk), "{junk} isn't a name: {got:?}");
    }
    for (name, typ) in [
        ("Karachi", "Location"),
        ("Dubai", "Location"),
        ("Pakistan", "Location"),
        ("Thailand", "Location"),
    ] {
        assert!(
            got.iter().any(|(n, t)| n == name && t == typ),
            "{name} is a {typ}: {got:?}"
        );
    }
    assert!(names.contains(&"Ali") && names.contains(&"Sara"), "{got:?}");
    assert!(
        names.contains(&"Naila"),
        "a capitalised first name stays: {got:?}"
    );
}

/// Junk the old builds left (as on the owner's screenshot), cleaned by words and then by the model's answers.
fn junk(st: &Store, name: &str, typ: &str, origin: &str, mid: i64, quote: &str) -> i64 {
    let eid = db::exec(
        st,
        "INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES (?, ?, ?, ?, 0, 0)",
        &[s(name), s(typ), s(key(name)), s(origin)],
    )
    .unwrap_or_else(|e| panic!("{e}"))
    .lastrowid;
    db::exec(
        st,
        "INSERT INTO kg_evidence(media_id, entity_id, idx, quote, origin, how, created) VALUES (?, ?, 0, ?, ?, 'mention', 0)",
        &[int(mid), int(eid), s(quote), s(origin)],
    )
    .unwrap_or_else(|e| panic!("{e}"));
    eid
}

fn hidden(st: &Store, eid: i64) -> bool {
    db::one(
        st,
        "SELECT hidden FROM kg_entities WHERE id = ?",
        &[int(eid)],
    )
    .unwrap_or_else(|e| panic!("{e}"))
    .is_none_or(|r| at(&r, "hidden").truthy())
}

#[test]
fn words_then_ai_batches_clean_old_junk() {
    let (_d, st) = fixture();
    let mid = add_recording(&st);
    build(&st, mid);
    let zara = junk(&st, "zara", "Location", "dbpedia", mid, "Hoon zara late");
    let hoon = junk(&st, "Hoon", "Person", "rules", mid, "Hoon zara late");
    let office = junk(&st, "Office", "Location", "rules", mid, "Woh Office mein");
    let naila = junk(
        &st,
        "Naila",
        "Other",
        "rules",
        mid,
        "Naila Thailand ja rahi hai",
    );
    let karchi = junk(
        &st,
        "Karchi",
        "Location",
        "rules",
        mid,
        "Karchi wali flight",
    );
    let alu = junk(&st, "Aliyy", "Other", "rules", mid, "Aliyy ne kaha");
    let fusionp = junk(
        &st,
        "Fusion app",
        "Other",
        "rules",
        mid,
        "Fusion app ka launch",
    );
    db::commit(&st).unwrap_or_else(|e| panic!("{e}"));

    // step 1 (words, no model): the everyday word and the lower-case one go
    let mut asked: Vec<String> = Vec::new();
    let mut fake = |_sys: &str, user: &str| -> fusion_config::Result<String> {
        asked.push(user.to_string());
        if user.starts_with("Pairs:") {
            return Ok("{\"pairs\": []}".into());
        }
        // the model's answers, by name: Office isn't one, Naila is a person, Karchi is Karachi, Aliyy is Ali,
        // Fusion app is a project
        let mut items = Vec::new();
        for line in user.lines() {
            let Some((n, rest)) = line.split_once(". ") else {
                continue;
            };
            let Ok(n) = n.parse::<i64>() else { continue };
            let name = rest.split(" (").next().unwrap_or("");
            items.push(match name {
                "Office" => format!("{{\"n\": {n}, \"entity\": false}}"),
                "Naila" => format!("{{\"n\": {n}, \"entity\": true, \"type\": \"Person\", \"name\": \"Naila\"}}"),
                "Karchi" => format!("{{\"n\": {n}, \"entity\": true, \"type\": \"Location\", \"name\": \"Karachi\"}}"),
                "Aliyy" => format!("{{\"n\": {n}, \"entity\": true, \"type\": \"Person\", \"same_as\": \"Ali\"}}"),
                "Fusion app" => format!("{{\"n\": {n}, \"entity\": true, \"type\": \"Project\", \"name\": \"Fusion app\"}}"),
                _ => format!("{{\"n\": {n}, \"entity\": true}}"),
            });
        }
        Ok(format!(
            "```json\n{{\"names\": [{}]}}\n```",
            items.join(", ")
        ))
    };
    let t = round(&st, Some(&mut fake), "fake-1", 3, None).unwrap_or_else(|e| panic!("{e}"));
    assert!(t.words >= 2, "{t:?}");
    assert!(
        hidden(&st, zara) && hidden(&st, hoon),
        "words cleaned zara and Hoon"
    );
    assert!(hidden(&st, office), "the model said Office isn't a name");
    assert!(!hidden(&st, naila));
    let ty = |eid: i64| {
        db::one(
            &st,
            "SELECT type FROM kg_entities WHERE id = ?",
            &[int(eid)],
        )
        .unwrap_or_else(|e| panic!("{e}"))
        .map(|r| pstr(at(&r, "type")))
    };
    assert_eq!(ty(naila).as_deref(), Some("Person"));
    assert_eq!(ty(fusionp).as_deref(), Some("Project"));
    assert_eq!(ty(karchi), None, "Karchi was merged into Karachi");
    assert_eq!(ty(alu), None, "Aliyy was merged into Ali");
    let ali_alias = db::one(
        &st,
        "SELECT e.voice_id FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id WHERE a.key = 'aliyy'",
        &[],
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        ali_alias.is_some_and(|r| at(&r, "voice_id").truthy()),
        "Aliyy is now a name of Ali's person (with his voice)"
    );
    assert!(t.merged >= 2 && t.dropped >= 1, "{t:?}");
    let all_asked = asked.join("\n");
    assert!(
        !all_asked.contains("zara") && !all_asked.contains("Hoon ("),
        "words go first, free: {all_asked}"
    );

    // each name is asked about once: a second round asks nothing
    let before = asked.len();
    let mut again = |_s: &str, _u: &str| -> fusion_config::Result<String> { panic!("asked again") };
    let t2 = round(&st, Some(&mut again), "fake-1", 3, None);
    assert!(
        t2.is_err() || asked.len() == before,
        "only pairs may be asked: {t2:?}"
    );

    // a rebuild doesn't bring Office back (the build finds "Office" in line 5; the review said it's no name)
    build(&st, mid);
    assert!(
        !names_of(&st, mid).iter().any(|(n, _)| n == "Office"),
        "{:?}",
        names_of(&st, mid)
    );

    // undo takes the verdict back and makes it yours: the next build finds it again
    let r = undo(&st, "office").unwrap_or_else(|e| panic!("{e}"));
    assert!(!crate::py::get_or_none(&r, "key").to_str().is_empty());
    build(&st, mid);
    assert!(
        names_of(&st, mid).iter().any(|(n, _)| n == "Office"),
        "{:?}",
        names_of(&st, mid)
    );
    let _ = office;
    let st2 = status(&st, 10).unwrap_or_else(|e| panic!("{e}"));
    assert!(i(crate::py::get_or_none(&st2, "dropped")).unwrap_or(0) >= 2);
}

#[test]
fn your_fix_wins() {
    let (_d, st) = fixture();
    let mid = add_recording(&st);
    build(&st, mid);
    let e = db::one(
        &st,
        "SELECT id FROM kg_entities WHERE name = 'Thailand'",
        &[],
    )
    .unwrap_or_else(|e| panic!("{e}"))
    .and_then(|r| i(at(&r, "id")))
    .unwrap_or_else(|| panic!("Thailand was found"));
    fix(&st, e, false, Some("Organization")).unwrap_or_else(|e| panic!("{e}"));
    assert!(fix(&st, e, false, Some("Planet")).is_err());
    build(&st, mid);
    let t = db::one(&st, "SELECT type FROM kg_entities WHERE id = ?", &[int(e)])
        .unwrap_or_else(|e| panic!("{e}"))
        .map(|r| pstr(at(&r, "type")));
    assert_eq!(t.as_deref(), Some("Organization"));
    fix(&st, e, true, None).unwrap_or_else(|e| panic!("{e}"));
    build(&st, mid);
    assert!(!names_of(&st, mid).iter().any(|(n, _)| n == "Thailand"));
    let (auto, ai) = options(&st).unwrap_or_else(|e| panic!("{e}"));
    assert!(auto && ai, "both on by default");
    set_options(&st, None, Some(false)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        options(&st).unwrap_or_else(|e| panic!("{e}")),
        (true, false)
    );
    assert!(everyday("Bade Log", &crate::stopwords::words("graph")));
    assert!(!everyday("Ali Bhai", &crate::stopwords::words("graph")));
    assert!(lower_only("dete") && !lower_only("Dubai"));
}

#[test]
fn what_fusions_own_model_hid_comes_back_once() {
    let (_d, st) = fixture();
    let mid = add_recording(&st);
    build(&st, mid);
    let ok = |r: fusion_config::Result<i64>| r.unwrap_or_else(|e| panic!("{e}"));
    let karchi = junk(&st, "Karchi", "Other", "rules", mid, "Karchi wali flight");
    let mut fake = |_sys: &str, user: &str| -> fusion_config::Result<String> {
        let n = user
            .lines()
            .find(|l| l.contains(". Karchi "))
            .and_then(|l| l.split('.').next())
            .unwrap_or("1");
        Ok(format!(
            "{{\"names\": [{{\"n\": {n}, \"entity\": false}}]}}"
        ))
    };
    let mut tally = Tally::default();
    review_batch(&st, &mut fake, "ai", &mut tally).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(tally.dropped, 1);
    assert!(hidden(&st, karchi));
    assert_eq!(ok(take_back_own(&st, "ai")), 1);
    assert!(
        !hidden(&st, karchi),
        "shown again, and open for a better model"
    );
    // once: what a model says after that stays
    review_batch(&st, &mut fake, "ai", &mut tally).unwrap_or_else(|e| panic!("{e}"));
    assert!(hidden(&st, karchi));
    assert_eq!(ok(take_back_own(&st, "ai")), 0);
    assert!(hidden(&st, karchi));
}
