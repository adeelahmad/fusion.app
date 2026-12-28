//! The Hartleys: an invented family whose calls, email, pictures and papers each say one part of something.

use fusion_catalogue::Store;
use fusion_catchup::when::Day;
use serde_json::{Value, json};

use super::{Home, call, file, home, person, talk};

struct Family {
    h: Home,
    st: std::sync::Arc<Store>,
    monday: Day,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

impl Family {
    /// `n` days after the Monday nearest today.
    fn day(&self, n: i64) -> Day {
        Day(self.monday.0 + n)
    }
    fn iso(&self, n: i64) -> String {
        self.day(n).text()
    }
    fn long(&self, n: i64) -> String {
        let (y, m, d) = self.day(n).ymd();
        format!("{d} {} {y}", MONTHS[(m - 1) as usize])
    }
}

fn hartleys(renewed: bool) -> Family {
    let h = home("Nina Hartley");
    let st = h.api.store().unwrap();
    for n in ["Nina Hartley", "Ruth", "Grace Park", "Colin Webb"] {
        person(&st, n);
    }
    let today = fusion_catchup::store::today(&st).unwrap();
    let w = today.weekday();
    let monday = Day(today.0 - w + if w >= 4 { 7 } else { 0 });
    let f = Family { h, st, monday };
    let st = &f.st;
    talk(
        st,
        &f.iso(-12),
        &[
            (
                "Colin Webb",
                "I've had a look at the roof. With the new gutters it's £1,850, all in.",
            ),
            ("Nina Hartley", "So £1,850, and no extras?"),
            ("Colin Webb", "No extras. I can start on Monday."),
        ],
    );
    talk(
        st,
        &f.iso(-10),
        &[
            (
                "Ruth",
                "The hospital rang this morning. My eye operation is three weeks today, first thing.",
            ),
            (
                "Nina Hartley",
                "All right. I'll drive you to the hospital, Mum.",
            ),
            (
                "Ruth",
                "That's a weight off my mind. And tell Theo I'm making my carrot cake for his party.",
            ),
        ],
    );
    talk(
        st,
        &f.iso(-6),
        &[
            (
                "Nina Hartley",
                "Theo's party is a week on Saturday. Can Leo come?",
            ),
            (
                "Grace Park",
                "He'd love to. One thing, though. Leo is allergic to walnuts.",
            ),
            ("Nina Hartley", "Thank you for telling me."),
        ],
    );
    file(
        st,
        &f.iso(-9),
        "email",
        "Your booking is confirmed: London to Lisbon",
        &format!(
            "Outbound: Friday {}, 09:40, London to Lisbon\nReturn: Friday {}, 18:15, Lisbon to London\nPassengers: Nina Hartley, Omar Hartley, Theo Hartley\nPassports must be valid for at least three months after the day you come home.",
            f.long(11),
            f.long(18)
        ),
    );
    file(
        st,
        &f.iso(-20),
        "image",
        "Theo passport.jpg",
        &format!(
            "PASSPORT\nPassport No. X0000000\nSurname HARTLEY\nGiven names THEO\nName: Theo Hartley\nNationality UTOPIAN\nDate of expiry: {}",
            f.long(if renewed { 900 } else { 60 })
        ),
    );
    file(
        st,
        &f.iso(-5),
        "image",
        "Kitchen board.jpg",
        "THEO'S PARTY\nNext Saturday 2 pm\nLeo, Aisha, Sam\nCarrot cake (Mum)\nHummus + carrots",
    );
    file(
        st,
        &f.iso(-9),
        "document",
        "Mum's carrot cake.txt",
        "Mum's carrot cake\nIngredients\n250 g carrots\n3 eggs\n100 g walnuts, chopped",
    );
    let bill = file(
        st,
        &f.iso(-5),
        "email",
        "Invoice 214: roof and gutters",
        &format!(
            "Hello Nina\nThe roof and the gutters are done.\nTotal due: £2,350.00\nPlease pay by {}",
            f.long(9)
        ),
    );
    super::run(
        st,
        "CREATE TABLE IF NOT EXISTS mail_addresses (address TEXT PRIMARY KEY, name TEXT, voice_id INTEGER, how TEXT)",
        &[],
    );
    super::run(
        st,
        "CREATE TABLE IF NOT EXISTS mail_people (resource_id INTEGER, address TEXT, role TEXT)",
        &[],
    );
    super::run(
        st,
        "INSERT INTO mail_addresses(address, name) VALUES ('colin@webb.example', 'Colin Webb')",
        &[],
    );
    super::run(
        st,
        "INSERT INTO mail_people VALUES (?, 'colin@webb.example', 'from')",
        &[pycompat::Py::Int(bill.into())],
    );
    f
}

fn read(f: &Family) -> Vec<Value> {
    let (s, v) = call(&f.h, "POST /api/noticed/read", &[], r#"{"wait": true}"#);
    assert_eq!(s, 200, "{v}");
    list(f)
}

fn list(f: &Family) -> Vec<Value> {
    let (s, v) = call(&f.h, "GET /api/noticed", &[], "");
    assert_eq!(s, 200, "{v}");
    v["items"].as_array().unwrap().clone()
}

fn kinds(v: &[Value]) -> Vec<&str> {
    let mut k: Vec<&str> = v.iter().map(|n| n["kind"].as_str().unwrap()).collect();
    k.sort_unstable();
    k
}

fn one<'a>(v: &'a [Value], kind: &str) -> &'a Value {
    v.iter()
        .find(|n| n["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} in {v:#?}"))
}

