use fusion_catchup::when::Day;
use serde_json::json;

use crate::facts::{Fact, Kind, Line, Page, compiled, find};
use crate::foods;

/// Wednesday 3 February 2027.
fn wed() -> Day {
    Day::of(2027, 2, 3).unwrap()
}

fn page(kind: Kind, title: &str, lines: &[&str]) -> Vec<Fact> {
    find(&Page {
        kind,
        title: title.into(),
        day: Some(wed()),
        from: (kind == Kind::Email).then(|| "Colin Webb".to_string()),
        lines: lines
            .iter()
            .map(|l| {
                let (by, text) = match l.split_once(": ") {
                    Some((w, t)) if kind == Kind::Recording => (Some(w.to_string()), t),
                    _ => (None, *l),
                };
                Line {
                    label: by.clone(),
                    by,
                    text: text.into(),
                    ..Line::default()
                }
            })
            .collect(),
    })
}

fn of<'a>(f: &'a [Fact], kind: &str) -> Vec<&'a Fact> {
    f.iter().filter(|x| x.kind == kind).collect()
}

#[test]
fn the_patterns_are_well_formed() {
    assert!(compiled());
}

#[test]
fn a_booking_is_a_trip_with_its_days_place_and_travellers() {
    let f = page(
        Kind::Email,
        "Your booking is confirmed: London to Lisbon",
        &[
            "Thank you for booking with Skylark Air.",
            "Outbound: Friday 19 February 2027, 09:40, London to Lisbon",
            "Return: Friday 26 February 2027, 18:15, Lisbon to London",
            "Passengers: Nina Hartley, Omar Hartley and Theo Hartley",
            "Every passport must be valid for at least three months after the day you leave Portugal.",
        ],
    );
    assert_eq!(
        of(&f, "trip")[0].data,
        json!({"from": "2027-02-19", "to": "2027-02-26", "place": "Lisbon", "who": ["Nina Hartley", "Omar Hartley", "Theo Hartley"]})
    );
    assert_eq!(of(&f, "rule")[0].data["months"], 3);
    // travellers a line each, a hotel's words, an American date
    let f = page(
        Kind::Document,
        "Hotel reservation",
        &[
            "Check-in: March 2, 2027",
            "Check-out: March 5, 2027",
            "Guests:",
            "- Ms Nina Hartley",
            "- Omar Hartley",
            "",
            "Breakfast is included",
        ],
    );
    let t = &of(&f, "trip")[0].data;
    assert_eq!(
        (t["from"].as_str(), t["to"].as_str()),
        (Some("2027-03-02"), Some("2027-03-05"))
    );
    assert_eq!(t["who"], json!(["Nina Hartley", "Omar Hartley"]));
}

#[test]
fn an_advert_for_flights_is_not_a_trip() {
    let f = page(
        Kind::Email,
        "Flights to Lisbon from £29",
        &[
            "Fly between 1 March 2027 and 30 June 2027.",
            "Offer ends 9 February 2027.",
        ],
    );
    assert!(of(&f, "trip").is_empty(), "{f:?}");
}

#[test]
fn what_someone_cannot_have() {
    let who = |lines: &[&str]| -> Vec<(String, String)> {
        page(Kind::Recording, "Call", lines)
            .iter()
            .filter(|f| f.kind == "avoid")
            .map(|f| {
                (
                    f.data["who"].as_str().unwrap().into(),
                    f.data["food"].as_str().unwrap().into(),
                )
            })
            .collect()
    };
    let is = |lines: &[&str], n: &str, food: &str| {
        assert_eq!(
            who(lines),
            vec![(n.to_string(), food.to_string())],
            "{lines:?}"
        );
    };
    is(
        &["Grace: One thing, though. Leo is allergic to walnuts."],
        "Leo",
        "walnuts",
    );
    is(
        &[
            "Nina: Can Leo come?",
            "Grace: He'd love to. He's really allergic to walnuts, though.",
        ],
        "Leo",
        "walnuts",
    );
    is(&["Grace: Leo can't eat sesame either."], "Leo", "sesame");
    is(&["Grace: Leo's got a nut allergy."], "Leo", "nuts");
    is(&["Omar: I'm allergic to prawns."], "Omar", "shellfish");
    is(
        &["Omar: My brother Daniel is a coeliac."],
        "Daniel",
        "gluten",
    );
    assert_eq!(
        who(&["Grace: Leo is allergic to peanuts and shellfish."]).len(),
        2
    );
    // questions, what's over, and things that aren't food
    for l in [
        "Nina: Is Leo allergic to walnuts?",
        "Grace: Leo used to be allergic to eggs.",
        "Grace: Leo can't have it both ways.",
        "Omar: I'm allergic to meetings.",
        "Omar: You can't eat that much cake.",
    ] {
        assert!(who(&[l]).is_empty(), "{l}");
    }
}

