//! Reminders: what's about to start, for the calendars Fusion says it of ([`crate::store::Calendar::reminds`]).

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Value, json};

use crate::store;
use crate::zone::{self, Tz};

/// The furthest before an event a reminder can be: four weeks.
const FAR: u64 = 28;

/// The reminders whose moment came after `since` and by `now`: `{key, title, body, link}` of each. `me`: as for
/// [`store::on`]. One whose event is over by now isn't said any more.
pub fn due(home: &Path, z: Tz, since: i64, now: i64, me: &[String]) -> Result<Vec<Value>, String> {
    let says: HashSet<String> = store::list(home)?
        .into_iter()
        .filter(|c| c.on && c.reminds())
        .map(|c| c.id)
        .collect();
    if says.is_empty() || since >= now {
        return Ok(Vec::new());
    }
    let from = zone::local(z, since).date();
    let to = zone::plus(zone::local(z, now).date(), FAR);
    let mut out = Vec::new();
    for e in store::on(home, z, zone::less(from, 1), to, me)? {
        let t = &e.time;
        if !says.contains(&e.calendar) || t.end.max(t.start + 60) <= now {
            continue;
        }
        // (one a day before and one ten minutes before that both came while the computer slept: once is enough)
        let came = |m: &i32| {
            let at = t.start - i64::from(*m) * 60;
            since < at && at <= now
        };
        if !t.what.remind.iter().any(came) {
            continue;
        }
        let day = t.first.format("%Y-%m-%d").to_string();
        let said = when(z, t, now);
        out.push(json!({
            "key": format!("event:{}", e.key()),
            "title": if t.what.title.is_empty() { "An event" } else { t.what.title.as_str() },
            "body": if t.what.place.is_empty() { said } else { format!("{said} · {}", t.what.place) },
            "link": format!("/calendar?day={day}&event={}", e.event()),
        }));
    }
    Ok(out)
}

/// "In 10 minutes, at 09:30".
fn when(z: Tz, t: &crate::read::Time, now: i64) -> String {
    let (day, today) = (t.first, zone::local(z, now).date());
    let far = (day - today).num_days();
    let named = match far {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        _ => format!("on {}", day.format("%A, %-d %B")),
    };
    if t.all_day {
        let mut c = named.chars();
        return c
            .next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default();
    }
    let clock = zone::local(z, t.start).format("%H:%M");
    let m = (t.start - now + 30).div_euclid(60);
    match m {
        ..0 => format!("Started at {clock}"),
        0 => format!("Now, at {clock}"),
        1 => format!("In a minute, at {clock}"),
        2..=90 => format!("In {m} minutes, at {clock}"),
        _ if far == 0 => format!("Today at {clock}"),
        _ if far == 1 => format!("Tomorrow at {clock}"),
        _ => format!("{} at {clock}", day.format("%A, %-d %B")),
    }
}
