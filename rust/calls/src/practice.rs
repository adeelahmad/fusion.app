//! What Ask's own model practises on: requests made from the ways of asking in `practice.txt` and the actions' own
//! phrases, with invented names, places and dates put in. The same seed gives the same requests. Nothing comes from
//! anybody's archive or chats, and no other model writes them.

use std::path::Path;

use fusion_actions::{Action, action};
use fusion_ask::calls;
use serde_json::{Map, Value, json};

const FILE: &str = include_str!("../practice.txt");

/// A request, the day it's asked on and the calls it comes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub asked: String,
    pub days: String,
    pub calls: Vec<(String, Value)>,
}

/// Numbers that look random and are the same each time (SplitMix64).
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 0 to `n` - 1.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn one<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

/// The names and things requests are about, one list a line: `slot: one | two`.
const WORDS: &str = "\
person: Emma | Lucas | Nina | Tom | Clara | Hugo | Rosa | Felix | Greta | Simon | Julia | Marcus | Paula | Leo | Ingrid | Dennis | Sofia | Peter Novak | Alice Grant | Mum | Dad | Grandpa Joe | Dr Weber | Kate Miller | Ben | Yusuf | Mei | Carlos | Anna Berg | Theo
col: Holidays | Interviews 2025 | Family | Podcast ideas | Board meetings | Garden | Lectures | Choir | Kitchen | Music lessons | Recipes | Client calls | Book club | Old tapes | Road trip | Research | Baby videos | Launch notes | Standups | House hunt | Reading list | Allotment | The band | Physics 101
tag: work | urgent | family | taxes | to check | funny | school | health | private | idea | draft | invoice | 2025 | travel | important | recipe | done | house | contract | follow up
flow: pictures | email | summaries | documents | transcription | faces | bank statements | meeting notes | subtitles | newsletters | voice memos | web pages
ds: support questions | recipes | bird names | customer calls | garden tips | legal terms | travel stories | exam questions | product reviews | bedtime stories
do: send the contract | book the dentist | water the plants | call the bank | return the ladder | buy milk | fix the gate | pay the electrician | email the photos | pick up the parcel | clean the garage | write the report | order the cake | renew the insurance | bring the drill back | check the tyres | sign the form | book the train | paint the fence | feed the cat | look at the budget | print the tickets
fact: she is allergic to nuts | he prefers mornings | she just moved to Bristol | he is learning the cello | they are getting married in May | she hates phone calls | he starts a new job in June | she takes her tea black
note: check the numbers at the end | good quote about patience | ask for the slides | the sound is bad in the middle | send this to the lawyer | the second half is private | follow up next month | he got the date wrong | useful for the talk | start listening at the chorus
words: the meeting is on Tuesday | we will be there at six | thank you for the lovely dinner | the red boat came first | please bring your own cup | I never said it was easy | the train leaves from platform two | good night and sleep well
thing: solar panels | the school trip | the lease | electric bikes | the wedding | tax returns | the new roof | piano lessons | the budget | kitchen tiles | grandmother's stories | the leak in the cellar | climbing | the merger | hay fever
sight: a dog on a beach | snow on a mountain | people dancing | a blue door | a birthday cake with candles | a cat asleep on a chair | boats in a harbour | children playing football | a sunset over the city | a yellow car | flowers in a vase | someone playing the guitar | a bridge in the fog | an old man reading
sound: laughter | rain on a roof | a dog barking | applause | a piano | a baby crying | sirens | birds singing | a door slamming | waves
web: opening hours of the city library | how to prune roses | the weather in Oslo | train strikes this week | the best rye bread recipe | who won the match last night | cheap flights to Porto | how to descale a kettle
topic: gardening | the move | solar panels | our trip to Norway | bread baking | the budget | sailing | the school | chess openings | the new office | bee keeping | grandma's life | home repairs | the choir tour | learning Spanish
word: Aldermoor | Kierkegaard | sourdough | Fjellstrand | Brightwater | Zettelkasten | Quintrell | espalier | Wexcombe | Marisol | Nørrebro | kombucha | Tillingham | Oakhurst
short: omw | adr | sig | ty | brt | eod | hbd | asap
long: on my way | 12 Mill Lane, Westbury | kind regards, Alex | thank you very much | be right there | end of day | happy birthday to you | as soon as possible
url: https://example.com/article | https://example.org/news/bees | https://example.net/feed | https://blog.example.com/post/42 | https://example.com/podcast.rss | https://example.org/papers/tides.pdf
folder: /Users/me/Recordings | /Users/me/Voice Memos | /Users/me/Documents/Scans | ~/Downloads | /home/me/audio | /Volumes/Archive/Tapes | ~/Music/Demos | /Users/me/Desktop/Interviews
path: /Users/me/Desktop/letter.pdf | ~/Downloads/talk.mp3 | /home/me/notes/plan.docx | /Users/me/Movies/party.mov | ~/scan-004.png
title: Budget meeting | First rehearsal | Talk with the architect | Grandma's story | Interview, part two | The big storm | Lesson 4 | Planning day
kin: brother | sister | mother | father | son | daughter | cousin | wife | husband | uncle | aunt | grandmother | friend | boss | neighbour
proj: Kitchen renovation | New website | Spring cleaning | Book | Move to Leeds | Marathon | Garden shed | Family history | Exam prep | Band tour | Tax 2026 | Wedding
space: Work | Home | Personal | School | Club
lang: French | Spanish | Italian | Dutch | Portuguese | Polish | Japanese | Turkish | English | Swedish
media: video | picture | document
level: private | shareable | public
style: letter | post | bulletin | summary";