#[test]
fn a_gathering_written_and_said() {
    let f = page(
        Kind::Picture,
        "IMG_2210.jpg",
        &[
            "THEO'S PARTY",
            "Next Saturday 2 pm",
            "Leo, Aisha, Sam",
            "Carrot cake (Mum)",
            "Hummus + carrots",
        ],
    );
    let g = of(&f, "gathering");
    assert_eq!(
        (g[0].data["topic"].as_str(), g[0].data["day"].as_str()),
        (Some("party"), Some("2027-02-13"))
    );
    assert_eq!(g[0].data["near"].as_array().unwrap().len(), 5);
    let f = page(
        Kind::Recording,
        "Call",
        &[
            "Nina: Theo's party is a week on Saturday. Can Leo come?",
            "Grace: He'd love to.",
        ],
    );
    assert_eq!(of(&f, "gathering")[0].data["day"], "2027-02-13");
    // no day: only the sentence itself is about it
    let f = page(
        Kind::Recording,
        "Call",
        &[
            "Ruth: I'm making my carrot cake for his party.",
            "Ruth: The cat is fine.",
        ],
    );
    let g = of(&f, "gathering");
    assert!(g[0].data["day"].is_null());
    assert_eq!(g[0].data["near"].as_array().unwrap().len(), 1);
}

#[test]
fn a_recipe_and_what_is_in_it() {
    let f = page(
        Kind::Document,
        "Mum's carrot cake.txt",
        &[
            "Mum's carrot cake",
            "Ingredients",
            "250 g carrots, grated",
            "3 eggs",
            "100 g walnuts, chopped",
            "Bake for 45 minutes.",
        ],
    );
    let r = &of(&f, "recipe")[0].data;
    assert_eq!(r["title"], "Mum's carrot cake");
    assert_eq!(r["lines"].as_array().unwrap().len(), 3);
    assert!(
        of(
            &page(
                Kind::Document,
                "Minutes",
                &["We met at 3.", "2 large rooms are free."]
            ),
            "recipe"
        )
        .is_empty()
    );
}

#[test]
fn prices_said_and_a_bill() {
    let f = page(
        Kind::Recording,
        "Call",
        &[
            "Colin: For the whole roof and the new gutters, it's £1,850, all in.",
            "Nina: So 1,850 pounds?",
            "Colin: That's right.",
        ],
    );
    let p = of(&f, "price");
    assert_eq!(p.len(), 2);
    assert!(
        p.iter()
            .all(|p| p.data["amount"] == json!(1850.0) && p.data["currency"] == "£")
    );
    let f = page(
        Kind::Email,
        "Invoice 214: roof and gutters",
        &[
            "Labour £1,600.00",
            "Materials £750.00",
            "Total due: £2,350.00",
            "Please pay by 17 February 2027.",
        ],
    );
    let b = &of(&f, "bill")[0].data;
    assert_eq!(
        (b["amount"].as_f64(), b["by"].as_str(), b["from"].as_str()),
        (Some(2350.0), Some("2027-02-17"), Some("Colin Webb"))
    );
    assert!(b["about"].as_array().unwrap().contains(&json!("gutter")));
}

#[test]
fn foods_by_their_other_names() {
    let f = |n: &str| foods::food(n).unwrap();
    assert_eq!(f("walnuts").on("100 g walnuts, chopped"), Some("walnut"));
    assert_eq!(f("nuts").on("1 coconut"), None);
    assert_eq!(f("walnuts").on("No walnuts please"), None);
    assert_eq!(f("nuts").on("nut-free bars"), None);
    assert_eq!(f("sesame").on("Hummus + carrots"), None);
    assert_eq!(f("sesame").usually_in("Hummus + carrots"), Some("hummus"));
    assert_eq!(
        foods::named("walnuts")
            .iter()
            .map(|f| f.name)
            .collect::<Vec<_>>(),
        ["walnuts"]
    );
    assert_eq!(foods::named("eggs and milk").len(), 2);
}
