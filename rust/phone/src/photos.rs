//! Every photo and video by day, newest first, as on the computer's Photos page (ADR-195).

use serde_json::Value;

use crate::client::{Client, Problem};
use crate::page::{Act, Block, Go, Picture};
use crate::screens::{chip, head, list, n, s};
use crate::text::encode;
use crate::when::{count, day_and_weekday, length};

/// How many at once.
const PER: usize = 60;

/// What there is to pick from, and the call's own words for each.
const ONLY: [(&str, &str); 5] = [
    ("", "All"),
    ("starred=1", "Favourites"),
    ("kind=video", "Videos"),
    ("kind=screenshot", "Screenshots"),
    ("archived=1", "Put away"),
];

/// The photos of `with` (`person=Sana`).
pub(crate) fn go(with: &str) -> Go {
    Go::Photos {
        with: with.into(),
        from: 0,
        day: String::new(),
    }
}

fn picture(p: &Value) -> Option<Picture> {
    let r = s(p, "r");
    if r.is_empty() {
        return None;
    }
    let detail = match (p["v"].as_f64(), p["s"].as_u64()) {
        (Some(secs), _) => length(secs),
        (None, Some(1)) => "♥".into(),
        _ => String::new(),
    };
    Some(Picture {
        // (`v`: another small copy once it's shown another way)
        path: format!("photosmall?ref={r}&side=320&v={}", encode(&stamp(p))),
        label: s(p, "n").into(),
        detail,
        act: Some(Act::Open(Go::Item {
            id: r.into(),
            name: s(p, "n").into(),
        })),
        button: None,
    })
}

fn stamp(p: &Value) -> String {
    p["z"]
        .as_str()
        .map_or_else(|| p["z"].to_string(), str::to_string)
}

/// `20240712153000` as the day it's in.
fn day(t: u64) -> (String, &'static str) {
    day_and_weekday(
        (t / 10_000_000_000) as i64,
        (t / 100_000_000 % 100) as i64,
        (t / 1_000_000 % 100) as i64,
    )
}

pub(crate) fn page(
    c: &Client<'_>,
    with: &str,
    from: usize,
    before: &str,
) -> Result<Vec<Block>, Problem> {
    let v = c.json(
        "GET",
        &format!("photos?{with}&offset={from}&limit={PER}"),
        None,
    )?;
    let all = list(&v, "items");
    let mut b = Vec::new();
    if from == 0 {
        if let Some(name) = with.strip_prefix("person=") {
            b.push(head(
                "Photos",
                &format!(
                    "{} of {}",
                    count(n(&v, "total"), "photo"),
                    crate::text::decode(name)
                ),
            ));
        } else {
            b.push(Block::Sections(
                ONLY.iter()
                    .map(|(w, label)| chip(label, None, *w == with, Act::Swap(go(w))))
                    .collect(),
            ));
            if with.is_empty()
                && let Ok(past) = c.json("GET", "photopast", None)
            {
                b.extend(memories(&past));
            }
        }
        if all.is_empty() {
            b.push(Block::Note(
                match with {
                    "" => "No photos yet. Add some under Capture, or let this device send its new ones by itself: More › Set up.",
                    "starred=1" => "No favourites yet.",
                    _ => "Nothing here.",
                }
                .into(),
            ));
        }
    }
    let mut last = before.to_string();
    let mut strip = Vec::new();
    for p in all {
        let (d, weekday) = day(n(p, "t"));
        if d != last {
            if !strip.is_empty() {
                b.push(Block::Pictures(std::mem::take(&mut strip)));
            }
            b.push(head(&d, weekday));
            last = d;
        }
        strip.extend(picture(p));
    }
    if !strip.is_empty() {
        b.push(Block::Pictures(strip));
    }
    if from + all.len() < usize::try_from(n(&v, "total")).unwrap_or(0) && !all.is_empty() {
        b.push(Block::More(Go::Photos {
            with: with.into(),
            from: from + all.len(),
            day: last,
        }));
    }
    Ok(b)
}

/// This day in other years: one photo of each.
fn memories(v: &Value) -> Vec<Block> {
    let all: Vec<Picture> = list(v, "years")
        .iter()
        .filter_map(|y| {
            let d = n(y, "day");
            Some(Picture {
                label: match n(y, "ago") {
                    1 => "A year ago".into(),
                    x => format!("{x} years ago"),
                },
                detail: count(n(y, "count"), "photo"),
                act: Some(Act::Open(go(&format!("from={d}&to={d}")))),
                ..picture(&y["cover"])?
            })
        })
        .take(6)
        .collect();
    if all.is_empty() {
        return Vec::new();
    }
    vec![head("On this day", ""), Block::Pictures(all)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use serde_json::json;

    #[test]
    fn photos_stand_under_their_days() {
        let h = fake(|c| {
            let p = c.url.rsplit_once("/phone/v1/").unwrap().1;
            if p == "photopast" {
                return say(
                    200,
                    &json!({"years": [{"ago": 2, "day": 20250104, "count": 3, "cover": {"r": "x7", "n": "c.jpg", "t": 20250104120000u64, "z": "1"}}]}),
                );
            }
            let from: usize = p
                .split("offset=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let all = [
                json!({"r": "x3", "n": "a.jpg", "t": 20270104101500u64, "z": "9", "s": 1}),
                json!({"r": "m4", "n": "b.mp4", "t": 20270104090000u64, "z": "9", "v": 65.0}),
                json!({"r": "x5", "n": "d.jpg", "t": 20261231235900u64, "z": "9"}),
                json!({"r": "x6", "n": "e.jpg", "t": 20261231000000u64, "z": "9"}),
            ];
            // (as if a page had three)
            let page: Vec<_> = all.iter().skip(from).take(3).cloned().collect();
            say(200, &json!({"total": all.len(), "items": page}))
        });
        let a = account();
        let c = Client::new(&h, &a, "t");
        let b = page(&c, "", 0, "").unwrap();
        let heads = |b: &[Block]| -> Vec<(String, String)> {
            b.iter()
                .filter_map(|b| match b {
                    Block::Head { title, detail, .. } => Some((title.clone(), detail.clone())),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            heads(&b),
            [
                ("On this day".into(), String::new()),
                ("4 January 2027".into(), "Monday".into()),
                ("31 December 2026".into(), "Thursday".into())
            ]
        );
        let pictures: Vec<&Picture> = b
            .iter()
            .filter_map(|b| match b {
                Block::Pictures(p) => Some(p),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(pictures[0].label, "2 years ago");
        assert_eq!(
            pictures[0].act,
            Some(Act::Open(go("from=20250104&to=20250104")))
        );
        assert_eq!(pictures[1].path, "photosmall?ref=x3&side=320&v=9");
        assert_eq!(
            (pictures[1].detail.as_str(), pictures[2].detail.as_str()),
            ("♥", "01:05")
        );
        // the day goes on where the page before ended
        let Some(Block::More(Go::Photos { from, day, .. })) = b.last() else {
            panic!("{b:?}")
        };
        assert_eq!((*from, day.as_str()), (3, "31 December 2026"));
        let more = page(&c, "", *from, day).unwrap();
        assert_eq!(heads(&more), []);
        assert_eq!(more.len(), 1);
    }
}
