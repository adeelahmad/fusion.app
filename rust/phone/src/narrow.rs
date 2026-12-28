//! What a list of files can be told: how it's sorted, what it's narrowed to, and one thing to do with several of them.
//! The tools are the search's own (`GET /api/search/language`), so a new one shows here by itself.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Among, Button, Chip, Go, Tell};
use crate::screens::{button, chip, list, s};
use crate::text::{decode, encode};
use crate::when::count;

/// Tools for which there's a tab, or that say nothing about a list with no words.
const LEFT_OUT: [&str; 1] = ["type"];

/// A part of a search's query.
pub(crate) fn value(with: &str, k: &str) -> Option<String> {
    with.split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(name, v)| *name == k && !v.is_empty())
        .map(|(_, v)| decode(v))
}

/// The query with these parts instead; None: without it.
fn put(with: &str, parts: &[(&str, Option<&str>)]) -> String {
    with.split('&')
        .filter(|p| {
            let name = p.split('=').next().unwrap_or_default();
            !name.is_empty() && !parts.iter().any(|(k, _)| *k == name)
        })
        .map(str::to_string)
        .chain(
            parts
                .iter()
                .filter_map(|(k, v)| v.map(|v| format!("{k}={}", encode(v)))),
        )
        .collect::<Vec<_>>()
        .join("&")
}

impl Go {
    /// How a list is sorted and narrowed.
    pub fn with(&self) -> &str {
        match self {
            Go::Results { with, .. } | Go::Library { with, .. } => with,
            _ => "",
        }
    }

    /// The list from its start, with these parts of the search's query instead.
    pub fn narrowed(&self, parts: &[(&str, Option<&str>)]) -> Go {
        let mut go = self.clone();
        if let Go::Library { day, .. } = &mut go {
            day.clear();
        }
        if let Go::Results { with, page, .. } | Go::Library { with, page, .. } = &mut go {
            (*with, *page) = (put(with, parts), 1);
        }
        go
    }
}

/// The files, and with them, for a list's first page, the search's tools.
pub(crate) fn ask(c: &Client<'_>, files: String, first: bool) -> Result<(Value, Value), Problem> {
    if !first {
        return Ok((c.json("GET", &files, None)?, Value::Null));
    }
    let mut got = c.each(&[files, "tools".into()]).into_iter();
    let v = got.next().unwrap_or(Err(Problem::Unreachable))?;
    // (an older Fusion has none to give)
    Ok((v, got.next().and_then(Result::ok).unwrap_or_default()))
}

/// What a tool's choice sets.
fn sets<'a>(tool: &'a Value, choice: &'a Value) -> Vec<(&'a str, Option<&'a str>)> {
    let of = |v: &'a str| Some(v).filter(|v| !v.is_empty());
    if list(tool, "choices").iter().any(|c| c["set"].is_object()) {
        ["min", "max"].map(|k| (k, of(s(&choice["set"], k)))).into()
    } else {
        vec![(s(tool, "param"), of(s(choice, "id")))]
    }
}

/// One of the search's tools, as a list has it now.
struct Tool<'a> {
    label: &'a str,
    /// What's picked, in words.
    now: Option<String>,
    act: Act,
}

fn tool<'a>(t: &'a Value, go: &Go) -> Tool<'a> {
    let (label, param, with) = (s(t, "label"), s(t, "param"), go.with());
    // (a library has no best match: it's newest first)
    let library = matches!(go, Go::Library { .. }) && param == "sort";
    if let Some(word) = t["complete"].as_str() {
        let now = value(with, param);
        let pick = Act::Narrow {
            title: label.into(),
            among: Among::Search(word.into()),
            go: go.clone(),
            into: param.into(),
        };
        let act = match &now {
            None => pick,
            Some(_) => Act::Menu {
                title: label.into(),
                choices: vec![
                    button("Another one", false, pick),
                    button("Any", false, Act::Swap(go.narrowed(&[(param, None)]))),
                ],
            },
        };
        return Tool { label, now, act };
    }
    let choices: Vec<&Value> = list(t, "choices")
        .iter()
        // (dates of one's own are typed: `after:2026-05-01`)
        .filter(|c| !c["params"].is_array() && !(library && s(c, "id").is_empty()))
        .collect();
    let on = |c: &Value| {
        sets(t, c)
            .iter()
            .all(|(k, v)| value(with, k).as_deref() == *v)
    };
    let now = choices
        .iter()
        .find(|c| !s(c, "id").is_empty() && on(c))
        .map(|c| s(c, "label").to_string());
    let all: Vec<Button> = choices
        .iter()
        .map(|c| {
            let plain = library && s(c, "id") == "newest";
            let parts = if plain {
                vec![(param, None)]
            } else {
                sets(t, c)
            };
            button(s(c, "label"), false, Act::Swap(go.narrowed(&parts)))
        })
        .collect();
    Tool {
        label,
        now,
        act: Act::Menu {
            title: label.into(),
            choices: all,
        },
    }
}

