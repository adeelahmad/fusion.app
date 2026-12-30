//! An agent out of a sentence, by rules: "every weekday at 7:30, tell me who wrote and what's due" fills in when it
//! works, what it looks at and what it may do. It's a start for the person to look over, so a wrong guess costs a tick.

use crate::settings::{Agent, Starts, first_line};

const DAYS: [(&str, &str); 7] = [
    ("monday", "mon"),
    ("tuesday", "tue"),
    ("wednesday", "wed"),
    ("thursday", "thu"),
    ("friday", "fri"),
    ("saturday", "sat"),
    ("sunday", "sun"),
];

/// Whether one of the words is there, whole; one ending in `*` may go on.
fn says(t: &str, any: &[&str]) -> bool {
    any.iter().any(|w| {
        let (w, more) = match w.strip_suffix('*') {
            Some(w) => (w, true),
            None => (*w, false),
        };
        t.match_indices(w).any(|(i, _)| {
            let before = t[..i].chars().next_back();
            let after = t[i + w.len()..].chars().next();
            before.is_none_or(|c| !c.is_alphanumeric())
                && (more || after.is_none_or(|c| !c.is_alphanumeric()))
        })
    })
}

/// A time of day in it: `7:30`, `at 8`, `8am`, `6.30 pm`, `noon`.
fn time(t: &str) -> Option<String> {
    if says(t, &["noon", "midday"]) {
        return Some("12:00".into());
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    for (n, w) in words.iter().enumerate() {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        let digits: String = w
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == ':' || *c == '.')
            .collect();
        let mut rest = w[digits.len()..].to_string();
        let digits = digits.replace('.', ":");
        let (h, m) = digits.split_once(':').unwrap_or((&digits, "00"));
        let (Ok(mut h), Ok(m)) = (h.parse::<u32>(), m.parse::<u32>()) else {
            continue;
        };
        if rest.is_empty() {
            rest = words
                .get(n + 1)
                .map(|x| x.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
                .filter(|x| x == "am" || x == "pm")
                .unwrap_or_default();
        }
        let after_at = n > 0 && matches!(words[n - 1], "at" | "by" | "around" | "before");
        match rest.as_str() {
            "am" if h == 12 => h = 0,
            "pm" if h < 12 => h += 12,
            "am" | "pm" => {}
            // (a bare number is a time only after "at", and never "at 5 euros")
            "" if digits.contains(':') => {}
            "" if after_at => {
                if h < 7 && !says(t, &["morning", "mornings", "night"]) {
                    h += 12;
                }
            }
            _ => continue,
        }
        if h < 24 && m < 60 {
            return Some(format!("{h:02}:{m:02}"));
        }
    }
    None
}

fn every(t: &str) -> Option<(u32, &'static str)> {
    let words: Vec<&str> = t.split_whitespace().collect();
    let i = words.iter().position(|w| *w == "every" || *w == "each")?;
    let unit = |w: &str| match w.trim_matches(|c: char| !c.is_alphanumeric()) {
        "hour" | "hours" => Some("h"),
        "minutes" => Some("m"),
        _ => None,
    };
    if let Some(u) = words.get(i + 1).and_then(|w| unit(w)) {
        return Some((1, u));
    }
    let n = match *words.get(i + 1)? {
        "two" => 2,
        "three" => 3,
        "few" => 3,
        "four" => 4,
        "six" => 6,
        w => w.parse().ok()?,
    };
    let u = unit(words.get(i + 2)?)?;
    Some((if u == "m" { n.max(5) } else { n }, u))
}

/// A title out of what it says: its first words, without the ones about when.
fn title(s: &str) -> String {
    let line = first_line(s);
    let line = line.trim_end_matches(['.', '!', ',']);
    let mut words: Vec<&str> = line.split_whitespace().collect();
    // "Every morning, tell me…": what comes after the comma
    if words.first().is_some_and(|w| {
        [
            "every", "each", "when", "whenever", "at", "on", "after", "once",
        ]
        .contains(&w.to_lowercase().as_str())
    }) && let Some((_, rest)) = line.split_once(", ")
    {
        words = rest.split_whitespace().collect();
    }
    let short: Vec<&str> = words.into_iter().take(7).collect();
    let t = short.join(" ");
    let t = t.trim_end_matches([',', ';', ':', '.']);
    let mut c = t.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The agent a sentence asks for.
pub fn read(sentence: &str) -> Agent {
    let t = sentence.to_lowercase();
    let mut a = Agent {
        about: sentence.trim().to_string(),
        title: title(sentence),
        may: Vec::new(),
        ..Agent::default()
    };
    let look = |a: &mut Agent, id: &str| {
        if !a.looks.iter().any(|l| l == id) {
            a.looks.push(id.into());
        }
    };
    let may = |a: &mut Agent, id: &str| {
        if !a.may.iter().any(|l| l == id) {
            a.may.push(id.into());
        }
    };
    for (words, id) in [
        (
            &[
                "email*",
                "e-mail*",
                "mail",
                "inbox",
                "letters",
                "wrote",
                "write to me",
                "writes to me",
                "replies",
                "reply",
                "an answer",
                "draft*",
                "bill",
                "bills",
                "invoice*",
                "renewal*",
                "receipts",
            ][..],
            "email",
        ),
        (&["newsletter*", "mailing list*"], "mailings"),
        (
            &[
                "calendar*",
                "meetings today",
                "appointment*",
                "schedule",
                "my day",
                "my week",
                "what's on",
                "events",
                "diary",
            ],
            "calendar",
        ),
        (
            &[
                "to-do*",
                "todo*",
                "to do list",
                "have to do",
                "need to do",
                "still to do",
                "left to do",
                "tasks",
                "due",
                "deadline*",
                "my day",
                "my week",
                "late",
            ],
            "todos",
        ),
        (&["my notes", "notes i", "journal*"], "notes"),
        (
            &[
                "document*",
                "pdf*",
                "file",
                "files",
                "contract*",
                "bill",
                "bills",
                "invoice*",
                "report",
                "reports",
                "scan*",
                "paperwork",
            ],
            "documents",
        ),
        (
            &[
                "recording*",
                "recorded",
                "meeting",
                "meetings",
                "call",
                "calls",
                "conversation*",
                "transcript*",
                "voice memo*",
                "said i'd",
            ],
            "recordings",
        ),
        (
            &[
                "news", "feed*", "blog*", "follow", "website*", "podcast*", "articles",
            ],
            "news",
        ),
        (
            &["birthday*", "expir*", "run out", "runs out", "passport*"],
            "dates",
        ),
    ] {
        if says(&t, words) {
            look(&mut a, id);
        }
    }
    for (words, id) in [
        (
            &[
                "tell me",
                "let me know",
                "remind*",
                "alert*",
                "notify",
                "warn*",
                "summar*",
                "say",
                "show me",
                "give me",
                "brief*",
            ][..],
            "tell",
        ),
        (
            &[
                "to-do*",
                "todo*",
                "add a task",
                "remind*",
                "follow up*",
                "follow-up*",
            ],
            "todo",
        ),
        (
            &[
                "write a note",
                "keep a note",
                "make a note",
                "notes with",
                "note with",
                "write down",
                "minutes of",
                "log of",
                "write a report",
                "review of",
                "write a review",
                "write a short review",
            ],
            "note",
        ),
        (
            &[
                "draft*",
                "reply",
                "replies",
                "answer it",
                "answer them",
                "an answer",
                "respond",
                "write back",
            ],
            "draft",
        ),
        (
            &[
                "add to my calendar",
                "on my calendar",
                "to my calendar",
                "add an event",
                "add events",
                "put it on",
            ],
            "event",
        ),
        (&["tag", "tags", "label", "file it under", "sort"], "tag"),
    ] {
        if says(&t, words) {
            may(&mut a, id);
        }
    }
    // when
    let days: Vec<String> = if says(&t, &["weekday*", "working day*", "workday*"]) {
        ["mon", "tue", "wed", "thu", "fri"]
            .map(String::from)
            .to_vec()
    } else if says(&t, &["weekend*"]) {
        ["sat", "sun"].map(String::from).to_vec()
    } else {
        DAYS.iter()
            .filter(|(d, _)| says(&t, &[d, &format!("{d}s")]))
            .map(|(_, k)| (*k).to_string())
            .collect()
    };
    let part = if says(&t, &["morning", "mornings", "wake up", "breakfast"]) {
        Some("08:00")
    } else if says(&t, &["lunch*"]) {
        Some("12:00")
    } else if says(&t, &["afternoon*"]) {
        Some("15:00")
    } else if says(&t, &["evening", "evenings", "end of the day", "end of day"]) {
        Some("18:00")
    } else if says(&t, &["night", "nights", "before bed"]) {
        Some("21:00")
    } else {
        None
    };
    let arrives = says(
        &t,
        &[
            "when a",
            "when an",
            "when i get",
            "when something",
            "whenever",
            "as soon as",
            "after each",
            "after every",
            "after a",
            "comes in",
            "come in",
            "arrives",
            "arrive",
            "each time",
            "every time",
            "when someone",
            "new email*",
            "any new",
        ],
    );
    let daily = says(
        &t,
        &[
            "every day",
            "each day",
            "daily",
            "every week",
            "each week",
            "weekly",
            "once a day",
            "once a week",
        ],
    );
    if let Some((n, unit)) = every(&t) {
        a.starts = Starts {
            when: "every".into(),
            every: n,
            unit: unit.into(),
            ..Starts::default()
        };
    } else if part.is_some() || !days.is_empty() || daily || (time(&t).is_some() && !arrives) {
        let weekly = says(&t, &["every week", "each week", "weekly", "once a week"]);
        a.starts = Starts {
            at: time(&t).unwrap_or_else(|| part.unwrap_or("08:00").into()),
            days: if days.is_empty() && weekly {
                vec!["sun".into()]
            } else {
                days
            },
            ..Starts::default()
        };
    } else if arrives {
        a.starts = Starts {
            when: "new".into(),
            ..Starts::default()
        };
    }
    if a.looks.is_empty() {
        for id in ["email", "calendar", "todos"] {
            look(&mut a, id);
        }
    }
    if a.starts.when == "new" {
        // (how things stand is for a time of day; what comes in is what it waits for)
        if !a
            .looks
            .iter()
            .any(|l| crate::settings::BRINGS.contains(&l.as_str()))
        {
            look(&mut a, "email");
            look(&mut a, "documents");
        }
    }
    may(&mut a, "tell");
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> (String, String, Vec<String>, Vec<String>) {
        let a = read(s).checked().unwrap();
        let when = match a.starts.when.as_str() {
            "time" => format!("{} {}", a.starts.at, a.starts.days.join(",")),
            "every" => format!("every {}{}", a.starts.every, a.starts.unit),
            k => k.to_string(),
        };
        (when.trim().to_string(), a.title, a.looks, a.may)
    }

    #[test]
    fn sentences() {
        let (when, title, looks, may) =
            w("Every weekday at 7:30, tell me who wrote to me and what's due today.");
        assert_eq!(when, "07:30 mon,tue,wed,thu,fri");
        assert_eq!(title, "Tell me who wrote to me and");
        assert_eq!(looks, ["email", "todos"]);
        assert_eq!(may, ["tell"]);

        // the ones the page and the docs give
        let (when, _, looks, may) =
            w("Every weekday at 8, tell me who is waiting for an answer and draft one for each");
        assert_eq!(when, "08:00 mon,tue,wed,thu,fri");
        assert_eq!(
            (looks, may),
            (vec!["email".into()], vec!["tell".into(), "draft".into()])
        );
        assert_eq!(
            w("Every evening at 6, tell me what I still have to do and draft an answer to Ann if she wrote").2,
            ["email", "todos"]
        );

        let (when, _, looks, may) =
            w("When a bill comes in, add a to-do with the amount and the day");
        assert_eq!(when, "new");
        assert_eq!(looks, ["email", "todos", "documents"]);
        assert_eq!(may, ["tell", "todo"]);

        assert_eq!(
            w("draft replies to my email at 6pm on fridays").0,
            "18:00 fri"
        );
        assert_eq!(
            w("draft replies to my email at 6pm on fridays").3,
            ["tell", "draft"]
        );
        assert_eq!(w("Look at my inbox every 2 hours").0, "every 2h");
        assert_eq!(w("Look at my inbox every hour").0, "every 1h");
        assert_eq!(w("Sum up my week every Sunday evening").0, "18:00 sun");
        assert_eq!(w("Each evening say what I got done").0, "18:00");
        assert_eq!(
            w("After each meeting, write a note with who does what").0,
            "new"
        );
        assert_eq!(
            w("After each meeting, write a note with who does what").2,
            ["recordings"]
        );
        assert_eq!(w("Remind me of birthdays in the morning at 9").0, "09:00");
        assert_eq!(w("Help me").2, ["email", "calendar", "todos"]);
        assert_eq!(w("Pay the 20 bills at noon daily").0, "12:00");
        // (words inside others don't count)
        assert_eq!(
            w("What did Friedrich say in the newsroom daily").2,
            ["email", "calendar", "todos"]
        );
    }
}
