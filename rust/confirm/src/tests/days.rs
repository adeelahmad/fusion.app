//! The days files say, as the calendar asks for them.

use super::*;

#[test]
fn the_days_a_file_says() {
    let h = home("days");
    let f = h.file("letter.txt", "document");
    let item = |label: &str, value: &str, quote: &str| {
        json!({"label": label, "value": value, "topic": "dates",
        "confidence": 0.9, "quote": quote, "page": 1})
    };
    h.found(
        f,
        "dates-said",
        "text.dates@1",
        10.0,
        &json!([
            item("12 June 2027", "2027-06-12", "The fair is on 12 June 2027."),
            item("3rd of May", "--05-03", "Her birthday is the 3rd of May."),
            item("15:30", "15:30", "Doors open at 15:30."),
        ]),
    );
    assert!(crate::gather::catch_up(&h.st, std::time::Duration::from_secs(20)).unwrap());
    let days = crate::dates::of(&h.st, f).unwrap();
    // (a time on its own isn't a day)
    let mut dates: Vec<&str> = days.iter().map(|d| d.date.as_str()).collect();
    dates.sort_unstable();
    assert_eq!(dates, ["--05-03", "2027-06-12"]);
    let fair = days.iter().find(|d| d.date == "2027-06-12").unwrap();
    assert_eq!(fair.text, "The fair is on 12 June 2027.");
    assert_eq!(fair.target, format!("x{f}"));
    assert_eq!(
        crate::dates::one(&h.st, fair.find).unwrap().as_ref(),
        Some(fair)
    );
    assert_eq!(crate::dates::one(&h.st, 99_999).unwrap(), None);
    // said not to be there, or the file in the trash: not given
    h.sql(
        "UPDATE confirm_finds SET state = 'no' WHERE id = ?",
        &[int(fair.find)],
    );
    assert_eq!(crate::dates::one(&h.st, fair.find).unwrap(), None);
    h.sql(
        "UPDATE resources SET state = 'trashed' WHERE id = ?",
        &[int(f)],
    );
    assert!(crate::dates::of(&h.st, f).unwrap().is_empty());
}
