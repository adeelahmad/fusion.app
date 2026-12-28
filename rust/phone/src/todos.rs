//! To-dos (ADR-163): all of them, and those of one home.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Among, Block, Go, Lead, Row, State, Tell};
use crate::recording::write;
use crate::screens::{Here, button, chip, head, join, list, may_change, s};
use crate::when::{Clock, count};

fn set(id: i64, body: Value) -> Tell {
    Tell::call("PATCH", format!("todo?id={id}"), body)
}

fn row(t: &Value, clock: &Clock, change: bool, in_home: bool) -> Row {
    let id = t["id"].as_i64().unwrap_or(0);
    let text = s(t, "text");
    let done = !t["done"].is_null();
    let due = s(t, "due");
    let (day, late) = clock.due(due);
    let mut r = Row {
        lead: Lead::Icon(if done { "checkmark.circle" } else { "circle" }),
        title: text.into(),
        detail: join([
            if in_home {
                String::new()
            } else {
                s(t, "home").into()
            },
            day,
        ]),
        state: (late && !done).then(|| State {
            label: "Late".into(),
            good: false,
        }),
        ..Row::default()
    };
    if !change {
        return r;
    }
    r.lead_act = Some(Act::Do {
        tell: set(id, json!({"done": !done})),
        said: if done { "To do again" } else { "Done" }.into(),
        undo: Some(set(id, json!({"done": done}))),
    });
    let on =
        |label: &str, day: String| button(label, false, Act::Tell(set(id, json!({"due": day}))));
    let mut days = vec![
        on("Today", clock.date(0)),
        on("Tomorrow", clock.date(1)),
        on("In a week", clock.date(7)),
        button(
            "Another day",
            false,
            write(
                "Which day?",
                &clock.date(14),
                due,
                false,
                set(id, json!({})),
                "due",
            ),
        ),
    ];
    if !due.is_empty() {
        days.push(on("No day", String::new()));
    }
    r.menu = vec![
        button(
            "Change the words",
            false,
            write(
                "What is there to do?",
                "",
                text,
                false,
                set(id, json!({})),
                "text",
            ),
        ),
        button(
            "Give it a day",
            false,
            Act::Menu {
                title: "Which day?".into(),
                choices: days,
            },
        ),
        button(
            "Move",
            false,
            Act::Pick {
                title: "Which project or area is it for?".into(),
                among: Among::Homes,
                new: false,
                make: None,
                tell: set(id, json!({})),
                into: "home_id".into(),
            },
        ),
    ];
    if !t["home_id"].is_null() {
        r.menu.push(button(
            "Take it out of its home",
            false,
            Act::Tell(set(id, json!({"home_id": null}))),
        ));
    }
    r.menu.push(button(
        "Delete",
        false,
        Act::Do {
            tell: Tell::call("DELETE", format!("todo?id={id}"), Value::Null),
            said: "Deleted".into(),
            undo: Some(set(id, json!({"deleted": false}))),
        },
    ));
    r
}

/// Ask for a new one, in this home or in none.
pub(crate) fn add(home: Option<i64>) -> Act {
    write(
        "What is there to do?",
        "Order the tiles",
        "",
        false,
        Tell::call("POST", "todo".into(), json!({"home_id": home})),
        "text",
    )
}

pub(crate) fn page(c: &Client<'_>, here: &Here<'_>, done: bool) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", if done { "todos?done=1" } else { "todos" }, None)?;
    let change = may_change(here);
    let mut top = Vec::new();
    if change {
        top.push(chip("Add a to-do", None, false, add(None)));
    }
    top.push(chip(
        "Done too",
        None,
        done,
        Act::Swap(Go::Todos { done: !done }),
    ));
    let mut b = vec![Block::Try(top)];
    let (open, ticked): (Vec<&Value>, Vec<&Value>) =
        list(&v, "todos").iter().partition(|t| t["done"].is_null());
    if open.is_empty() {
        b.push(Block::Note(
            "Nothing to do. You can also say \"Add a to-do to Fusion\" to Siri.".into(),
        ));
    }
    b.extend(
        open.iter()
            .map(|t| Block::Row(row(t, &here.clock, change, false))),
    );
    if !ticked.is_empty() {
        b.push(head("Done", ""));
        b.extend(
            ticked
                .iter()
                .map(|t| Block::Row(row(t, &here.clock, change, false))),
        );
    }
    Ok(b)
}

/// The open ones of a home, for its page. A Fusion from before to-dos has none.
pub(crate) fn of_home(c: &Client<'_>, here: &Here<'_>, id: i64) -> Vec<Block> {
    let Ok(v) = c.json("GET", &format!("todos?home={id}"), None) else {
        return Vec::new();
    };
    let open = list(&v, "todos");
    if open.is_empty() {
        return Vec::new();
    }
    let mut b = vec![head("To-dos", &count(open.len() as u64, "to-do"))];
    b.extend(
        open.iter()
            .map(|t| Block::Row(row(t, &here.clock, may_change(here), true))),
    );
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOCK: Clock = Clock {
        now: 1_798_416_000, // 2026-12-28, midnight
        offset: |_| 0,
    };

    #[test]
    fn a_row_ticks_moves_and_is_late() {
        let t = json!({"id": 4, "text": "Pay the rent", "home_id": 2, "home": "Flat", "due": "2026-12-27", "done": null});
        let r = row(&t, &CLOCK, true, false);
        assert_eq!(r.detail, "Flat, Yesterday");
        assert_eq!(r.state.as_ref().map(|s| s.label.as_str()), Some("Late"));
        assert_eq!(
            r.lead_act,
            Some(Act::Do {
                tell: set(4, json!({"done": true})),
                said: "Done".into(),
                undo: Some(set(4, json!({"done": false}))),
            })
        );
        assert_eq!(r.menu.len(), 5);
        let r = row(&t, &CLOCK, false, true);
        assert_eq!(
            (r.detail.as_str(), r.lead_act, r.menu.len()),
            ("Yesterday", None, 0)
        );
    }
}
