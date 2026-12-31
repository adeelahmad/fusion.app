//! Days in what's asked. A small model counts them wrong ("Friday" came out as a Tuesday), so the day a person said
//! is read by rules (fusion-calendar's), and what they ask of a day (what's on, what there is to do) is told from the
//! calendar and the to-do list as they stand.

use chrono::{Datelike, NaiveDate};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};

type Span = (NaiveDate, NaiveDate);

pub(super) fn here() -> NaiveDate {
    use fusion_calendar::zone;
    zone::local(zone::here(), zone::now()).date()
}

fn date_of(v: &Value) -> Option<NaiveDate> {
    let day = v.as_str()?.get(..10)?;
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()
}

/// A call's days as the person said them. One day said moves all of the call's by as much; as many said as the call has go
/// in order; anything else stays as the model wrote it.
pub(super) fn put_right(name: &str, asked: &str, mut args: Value, today: NaiveDate) -> Value {
    let said = fusion_calendar::words::days(asked, today);
    if said.is_empty() {
        return args;
    }
    if name == "calendar" {
        let (from, to) = (said[0].0, said[said.len() - 1].1);
        args["from"] = json!(from.to_string());
        args["to"] = json!(to.max(from).to_string());
        return args;
    }
    let Some(all) = args.as_object_mut() else {
        return args;
    };
    let mut has: Vec<NaiveDate> = all.values().filter_map(date_of).collect();
    has.sort_unstable();
    has.dedup();
    let moved = |d: NaiveDate| match (said.as_slice(), has.as_slice()) {
        ([(from, _)], [first, ..]) => d.checked_add_signed(*from - *first),
        (said, has) if said.len() == has.len() => {
            has.iter().position(|h| *h == d).map(|i| said[i].0)
        }
        _ => None,
    };
    for v in all.values_mut() {
        if let Some(d) = date_of(v)
            && let Some(right) = moved(d)
            && let Some(text) = v.as_str()
        {
            *v = json!(format!("{right}{}", &text[10..]));
        }
    }
    args
}

#[derive(Debug, PartialEq, Eq)]
enum About {
    Todos,
    Calendar,
}

/// What's asked of the to-do list or the calendar, when it's all that's asked.
fn about(asked: &str, days: usize) -> Option<About> {
    /// What may be said around it.
    const AROUND: [&str; 44] = [
        "what",
        "whats",
        "s",
        "is",
        "are",
        "do",
        "does",
        "i",
        "have",
        "got",
        "need",
        "to",
        "on",
        "in",
        "at",
        "my",
        "the",
        "show",
        "me",
        "there",
        "anything",
        "any",
        "tell",
        "today",
        "tonight",
        "tomorrow",
        "this",
        "next",
        "week",
        "weekend",
        "for",
        "due",
        "left",
        "still",
        "should",
        "list",
        "please",
        "all",
        "of",
        "open",
        "and",
        "happening",
        "planned",
        "coming",
    ];
    let low = asked
        .to_lowercase()
        .replace("to-do", "todo")
        .replace("to do", "todo");
    let words: Vec<&str> = low
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let is = |w: &str| words.contains(&w);
    if !matches!(
        words.first(),
        Some(&("what" | "whats" | "show" | "is" | "do" | "anything" | "my"))
    ) {
        return None;
    }
    let what = if is("todo") || is("todos") {
        About::Todos
    } else if is("calendar") || days > 0 && low.starts_with("what") && is("on") {
        About::Calendar
    } else {
        return None;
    };
    // (whatever else is said is asked about too: "what do I have to do for the boat?")
    let named = |w: &str| {
        w.starts_with(|c: char| c.is_ascii_digit())
            || ["mon", "tues", "wednes", "thurs", "fri", "satur", "sun"]
                .iter()
                .any(|d| w.strip_prefix(d) == Some("day"))
    };
    words
        .iter()
        .all(|w| {
            AROUND.contains(w)
                || matches!(*w, "todo" | "todos" | "calendar")
                || days > 0 && named(w)
        })
        .then_some(what)
}

/// "Thursday 31 December", with "today" or "tomorrow" beside it.
fn day_name(d: NaiveDate, today: NaiveDate) -> String {
    let near = match (d - today).num_days() {
        0 => "Today, ",
        1 => "Tomorrow, ",
        _ => "",
    };
    let year = if d.year() == today.year() || (d - today).num_days().abs() < 60 {
        String::new()
    } else {
        format!(" {}", d.year())
    };
    format!("{near}{}{year}", d.format("%A %-d %B"))
}

