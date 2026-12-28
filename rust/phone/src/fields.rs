//! The fields somebody gave their recordings, people, collections and names (Settings › Fields), and what each says about
//! one of them: seen and changed here the way its type needs.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Among, Block, Go, Row, Tell};
use crate::recording::write;
use crate::screens::{Here, button, head, list, may_change, s};
use crate::text::encode;

/// They come after the rest of a page.
pub(crate) fn later(target: String) -> Block {
    Block::Later {
        go: Go::Fields { target },
        meanwhile: String::new(),
    }
}

/// What it says, in words.
fn said(f: &Value) -> String {
    let refs = list(f, "refs");
    if !refs.is_empty() {
        return refs
            .iter()
            .map(|r| s(r, "name"))
            .collect::<Vec<_>>()
            .join(", ");
    }
    match &f["value"] {
        Value::Null => String::new(),
        Value::Bool(yes) => if *yes { "Yes" } else { "No" }.into(),
        Value::String(t) => t.clone(),
        Value::Array(all) => all
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
            .collect::<Vec<_>>()
            .join(", "),
        v => v.to_string(),
    }
}

pub(crate) fn shown(c: &Client<'_>, here: &Here<'_>, target: &str) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("fields?target={}", encode(target)), None)?;
    let all = list(&v, "fields");
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let mut b = vec![head("Your fields", "")];
    b.extend(
        all.iter()
            .map(|f| Block::Row(one(f, target, may_change(here)))),
    );
    Ok(b)
}

fn one(f: &Value, target: &str, change: bool) -> Row {
    let (name, label, now) = (s(f, "name"), s(f, "label"), said(f));
    let lent = f["inherited"] == true;
    let mut row = Row {
        title: label.into(),
        detail: match (now.is_empty(), lent) {
            (true, _) => "Not set".into(),
            (false, true) => format!("{now} (from its collection)"),
            _ => now.clone(),
        },
        ..Row::default()
    };
    if !change {
        return row;
    }
    let into = format!("changes/{name}");
    let tell = || Tell::call("PUT", "fields".into(), json!({"target": target}));
    let set = |v: Value| Act::Tell(tell().with(&into, v));
    let own = if lent { "" } else { now.as_str() };
    let hint = match s(f, "help") {
        "" => label,
        h => h,
    };
    let kind = s(f, "type");
    row.act = match kind {
        "boolean" => Some(Act::Menu {
            title: label.into(),
            choices: vec![
                button("Yes", false, set(true.into())),
                button("No", false, set(false.into())),
            ],
        }),
        "choice" | "multichoice" => {
            let on: Vec<&str> = list(f, "value").iter().filter_map(Value::as_str).collect();
            let choices: Vec<&str> = list(&f["options"], "choices")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            (!choices.is_empty()).then(|| Act::Menu {
                title: label.into(),
                choices: choices
                    .iter()
                    .map(|c| {
                        if kind == "choice" {
                            return button(c, false, set((*c).into()));
                        }
                        // (a tap puts it in or takes it out, and the rest stays)
                        let has = on.contains(c);
                        let next: Vec<&str> = choices
                            .iter()
                            .filter(|x| on.contains(x) != (*x == c))
                            .copied()
                            .collect();
                        let label = if has {
                            format!("Take out {c}")
                        } else {
                            (*c).into()
                        };
                        button(&label, false, set(json!(next)))
                    })
                    .collect(),
            })
        }
        "person" => Some(Act::Pick {
            title: label.into(),
            among: Among::People,
            new: true,
            make: None,
            tell: tell(),
            into: into.clone(),
        }),
        // (links to several kinds of things, and JSON, are put together on a computer)
        "ref" | "json" => None,
        _ => Some(write(
            label,
            match kind {
                "date" => "2026-12-31",
                "tags" => "Words, separated by commas",
                _ => hint,
            },
            own,
            kind == "longtext",
            tell(),
            &into,
        )),
    };
    if !own.is_empty() {
        row.menu = vec![button("Clear", false, set(Value::Null))];
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_is_changed_the_way_its_type_needs() {
        let f = |kind: &str, value: Value, options: Value| {
            one(
                &json!({"name": "place", "label": "Place", "type": kind, "value": value, "options": options}),
                "m1",
                true,
            )
        };
        let change = |v: Value| {
            Act::Tell(Tell::call(
                "PUT",
                "fields".into(),
                json!({"target": "m1", "changes": {"place": v}}),
            ))
        };
        let r = f("text", json!("Lahore"), json!({}));
        assert_eq!(r.detail, "Lahore");
        assert_eq!(r.menu[0].act, change(Value::Null));
        let Some(Act::Write {
            tell, into, text, ..
        }) = &r.act
        else {
            panic!("{r:?}")
        };
        assert_eq!(text, "Lahore");
        assert_eq!(
            Act::Tell(tell.with(into, "Karachi")),
            change(json!("Karachi"))
        );

        let r = f(
            "multichoice",
            json!(["a", "c"]),
            json!({"choices": ["a", "b", "c"]}),
        );
        let Some(Act::Menu { choices, .. }) = &r.act else {
            panic!("{r:?}")
        };
        assert_eq!(choices[0].label, "Take out a");
        assert_eq!(choices[0].act, change(json!(["c"])));
        assert_eq!(choices[1].act, change(json!(["a", "b", "c"])));

        let r = f("boolean", Value::Null, json!({}));
        assert_eq!((r.detail.as_str(), r.menu.len()), ("Not set", 0));
        assert!(
            one(&json!({"label": "Place", "type": "text"}), "m1", false)
                .act
                .is_none()
        );
    }
}