/// Days since 1970-01-01 as year, month, day.
fn date(days: i64) -> (i64, usize, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        yoe + era * 400 + i64::from(month <= 2),
        month as usize,
        doy - (153 * mp + 2) / 5 + 1,
    )
}

fn iso(days: i64) -> String {
    let (y, m, d) = date(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// (1970-01-01 was a Thursday)
fn weekday(days: i64) -> &'static str {
    [
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
    ][days.rem_euclid(7) as usize]
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Today and the six days ahead, as the app says them.
fn days(today: i64) -> String {
    let day = |n: i64| format!("{} {}", weekday(today + n), iso(today + n));
    let ahead: Vec<String> = (1..7).map(day).collect();
    format!("Today is {}. Then: {}.", day(0), ahead.join(", "))
}

/// A slot filled: the words said, and what they come to.
type Filled = (String, Value);

fn fill(slot: &str, today: i64, dice: &mut Dice) -> Filled {
    let same = |t: &str| (t.to_string(), json!(t));
    let number = |dice: &mut Dice| dice.below(199) + 1;
    let kind = slot.trim_end_matches(|c: char| c.is_ascii_digit());
    match kind {
        "rec" => {
            let n = number(dice);
            (format!("recording {n}"), json!(n))
        }
        "recs" => {
            let mut n: Vec<usize> = (0..dice.below(3) + 1).map(|_| number(dice)).collect();
            n.sort_unstable();
            n.dedup();
            let said = match &n[..] {
                [a] => format!("recording {a}"),
                [a, b] => format!("recordings {a} and {b}"),
                [a, b, ..] => format!("recordings {a}, {b} and {}", n[n.len() - 1]),
                [] => String::new(),
            };
            (said, json!(n))
        }
        "vid" => {
            let n = number(dice);
            (format!("video {n}"), json!(n))
        }
        "file" => {
            let id = format!("x{}", number(dice));
            let said = if dice.below(4) == 0 {
                format!("file {id}")
            } else {
                id.clone()
            };
            (said, json!(id))
        }
        "any" => fill(if dice.below(3) == 0 { "file" } else { "rec" }, today, dice),
        "small" => {
            let n = dice.below(8) + 2;
            let said = match n {
                2 => "two".to_string(),
                3 => "three".into(),
                n => n.to_string(),
            };
            (said, json!(n))
        }
        "line" => {
            let n = dice.below(60) + 1;
            (n.to_string(), json!(n))
        }
        "mb" => {
            let n = (dice.below(14) + 2) * 1000;
            (n.to_string(), json!(n))
        }
        "form" => {
            let (said, is) = *dice.one(&[
                ("srt", "srt"),
                ("vtt", "vtt"),
                ("plain text", "txt"),
                ("markdown", "md"),
                ("subtitles", "srt"),
                ("txt", "txt"),
            ]);
            (said.into(), json!(is))
        }
        "due" => {
            let n = dice.below(7) as i64;
            let day = weekday(today + n);
            let said = match n {
                0 => "today".to_string(),
                1 => "tomorrow".into(),
                _ if dice.below(2) == 0 => format!("by {day}"),
                _ => format!("on {day}"),
            };
            (said, json!(iso(today + n)))
        }
        "date" => {
            let at = today - 1 - dice.below(900) as i64;
            let (y, m, d) = date(at);
            let month = MONTHS[m - 1];
            let said = if dice.below(2) == 0 {
                format!("{d} {month} {y}")
            } else {
                format!("{month} {d}, {y}")
            };
            (said, json!(iso(at)))
        }
        _ => {
            let of: Vec<&str> = WORDS
                .lines()
                .find_map(|l| l.split_once(": ").filter(|(k, _)| *k == kind))
                .map(|(_, v)| v.split(" | ").collect())
                .unwrap_or_default();
            if of.is_empty() {
                same(slot)
            } else {
                same(dice.one(&of))
            }
        }
    }
}

fn slots(text: &str) -> Vec<&str> {
    text.split('{')
        .skip(1)
        .filter_map(|p| p.split_once('}').map(|(s, _)| s))
        .filter(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
        .collect()
}

/// The parts of a call with its slots filled.
fn put(parts: &Value, part: &str, with: &[(&str, Filled)]) -> Value {
    match parts {
        Value::String(t) => {
            if let Some((_, (_, v))) = with.iter().find(|(s, _)| *t == format!("{{{s}}}")) {
                // (where any file will do, m12 is a recording)
                return match v.as_u64() {
                    Some(n) if ["target", "files", "file"].contains(&part) => {
                        json!(format!("m{n}"))
                    }
                    _ => v.clone(),
                };
            }
            let mut out = t.clone();
            for (s, (said, _)) in with {
                out = out.replace(&format!("{{{s}}}"), said);
            }
            json!(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|v| put(v, part, with)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), put(v, k, with)))
                .collect::<Map<_, _>>(),
        ),
        v => v.clone(),
    }
}

/// A line of practice.txt: the calls, and the ways to ask for them.
struct Line {
    calls: Vec<(String, Value)>,
    ways: Vec<&'static str>,
}

fn lines() -> Vec<Line> {
    FILE.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut of = l.split(" | ");
            let calls = of.next()?;
            let calls = if calls.trim() == "-" {
                Vec::new()
            } else {
                calls
                    .split(" ; ")
                    .map(|c| {
                        let (name, parts) = c.trim().split_once(' ')?;
                        Some((name.to_string(), serde_json::from_str(parts).ok()?))
                    })
                    .collect::<Option<Vec<_>>>()?
            };
            Some(Line {
                calls,
                ways: of.map(str::trim).collect(),
            })
        })
        .collect()
}