fn span_name((from, to): Span, today: NaiveDate) -> String {
    if from == to {
        return match (from - today).num_days() {
            0 => "today".into(),
            1 => "tomorrow".into(),
            _ => format!("on {}", from.format("%A %-d %B")),
        };
    }
    format!(
        "from {} to {}",
        from.format("%A %-d %B"),
        to.format("%A %-d %B")
    )
}

fn todos(v: &Value, span: Option<Span>, today: NaiveDate) -> String {
    let empty = Vec::new();
    let rows = |k: &str| v[k].as_array().unwrap_or(&empty).iter();
    let line = |t: &Value| {
        let text = t["text"].as_str().unwrap_or_default();
        match date_of(&t["due"]) {
            Some(d) if d < today => format!("- {text} (was due {})", day_name(d, today)),
            Some(d) => format!("- {text} ({})", day_name(d, today)),
            None => format!("- {text}"),
        }
    };
    // (what's late is still to do, whatever the days asked about)
    let asked = |t: &&Value| match (span, date_of(&t["due"])) {
        (None, _) => true,
        (Some((_, to)), Some(d)) => d <= to,
        (Some(_), None) => false,
    };
    let mut due: Vec<&Value> = rows("todos")
        .filter(|t| t["done"].is_null())
        .filter(asked)
        .collect();
    due.sort_by_key(|t| {
        (
            t["due"].is_null(),
            t["due"].as_str().unwrap_or_default().to_string(),
        )
    });
    let undated = rows("todos")
        .filter(|t| t["done"].is_null() && t["due"].is_null())
        .count();
    let when = span.map_or(String::new(), |s| format!(" {}", span_name(s, today)));
    let mut out = if due.is_empty() {
        format!("Nothing is on your to-do list{when}.")
    } else {
        let some = due
            .iter()
            .take(20)
            .map(|t| line(t))
            .collect::<Vec<_>>()
            .join("\n");
        let more = due.len().saturating_sub(20);
        let more = if more > 0 {
            format!("\n- and {more} more")
        } else {
            String::new()
        };
        format!("To do{when}:\n\n{some}{more}")
    };
    if span.is_some() && undated > 0 {
        out.push_str(&format!(
            "\n\n{undated} more {} no day.",
            if undated == 1 { "has" } else { "have" }
        ));
    }
    let maybe: Vec<String> = rows("suggested").take(5).map(line).collect();
    if !maybe.is_empty() {
        out.push_str(&format!(
            "\n\nFound in your email and calls, not on the list yet:\n\n{}",
            maybe.join("\n")
        ));
    }
    out
}

fn calendar(v: &Value, span: Span, today: NaiveDate) -> String {
    let events: Vec<&Value> = v["events"].as_array().into_iter().flatten().collect();
    if events.is_empty() {
        return format!("Nothing is on your calendar {}.", span_name(span, today));
    }
    let mut out = format!("On your calendar {}:\n", span_name(span, today));
    let mut last = None;
    for e in events.iter().take(40) {
        let day = date_of(&e["day"])
            .or_else(|| date_of(&e["start"]))
            .map(|d| d.max(span.0));
        if span.0 != span.1 && day != last {
            if let Some(d) = day {
                out.push_str(&format!("\n**{}**\n", day_name(d, today)));
            }
            last = day;
        }
        let clock = |k: &str| {
            e[k].as_str()
                .and_then(|s| s.get(11..16))
                .unwrap_or_default()
                .to_string()
        };
        let title = e["title"].as_str().unwrap_or_default();
        let time = match (
            e["all_day"].as_bool() == Some(true),
            clock("start"),
            clock("end"),
        ) {
            (true, ..) => String::new(),
            (_, a, b) if a.is_empty() || b.is_empty() || a == b => {
                format!("{a} ").trim_start().into()
            }
            (_, a, b) => format!("{a} to {b} "),
        };
        let place = e["place"].as_str().filter(|p| !p.is_empty());
        let place = place.map_or(String::new(), |p| format!(", {p}"));
        let kind = if e["calendar"] == "todos" {
            " (to do)"
        } else {
            ""
        };
        out.push_str(&format!("\n- {time}{title}{place}{kind}"));
    }
    if events.len() > 40 {
        out.push_str(&format!("\n- and {} more", events.len() - 40));
    }
    out.replace("**\n\n-", "**\n-")
}