#[test]
fn four_things_no_single_file_says() {
    let f = hartleys(false);
    assert_eq!(
        call(&f.h, "GET /api/noticed", &[], "").1["items"],
        json!([]),
        "nothing before it's read"
    );
    let v = read(&f);
    assert_eq!(kinds(&v), ["bill", "clash", "food", "passport"], "{v:#?}");
    let sources = |n: &Value| -> Vec<String> {
        n["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["at"]["kind"].as_str().unwrap_or("known").to_string())
            .collect()
    };
    let c = one(&v, "clash");
    assert_eq!(
        c["title"],
        "You’re on your way to Lisbon on the day of Ruth’s operation"
    );
    assert_eq!(sources(c), ["recording", "recording", "email"]);
    assert_eq!(c["day"], f.iso(11));
    let p = one(&v, "passport");
    assert_eq!(p["title"], "Theo’s passport runs out too soon for Lisbon");
    assert_eq!(sources(p), ["picture", "email", "email"]);
    assert!(
        !p.to_string().contains("X0000000"),
        "the number stays hidden"
    );
    let a = one(&v, "food");
    assert_eq!(
        a["title"],
        "Leo can’t have walnuts, and the carrot cake has them"
    );
    assert_eq!(a["to"], "Ruth", "she's the one making it: {a:#}");
    assert!(sources(a).contains(&"document".to_string()));
    let b = one(&v, "bill");
    assert_eq!(b["title"], "Colin Webb’s bill is £500 more than agreed");
    assert!(v.iter().all(|n| n["sure"] == json!(true)));
}

#[test]
fn a_new_sentence_makes_a_new_link_and_a_guess_says_so() {
    let f = hartleys(false);
    let before = read(&f).len();
    talk(
        &f.st,
        &f.iso(-4),
        &[(
            "Grace Park",
            "Hi Nina, it's Grace. Leo can't eat sesame either, I forgot to say.",
        )],
    );
    let v = read(&f);
    assert_eq!(v.len(), before + 1);
    let s = v
        .iter()
        .find(|n| n["title"].as_str().unwrap().contains("sesame"))
        .unwrap();
    assert_eq!(s["title"], "Leo can’t have sesame, and hummus may have it");
    assert_eq!(s["sure"], json!(false));
    assert_eq!(s["steps"][2]["on"], "known");
}

#[test]
fn what_the_owner_says_is_wrong_stays_wrong() {
    let f = hartleys(false);
    let v = read(&f);
    let id = one(&v, "food")["steps"][0]["id"].clone();
    assert_eq!(
        call(
            &f.h,
            "POST /api/noticed/wrong",
            &[],
            &json!({"id": id}).to_string()
        )
        .0,
        200
    );
    assert_eq!(kinds(&list(&f)), ["bill", "clash", "passport"]);
    // read again as if its words had changed
    super::run(&f.st, "DELETE FROM noticed_reads", &[]);
    assert_eq!(kinds(&read(&f)), ["bill", "clash", "passport"]);
    assert_eq!(
        call(
            &f.h,
            "POST /api/noticed/wrong",
            &[],
            &json!({"id": id, "wrong": false}).to_string()
        )
        .0,
        200
    );
    assert_eq!(list(&f).len(), 4);
}

#[test]
fn done_kept_and_put_back() {
    let f = hartleys(false);
    let v = read(&f);
    let key = one(&v, "passport")["key"].clone();
    let (s, k) = call(
        &f.h,
        "POST /api/noticed/keep",
        &[],
        &json!({"key": key}).to_string(),
    );
    assert_eq!(s, 200, "{k}");
    let mine = crate::store::all(
        &f.st,
        "SELECT text, due FROM catchup_items WHERE source = 'owner'",
        &[],
    )
    .unwrap();
    assert!(
        mine[0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Renew Theo’s passport before")
    );
    assert_eq!(mine[0]["due"], f.iso(11));
    for (state, left) in [("done", 3), ("open", 4), ("no", 3)] {
        assert_eq!(
            call(
                &f.h,
                "POST /api/noticed/said",
                &[],
                &json!({"key": key, "state": state}).to_string()
            )
            .0,
            200
        );
        assert_eq!(list(&f).len(), left);
    }
    assert_eq!(
        call(&f.h, "POST /api/noticed/keep", &[], r#"{"key": "nothing"}"#).0,
        404
    );
}

#[test]
fn a_renewed_passport_settles_it() {
    let f = hartleys(true);
    assert_eq!(kinds(&read(&f)), ["bill", "clash", "food"]);
}
