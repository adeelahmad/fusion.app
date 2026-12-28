//! What you type with: words the archive suggests for the dictionary, and what was copied on the computer.

use serde_json::json;

use crate::client::{Client, Problem};
use crate::page::{Act, Block, Field, Go, Lead, Row, Tell};
use crate::screens::{Here, LOOK_ONLY, button, list, may_change, s};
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

/// A search among the clips.
impl Go {
    pub fn clips(words: &str) -> Go {
        Go::Clips {
            words: words.into(),
        }
    }
}