fn filled(line: &Line, way: &str, today: i64, dice: &mut Dice) -> Request {
    let mut with: Vec<(&str, Filled)> = Vec::new();
    for s in slots(way) {
        if with.iter().any(|(k, _)| *k == s) {
            continue;
        }
        let mut f = fill(s, today, dice);
        // (two people are two different people)
        for _ in 0..20 {
            if with.iter().all(|(_, (said, _))| *said != f.0) {
                break;
            }
            f = fill(s, today, dice);
        }
        with.push((s, f));
    }
    // (what a snippet types goes with its letters)
    if let (Some(a), Some(b)) = (
        with.iter().position(|w| w.0 == "short"),
        with.iter().position(|w| w.0 == "long"),
    ) {
        let of = |k: &str| -> Vec<&str> {
            WORDS
                .lines()
                .find_map(|l| l.split_once(": ").filter(|(s, _)| *s == k))
                .map(|(_, v)| v.split(" | ").collect())
                .unwrap_or_default()
        };
        let (short, long) = (of("short"), of("long"));
        let i = dice.below(short.len().min(long.len()));
        with[a].1 = (short[i].into(), json!(short[i]));
        with[b].1 = (long[i].into(), json!(long[i]));
    }
    let mut asked = way.to_string();
    for (s, (said, _)) in &with {
        asked = asked.replace(&format!("{{{s}}}"), said);
    }
    Request {
        asked,
        days: days(today),
        calls: line
            .calls
            .iter()
            .map(|(n, p)| (n.clone(), put(p, "", &with)))
            .collect(),
    }
}

