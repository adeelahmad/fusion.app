//! What you type with: words the archive suggests for the dictionary, and what was copied on the computer.

use fusion_dictionary::writing::{Group, Template};
use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Block, Button, Field, Go, Lead, Row, State, Tell};
use crate::screens::{Here, LOOK_ONLY, button, head, list, may_change, s};
use crate::text::encode;

/// How many ideas, or clips, come at once.
const MOST: usize = 100;

pub(crate) fn ideas(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("ideas?limit={MOST}"), None)?;
    let change = may_change(here);
    let mut b = vec![Block::Note(
        if change {
            "Names from your recordings, words you corrected, and lines you use again and again. What you add is in the keyboard the next time it opens."
        } else {
            LOOK_ONLY
        }
        .into(),
    )];
    let all = list(&v, "items");
    if all.is_empty() {
        b.push(Block::Note(
            "No ideas right now. More come as Fusion takes in recordings, documents and email."
                .into(),
        ));
    }
    b.extend(all.iter().map(|i| {
        let (kind, text) = (s(i, "kind"), s(i, "text"));
        let tell =
            |path: &str| Tell::call("POST", path.into(), json!({"kind": kind, "text": text}));
        Block::Row(Row {
            lead: Lead::Icon(if kind == "word" {
                "character.book.closed"
            } else {
                "text.quote"
            }),
            title: text.into(),
            detail: s(i, "why").into(),
            buttons: if change {
                vec![
                    button(
                        "Add",
                        true,
                        Act::Do {
                            tell: tell("idea"),
                            said: "is in your dictionary".into(),
                            undo: None,
                        },
                    ),
                    button("Skip", false, Act::Tell(tell("skipidea"))),
                ]
            } else {
                Vec::new()
            },
            ..Row::default()
        })
    }));
    Ok(b)
}

pub(crate) fn clips(c: &Client<'_>, here: &Here<'_>, words: &str) -> Result<Vec<Block>, Problem> {
    if here.account.is_none_or(|a| !a.clips) {
        return Ok(vec![Block::Note("This device can't see what you copy. On your computer, turn on Clipboard history for it in Settings › iPhone and iPad.".into())]);
    }
    let all = c.clips(words, MOST)?;
    let mut b = vec![Block::Field {
        words: words.into(),
        hint: "Find something you copied".into(),
        of: Field::Clips,
    }];
    if all.is_empty() {
        b.push(Block::Note(if words.is_empty() {
            "Nothing copied yet. What you copy on your computer is listed here.".into()
        } else {
            "Nothing you copied has these words.".into()
        }));
    }
    b.extend(all.into_iter().filter(|x| !x.text.is_empty()).map(|x| {
        Block::Row(Row {
            lead: Lead::Icon("doc.on.clipboard"),
            title: x.text.chars().take(300).collect(),
            detail: if x.app_name.is_empty() {
                String::new()
            } else {
                format!("From {}", x.app_name)
            },
            act: Some(if x.cut {
                Act::CopyFrom(format!("clip?id={}", encode(&x.id)))
            } else {
                Act::Copy(x.text)
            }),
            ..Row::default()
        })
    }));
    Ok(b)
}

/// The pencil's tones and templates: which one a tap uses, which the menu lists, and the person's own.
pub(crate) fn writing(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let all = c.templates()?;
    let change = may_change(here);
    let mut b = vec![Block::Note(
        "On the Fusion keyboard, tap the pencil to use the one marked Tap. Touch and hold it to pick another. You see what the AI wrote before it goes in."
            .into(),
    )];
    if change {
        b.push(Block::Try(vec![crate::screens::chip(
            "+ New prompt",
            None,
            false,
            ask_for(
                "New prompt",
                "Such as: make it sound like me, short and warm, in Roman Punjabi",
                "",
                json!({}),
            ),
        )]));
    } else {
        b.push(Block::Note(LOOK_ONLY.into()));
    }
    for g in Group::ALL {
        let of: Vec<&Template> = all.items.iter().filter(|t| t.group == g).collect();
        if of.is_empty() {
            continue;
        }
        b.push(head(g.title(), ""));
        b.extend(of.into_iter().map(|t| {
            let tap = t.id == all.tap;
            let choices = if change { choices(t, tap) } else { Vec::new() };
            Block::Row(Row {
                lead: Lead::Icon(if tap { "pencil.circle.fill" } else { "pencil" }),
                title: t.name.clone(),
                detail: t.ask.clone(),
                state: (tap || t.hidden).then(|| State {
                    label: if tap { "Tap" } else { "Hidden" }.into(),
                    good: tap,
                }),
                act: (!choices.is_empty()).then(|| Act::Menu {
                    title: t.name.clone(),
                    choices,
                }),
                ..Row::default()
            })
        }));
    }
    Ok(b)
}