pub(super) fn known(asked: &str) -> BoxFuture<'_, Option<(String, String)>> {
    Box::pin(async move {
        let today = here();
        let said = fusion_calendar::words::days(asked, today);
        let span = said
            .first()
            .zip(said.last())
            .map(|(a, b)| (a.0, b.1.max(a.0)));
        let get = |name: &'static str, args: Value| async move {
            super::send(&fusion_actions::action(name)?.request(&args).ok()?)
                .await
                .ok()
        };
        match about(asked, said.len())? {
            About::Todos => {
                let v = get("todos_all", json!({})).await?;
                Some(("todos_all".into(), todos(&v, span, today)))
            }
            About::Calendar => {
                let span = span.unwrap_or((today, today + chrono::Days::new(6)));
                let args = json!({"from": span.0.to_string(), "to": span.1.to_string()});
                let v = get("calendar", args).await?;
                Some(("calendar".into(), calendar(&v, span, today)))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wednesday() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 30).unwrap_or_default()
    }

    #[test]
    fn the_day_said_is_the_day_meant() {
        let right = |name, asked, args| put_right(name, asked, args, wednesday());
        assert_eq!(
            right(
                "todo_add",
                "Add a to-do to buy varnish on Friday",
                json!({"text": "buy varnish", "due": "2027-01-05"})
            ),
            json!({"text": "buy varnish", "due": "2027-01-01"})
        );
        assert_eq!(
            right(
                "event_add",
                "Put dinner with Greta in my calendar tomorrow at 19:00",
                json!({"title": "dinner", "start": "2027-01-05T19:00:00", "end": "2027-01-05T20:00:00"})
            ),
            json!({"title": "dinner", "start": "2026-12-31T19:00:00", "end": "2026-12-31T20:00:00"})
        );
        // two days said and one written: which it is isn't for a rule to say
        let two = json!({"text": "read the 5 January minutes", "due": "2027-01-04"});
        assert_eq!(
            right(
                "todo_add",
                "to-do by Friday: read the 5 January minutes",
                two.clone()
            ),
            two
        );
        let none = json!({"text": "buy tar"});
        assert_eq!(
            right("todo_add", "Add a to-do to buy tar", none.clone()),
            none
        );
        assert_eq!(
            right(
                "calendar",
                "what's on next week?",
                json!({"from": "2027-02-01"})
            ),
            json!({"from": "2027-01-04", "to": "2027-01-10"})
        );
    }

    #[test]
    fn what_is_asked_of_a_day() {
        let of = |q: &str| about(q, fusion_calendar::words::days(q, wednesday()).len());
        for q in [
            "What do I have to do this week?",
            "show my to-dos",
            "What's on my to-do list for Friday?",
        ] {
            assert_eq!(of(q), Some(About::Todos), "{q}");
        }
        for q in [
            "What's on my calendar tomorrow?",
            "what is on tomorrow",
            "What's on my calendar?",
        ] {
            assert_eq!(of(q), Some(About::Calendar), "{q}");
        }
        for q in [
            "What do I have to do for the boat?",
            "Add a to-do to buy varnish on Friday",
            "What did Anna say on Friday?",
            "What do I have to pay by Friday?",
        ] {
            assert_eq!(of(q), None, "{q}");
        }
    }

    #[test]
    fn told_as_they_stand() {
        let v = json!({"todos": [
            {"text": "Pay the water", "due": "2027-01-15", "done": null},
            {"text": "Buy varnish", "due": "2027-01-01", "done": null},
            {"text": "Call Ida", "due": "2026-12-28", "done": null},
            {"text": "Oil the gate", "due": null, "done": null},
        ], "suggested": []});
        let week = fusion_calendar::words::days("this week", wednesday());
        assert_eq!(
            todos(&v, week.first().copied(), wednesday()),
            "To do from Wednesday 30 December to Sunday 3 January:\n\n- Call Ida (was due Monday 28 December)\n\
             - Buy varnish (Friday 1 January)\n\n1 more has no day."
        );
        let v = json!({"events": [{"title": "Dinner with Greta", "day": "2026-12-31", "start": "2026-12-31T19:00",
                                   "end": "2026-12-31T20:00", "all_day": false, "place": "", "calendar": "own"}]});
        let day = fusion_calendar::words::days("tomorrow", wednesday())[0];
        assert_eq!(
            calendar(&v, day, wednesday()),
            "On your calendar tomorrow:\n\n- 19:00 to 20:00 Dinner with Greta"
        );
    }
}