/// Whether it tells Fusion to do something, so that "can you" and "then" go before it.
fn orders(asked: &str) -> bool {
    const VERBS: &str = " add archive back blur bring call cap change check clear complete convert correct create cut delete disable dismiss do download draw empty enable export file find finish follow free freeze generate get give go google group import keep label leave let list look make mark merge move open pause pick put read record redo remind remove rename retry run save scan search set show sort split star start stop subscribe summarise switch tag take test throw tick transcribe translate turn undo untag use watch write ";
    let first = asked.split_whitespace().next().unwrap_or_default();
    VERBS.contains(&format!(" {} ", first.to_lowercase()))
}

/// Said a little differently: politely, without capitals, with or without its full stop.
fn varied(asked: &str, dice: &mut Dice) -> String {
    let mut out = asked.to_string();
    if orders(&out) {
        match dice.below(12) {
            0 => out = format!("please {out}"),
            1 => out = format!("can you {out}"),
            2 => out = format!("could you {out}"),
            3 => out = format!("{out} please"),
            4 => out = format!("I want you to {out}"),
            _ => {}
        }
    } else if dice.below(12) == 0 {
        out = format!("hey, {out}");
    }
    if dice.below(5) == 0
        && let Some(c) = out.chars().next()
    {
        out = c.to_uppercase().collect::<String>() + &out[c.len_utf8()..];
        if !out.ends_with(['.', '?', '!']) {
            out.push('.');
        }
    }
    out
}

/// The actions' own phrases that ask for exactly what they say, for actions practice.txt has no line for.
fn own_phrases(lines: &[Line]) -> Vec<(&'static Action, &'static str)> {
    let have: Vec<&str> = lines
        .iter()
        .flat_map(|l| l.calls.iter().map(|c| c.0.as_str()))
        .collect();
    fusion_actions::all()
        .filter(|a| !have.contains(&a.name))
        .flat_map(|a| a.say.split('|').map(move |p| (a, p.trim())))
        // (with a name or a number in it, a phrase has parts to write down)
        .filter(|(_, p)| {
            !p.is_empty()
                && !p.chars().any(|c| c.is_ascii_digit())
                && !p.split(' ').skip(1).any(|w| {
                    w.starts_with(char::is_uppercase)
                        && ![
                            "I", "I'm", "I've", "AI", "Fusion", "Apple", "CPU", "GPU", "OK", "RAM",
                        ]
                        .contains(&w)
                })
        })
        .collect()
}

/// About `most` requests, the same for the same seed, in no order.
pub fn requests(seed: u64, most: usize) -> Vec<Request> {
    let mut dice = Dice::new(seed);
    let lines = lines();
    // (a day between 2026 and 2028)
    let day = |dice: &mut Dice| 20_454 + dice.below(1000) as i64;
    let mut out: Vec<Request> = own_phrases(&lines)
        .into_iter()
        .map(|(a, p)| Request {
            asked: varied(p, &mut dice),
            days: days(day(&mut dice)),
            calls: vec![(a.name.to_string(), json!({}))],
        })
        .collect();
    let add = |out: &mut Vec<Request>, r: Request| {
        if !out.iter().any(|o| o.asked == r.asked) {
            out.push(r);
        }
    };
    let mut round = 0;
    while out.len() < most && round < 40 {
        for line in &lines {
            // (questions are asked a lot: as many ways of them as of ten actions)
            let times = if line.calls.is_empty() { 8 } else { 1 };
            for i in 0..times {
                let way = line.ways[(round * times + i) % line.ways.len()];
                let mut r = filled(line, way, day(&mut dice), &mut dice);
                r.asked = varied(&r.asked, &mut dice);
                add(&mut out, r);
            }
        }
        // several things at once: two (or three) that have nothing to do with each other
        let single: Vec<&Line> = lines
            .iter()
            .filter(|l| l.calls.len() == 1 && !lacks(&l.calls[0]))
            .collect();
        for _ in 0..lines.len() / 5 {
            let today = day(&mut dice);
            let n = if dice.below(4) == 0 { 3 } else { 2 };
            let mut some: Vec<Request> = Vec::new();
            for _ in 0..30 {
                if some.len() == n {
                    break;
                }
                let line = *dice.one(&single);
                let way = *dice.one(&line.ways);
                let r = filled(line, way, today, &mut dice);
                if orders(&r.asked)
                    && !r.asked.contains([':', ';'])
                    && some.iter().all(|s| s.calls != r.calls)
                {
                    some.push(r);
                }
            }
            if some.len() < 2 {
                continue;
            }
            let mut asked = some[0].asked.clone();
            for s in &some[1..] {
                asked.push_str(dice.one(&[
                    " and ",
                    ", then ",
                    " and then ",
                    ". Then ",
                    ", and also ",
                    "; ",
                ]));
                asked.push_str(&s.asked);
            }
            add(
                &mut out,
                Request {
                    asked: varied(&asked, &mut dice),
                    days: days(today),
                    calls: some.into_iter().flat_map(|s| s.calls).collect(),
                },
            );
        }
        round += 1;
    }
    dice.shuffle(&mut out);
    out.truncate(most);
    out
}