fn choices(t: &Template, tap: bool) -> Vec<Button> {
    let at = format!("template?id={}", encode(&t.id));
    let set =
        |label: &str, v: Value| button(label, false, Act::Tell(Tell::call("PATCH", at.clone(), v)));
    let mut out = Vec::new();
    if !tap {
        out.push(set("Use it for a tap", json!({"tap": true})));
        out.push(if t.hidden {
            set("Show it in the menu", json!({"hidden": false}))
        } else {
            set("Hide it from the menu", json!({"hidden": true}))
        });
    }
    if t.group == Group::Yours {
        out.push(button(
            "Change the prompt",
            false,
            ask_for("Prompt", "", &t.ask, json!({"id": t.id, "name": t.name})),
        ));
        out.push(button(
            "Rename",
            false,
            Act::Write {
                title: "Name".into(),
                hint: String::new(),
                text: t.name.clone(),
                long: false,
                tell: Tell::call("POST", "template".into(), json!({"id": t.id, "ask": t.ask})),
                into: "name".into(),
            },
        ));
        out.push(button(
            "Delete",
            false,
            Act::Sure {
                title: format!("Delete {}?", t.name),
                detail: "It goes from the keyboard's menu too.".into(),
                button: "Delete".into(),
                tell: Tell::call("DELETE", at.clone(), Value::Null),
            },
        ));
    }
    out
}

/// Ask for a prompt. `of`: the one it changes; a new one is named by its first words.
fn ask_for(title: &str, hint: &str, text: &str, of: Value) -> Act {
    Act::Write {
        title: title.into(),
        hint: hint.into(),
        text: text.into(),
        long: true,
        tell: Tell::call("POST", "template".into(), of),
        into: "ask".into(),
    }
}

/// A search among the clips.
impl Go {
    pub fn clips(words: &str) -> Go {
        Go::Clips {
            words: words.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use crate::when::Clock;
    use fusion_dictionary::writing::Writing;

    #[test]
    fn templates_can_be_chosen_hidden_and_your_own_changed() {
        let mut w = Writing::default();
        w.keep("m1", "For Mum", "In Roman Punjabi").unwrap();
        w.show("formal", false);
        let shown = json!(w.shown());
        let http = fake(move |c| {
            assert!(c.url.ends_with("/writing"), "{}", c.url);
            say(200, &shown)
        });
        let mut a = account();
        a.change = true;
        let c = Client::new(&http, &a, "t");
        let here = Here {
            account: Some(&a),
            clock: Clock {
                now: 0,
                offset: |_| 0,
            },
            waiting: &[],
            offline: &[],
        };
        let b = writing(&c, &here).unwrap();
        let row = |name: &str| {
            b.iter()
                .find_map(|b| match b {
                    Block::Row(r) if r.title == name => Some(r.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(row("Correct it").state.unwrap().label, "Tap");
        assert_eq!(
            row("Correct it").act,
            None,
            "always on the menu, and not yours"
        );
        let labels = |name: &str| match row(name).act {
            Some(Act::Menu { choices, .. }) => {
                choices.into_iter().map(|c| c.label).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        };
        assert_eq!(labels("For Mum").len(), 5);
        let formal = b
            .iter()
            .filter(|b| matches!(b, Block::Row(r) if r.state.as_ref().is_some_and(|s| s.label == "Hidden")))
            .count();
        assert_eq!(formal, 1);
        let looks = crate::client::Account {
            change: false,
            ..a.clone()
        };
        let here = Here {
            account: Some(&looks),
            ..here
        };
        assert!(
            writing(&c, &here)
                .unwrap()
                .iter()
                .all(|b| !matches!(b, Block::Row(r) if r.act.is_some()))
        );
    }
}