/// Over a list: a way to sort and narrow it, what it's narrowed to, and choosing several files.
pub(crate) fn chips(tools: &Value, go: &Go, change: bool) -> Vec<Chip> {
    let all: Vec<Tool<'_>> = list(tools, "tools")
        .iter()
        .filter(|t| !LEFT_OUT.contains(&s(t, "param")))
        .filter(|t| !(s(t, "param") == "exact" && matches!(go, Go::Library { .. })))
        .map(|t| tool(t, go))
        .collect();
    let mut b = Vec::new();
    if !all.is_empty() {
        let choices = all
            .iter()
            .map(|t| {
                let label = match &t.now {
                    Some(now) => format!("{}: {now}", t.label),
                    None => t.label.into(),
                };
                button(&label, false, t.act.clone())
            })
            .collect();
        b.push(chip(
            "Sort and filter",
            None,
            false,
            Act::Menu {
                title: "Sort and filter".into(),
                choices,
            },
        ));
    }
    b.extend(
        all.into_iter()
            .filter_map(|t| Some(chip(&t.now?, None, true, t.act))),
    );
    if change {
        b.push(chip("Choose files", None, false, Act::Choose));
    }
    b
}

/// What can be done with several files at once.
pub fn several(ids: &[String]) -> Act {
    let pick = |title: &str, among, new, make, tell, into: &str| {
        button(
            title,
            false,
            Act::Pick {
                title: title.into(),
                among,
                new,
                make,
                tell,
                into: into.into(),
            },
        )
    };
    Act::Menu {
        title: count(ids.len() as u64, "file"),
        choices: vec![
            pick(
                "Add to a collection",
                Among::Collections,
                true,
                Some(Tell::call("POST", "collections".into(), json!({}))),
                Tell::call(
                    "POST",
                    "collect".into(),
                    json!({"resources": ids, "action": "add"}),
                ),
                "collection",
            ),
            pick(
                "Add a tag",
                Among::Tags,
                true,
                None,
                Tell::All(
                    ids.iter()
                        .map(|id| Tell::call("POST", format!("tag?id={}", encode(id)), json!({})))
                        .collect(),
                ),
                "add[]",
            ),
            pick(
                "Put in a home",
                Among::Homes,
                false,
                None,
                Tell::call("PUT", "home".into(), json!({"targets": ids})),
                "home_id",
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Value {
        json!({"tools": [
            {"param": "sort", "label": "Sort by", "choices": [
                {"id": "", "label": "Best match"}, {"id": "newest", "label": "Newest"}, {"id": "oldest", "label": "Oldest"}]},
            {"param": "when", "label": "Time", "choices": [
                {"id": "", "label": "Any time"}, {"id": "custom", "label": "Custom range", "params": ["from", "to"]}]},
            {"param": "type", "label": "Kind", "choices": []},
            {"param": "person", "label": "Person", "complete": "person:"},
            {"param": "length", "label": "Length", "choices": [
                {"id": "", "label": "Any length"}, {"id": "medium", "label": "4 to 20 minutes", "set": {"min": "4", "max": "20"}},
                {"id": "long", "label": "Over 20 minutes", "set": {"min": "20"}}]},
        ]})
    }

    fn menu(a: &Act) -> Vec<(&str, &Act)> {
        match a {
            Act::Menu { choices, .. } => {
                choices.iter().map(|b| (b.label.as_str(), &b.act)).collect()
            }
            _ => Vec::new(),
        }
    }

    #[test]
    fn a_list_is_sorted_and_narrowed_and_says_how() {
        let (tools, go) = (tools(), Go::library("all"));
        let b = chips(&tools, &go, false);
        assert_eq!(b.len(), 1);
        let all = menu(&b[0].act);
        assert_eq!(
            all.iter().map(|x| x.0).collect::<Vec<_>>(),
            ["Sort by", "Time", "Person", "Length"]
        );
        // (no best match in a library, and newest is how it is)
        let sort = menu(all[0].1);
        assert_eq!(sort[0], ("Newest", &Act::Swap(go.clone())));
        let Act::Swap(oldest) = sort[1].1 else {
            panic!("{sort:?}")
        };
        assert_eq!(oldest.with(), "sort=oldest");
        let long = menu(all[3].1)[2].1.clone();
        assert!(matches!(&long, Act::Swap(g) if g.with() == "min=20"));

        let both = oldest.narrowed(&[
            ("person", Some("Sana Khan")),
            ("min", Some("4")),
            ("max", Some("20")),
        ]);
        assert_eq!(both.with(), "sort=oldest&person=Sana%20Khan&min=4&max=20");
        let b = chips(&tools, &both, true);
        assert_eq!(
            b.iter()
                .map(|c| (c.label.as_str(), c.on))
                .collect::<Vec<_>>(),
            [
                ("Sort and filter", false),
                ("Oldest", true),
                ("Sana Khan", true),
                ("4 to 20 minutes", true),
                ("Choose files", false)
            ]
        );
        assert_eq!(
            menu(&b[2].act)[1].1,
            &Act::Swap(both.narrowed(&[("person", None)]))
        );
        assert_eq!(
            both.narrowed(&[("person", None)]).with(),
            "sort=oldest&min=4&max=20"
        );
    }

    #[test]
    fn a_tag_goes_on_each_of_several() {
        let act = several(&["m1".into(), "x2".into()]);
        let Act::Pick { tell, into, .. } = menu(&act)[1].1 else {
            panic!("{act:?}")
        };
        let Tell::All(all) = tell.with(into, "tea") else {
            panic!("{tell:?}")
        };
        assert_eq!(
            all[1],
            Tell::call("POST", "tag?id=x2".into(), json!({"add": ["tea"]}))
        );
        assert_eq!(all.len(), 2);
    }
}