/// Whether a call leaves out something it needs.
fn lacks(call: &(String, Value)) -> bool {
    action(&call.0).is_some_and(|a| {
        a.spec()["function"]["parameters"]["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|r| call.1.get(r).is_none())
    })
}

/// The requests as chat examples (`{"messages": [...]}`): what Ask shows the model for each, and what it should
/// write. `cache`: where the model that compares meanings is kept, for the actions a request is shown with.
pub fn examples(cache: &Path, requests: &[Request], fetch: bool, seed: u64) -> Vec<Value> {
    let mut dice = Dice::new(seed);
    let asked: Vec<String> = requests.iter().map(|r| r.asked.clone()).collect();
    crate::near::actions(cache, &asked, fetch)
        .into_iter()
        .zip(requests)
        .map(|(mut shown, r)| {
            for (name, _) in &r.calls {
                if !shown.iter().any(|a| a.name == name)
                    && let Some(a) = action(name)
                {
                    // (it wasn't found: put it among them, in the place of one that isn't meant)
                    if shown.len() >= crate::near::MOST
                        && let Some(at) = shown
                            .iter()
                            .rposition(|a| !r.calls.iter().any(|c| c.0 == a.name))
                    {
                        shown.remove(at);
                    }
                    shown.insert(dice.below(shown.len() + 1), a);
                }
            }
            let specs: Vec<Value> = shown.iter().map(|a| a.spec()).collect();
            let mut messages = calls::ask(&specs, &r.days, &r.asked);
            messages.push(json!({"role": "assistant", "content": calls::write(&r.calls)}));
            json!({"messages": messages})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::held_out::{Did, cases, done};

    #[test]
    fn days_are_right() {
        assert_eq!(days(20_816), crate::held_out::DAYS);
        assert_eq!(iso(0), "1970-01-01");
        assert_eq!(iso(19_782), "2024-02-29");
    }

    #[test]
    fn the_same_seed_gives_the_same_requests_and_none_twice() {
        // (every action has its own phrases in it, so it grows with the actions)
        let a = requests(1, 1200);
        assert_eq!(a, requests(1, 1200));
        assert_ne!(a, requests(2, 1200));
        assert_eq!(a.len(), 1200);
        let several = a.iter().filter(|r| r.calls.len() > 1).count();
        let none = a.iter().filter(|r| r.calls.is_empty()).count();
        assert!(several > 100 && none > 50, "{several} {none}");
        assert!(a.iter().all(|r| !r.asked.contains(['{', '}'])));
    }

    #[test]
    fn what_is_practised_is_what_ask_would_do() {
        let mut wrong = Vec::new();
        for r in requests(7, 2500) {
            let specs: Vec<Value> = r
                .calls
                .iter()
                .map(|c| action(&c.0).unwrap_or_else(|| panic!("no {}", c.0)).spec())
                .collect();
            let did = done(&calls::write(&r.calls), &specs, &r.asked);
            let ok = match &did {
                Did::Nothing => r.calls.is_empty(),
                Did::Asked(_) => r.calls.iter().any(lacks),
                Did::Calls(got) => {
                    got.len() == r.calls.len()
                        && got.iter().zip(&r.calls).all(|(g, w)| {
                            // (nothing it was taught to write is thrown away)
                            g.0 == w.0
                                && w.1
                                    .as_object()
                                    .into_iter()
                                    .flatten()
                                    .all(|(k, _)| g.1.get(k).is_some())
                        })
                }
            };
            if !ok {
                wrong.push(format!("{} | {:?} -> {did:?}", r.asked, r.calls));
            }
        }
        wrong.sort();
        assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn nothing_held_out_is_practised() {
        let bare = |t: &str| {
            t.to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        };
        let kept: Vec<String> = cases().iter().map(|c| bare(&c.asked)).collect();
        for r in requests(3, 2500) {
            assert!(!kept.contains(&bare(&r.asked)), "{}", r.asked);
        }
    }
}
