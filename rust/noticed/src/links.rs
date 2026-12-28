//! What facts from different files mean together. Each link is a function over the [`Board`], one line in [`LINKS`].
//!
//! What a link says rests only on its steps, each a file's own words and where they are; common knowledge (hummus is
//! made with sesame) is a step that says so. `sure` is for what the files say outright; the rest is worded as a guess.
//! A message is only a draft for the owner to send: Fusion sends nothing.

use fusion_catchup::when::Day;
use serde_json::{Value, json};

use crate::board::{Board, Fact, Place, Said, same_person};
use crate::foods;

/// What a step rests on, so the owner can say it's wrong where it was found.
#[derive(Debug, Clone, PartialEq)]
pub enum Rests {
    Fact(i64),
    /// Catch up's item.
    Said(i64),
    /// A document filed or suggested.
    Paper(String),
    /// Common knowledge, in no file.
    Known,
}

#[derive(Debug, Clone)]
pub struct Step {
    /// What it says, in a few words: "The booking".
    pub label: String,
    pub quote: String,
    pub on: Rests,
    pub at: Option<Place>,
}

#[derive(Debug, Clone)]
pub struct Notice {
    /// The same for as long as the same files say the same.
    pub key: String,
    /// clash | passport | food | bill
    pub kind: &'static str,
    pub title: String,
    pub why: String,
    pub sure: bool,
    /// The day it has to be settled by.
    pub day: Option<Day>,
    pub steps: Vec<Step>,
    /// Whom to keep it under in Catch up, and in what words.
    pub person: String,
    pub todo: String,
    /// A draft: whom to, and the words.
    pub to: Option<String>,
    pub message: Option<String>,
}

pub type Link = fn(&Board) -> Vec<Notice>;
pub const LINKS: &[Link] = &[clash, passport, food, bill];

/// Everything worth knowing today: what's sure first, then the soonest.
pub fn all(b: &Board) -> Vec<Notice> {
    let mut out: Vec<Notice> = Vec::new();
    for l in LINKS {
        for n in l(b) {
            if !out.iter().any(|x| x.key == n.key) {
                out.push(n);
            }
        }
    }
    out.sort_by_key(|n| (!n.sure, n.day.map_or(i64::MAX, |d| d.0)));
    out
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
const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn date(d: Day) -> String {
    let (_, m, day) = d.ymd();
    format!(
        "{day} {}",
        MONTHS.get((m - 1) as usize).copied().unwrap_or("")
    )
}

fn long(d: Day) -> String {
    format!(
        "{} {}",
        DAYS.get(d.weekday() as usize).copied().unwrap_or(""),
        date(d)
    )
}

fn with_year(d: Day) -> String {
    format!("{} {}", date(d), d.ymd().0)
}

fn first(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}

/// "£1,850", "£12.50".
fn money(cur: &str, n: f64) -> String {
    let whole = format!("{:.0}", n.trunc());
    let mut s = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            s.push(',');
        }
        s.push(c);
    }
    let pence = (n.fract() * 100.0).round();
    if pence > 0.0 {
        s.push_str(&format!(".{pence:02.0}"));
    }
    format!("{cur}{s}")
}

fn d(v: &Value, k: &str) -> Option<Day> {
    v[k].as_str().and_then(Day::parse)
}

fn step(label: &str, f: &Fact) -> Step {
    Step {
        label: label.into(),
        quote: f.quote.clone(),
        on: Rests::Fact(f.id),
        at: Some(f.at.clone()),
    }
}

fn said_step(label: String, s: &Said) -> Step {
    Step {
        label,
        quote: s.quote.clone(),
        on: Rests::Said(s.id),
        at: Some(s.at.clone()),
    }
}

struct Trip<'a> {
    f: &'a Fact,
    from: Day,
    to: Day,
    place: String,
    who: Vec<&'a str>,
}

/// The owner's trips still ahead, the newest booking of each.
fn trips(b: &Board) -> Vec<Trip<'_>> {
    let mut out: Vec<Trip> = Vec::new();
    for f in b.of("trip") {
        let (Some(from), Some(to)) = (d(&f.data, "from"), d(&f.data, "to")) else {
            continue;
        };
        let who: Vec<&str> = f.data["who"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        // someone else's booking that was forwarded isn't the owner's trip
        if to < b.today || !(who.is_empty() || who.iter().any(|w| b.is_me(w))) {
            continue;
        }
        let trip = Trip {
            f,
            from,
            to,
            place: f.data["place"].as_str().unwrap_or("").to_string(),
            who,
        };
        // a hotel inside a flight's days is the same trip: the longer one stands for it
        match out
            .iter_mut()
            .find(|o| o.from <= trip.to && trip.from <= o.to)
        {
            Some(o) if trip.to.0 - trip.from.0 >= o.to.0 - o.from.0 => *o = trip,
            Some(_) => {}
            None => out.push(trip),
        }
    }
    out
}

fn thing(topic: &str) -> &str {
    fusion_catchup::cues::thing(topic).map_or(topic, |t| t.name)
}

/// Away on a day the owner promised to someone, or is expected somewhere.
fn clash(b: &Board) -> Vec<Notice> {
    let mut out = Vec::new();
    for t in trips(b) {
        let away = if t.place.is_empty() {
            "away".to_string()
        } else {
            format!("on your way to {}", t.place)
        };
        let there = if t.place.is_empty() {
            "away".to_string()
        } else {
            format!("in {}", t.place)
        };
        let when = |day: Day| {
            if day == t.from {
                away.clone()
            } else {
                there.clone()
            }
        };
        for s in &b.said {
            let Some(day) = s
                .due
                .filter(|x| (t.from..=t.to).contains(x) && *x >= b.today)
            else {
                continue;
            };
            if s.news && !s.by_me {
                // their operation is the owner's business when the owner said they'd do something about it, just then
                let Some(who) = s.by.clone() else { continue };
                let Some(p) = b.said.iter().find(|p| {
                    !p.news
                        && p.by_me
                        && p.at.file == s.at.file
                        && (0..=8).contains(&(p.line - s.line))
                        && p.to.as_deref() == Some(who.as_str())
                }) else {
                    continue;
                };
                let what = thing(&s.topic);
                out.push(Notice {
                    key: format!("clash {} {} {}", t.f.at.file, s.at.file, s.topic),
                    kind: "clash",
                    title: format!("You’re {} on the day of {who}’s {what}", when(day)),
                    why: format!(
                        "It’s on {}. You told {who} you’d be there, and the trip starts on {}.",
                        long(day),
                        if t.from == day { "the same day".to_string() } else { long(t.from) }
                    ),
                    sure: true,
                    day: Some(day),
                    steps: vec![
                        said_step(format!("{who} said"), s),
                        said_step("You said".into(), p),
                        step("The booking", t.f),
                    ],
                    todo: format!("Sort out who takes {who} to the {what} on {}: you’re {}", date(day), when(day)),
                    to: Some(who.clone()),
                    message: Some(format!(
                        "Hi {}, I’ve just seen that your {what} on {} is {}. I said I’d be there and I don’t want to let you down. Can we talk about it today?",
                        first(&who),
                        long(day),
                        if day == t.from {
                            format!("the day we leave{}", to_place(&t.place))
                        } else {
                            format!("while we’re {there}")
                        }
                    )),
                    person: who,
                });
            } else if !s.news && s.by_me {
                let Some(who) = s.to.clone() else { continue };
                out.push(Notice {
                    key: format!("clash {} {} {}", t.f.at.file, s.at.file, s.what),
                    kind: "clash",
                    title: format!(
                        "You promised {who} something for a day you’re {}",
                        when(day)
                    ),
                    why: format!("You said it would be done by {}.", long(day)),
                    sure: true,
                    day: Some(day),
                    steps: vec![said_step("You said".into(), s), step("The booking", t.f)],
                    todo: format!("Do before leaving{}: {}", to_place(&t.place), s.what),
                    to: None,
                    message: None,
                    person: who,
                });
            }
        }
        for g in b.of("gathering") {
            let Some(day) =
                d(&g.data, "day").filter(|x| (t.from..=t.to).contains(x) && *x >= b.today)
            else {
                continue;
            };
            let topic = g.data["topic"].as_str().unwrap_or("party");
            out.push(Notice {
                key: format!("clash {} {topic} {}", t.f.at.file, day.text()),
                kind: "clash",
                title: format!("There’s a {topic} on a day you’re {}", when(day)),
                why: format!("It’s on {}.", long(day)),
                sure: false,
                day: Some(day),
                steps: vec![step("The plan", g), step("The booking", t.f)],
                person: g.at.by.clone().unwrap_or_default(),
                todo: format!("Say whether you can come to the {topic} on {}", date(day)),
                to: g.at.by.clone().filter(|_| !g.at.by_me),
                message: None,
            });
        }
    }
    out
}

fn to_place(p: &str) -> String {
    if p.is_empty() {
        String::new()
    } else {
        format!(" for {p}")
    }
}

/// The day `n` months after.
fn months_after(day: Day, n: i64) -> Day {
    let (y, m, x) = day.ymd();
    let k = y * 12 + m - 1 + n;
    let (y, m) = (k.div_euclid(12), k.rem_euclid(12) + 1);
    (0..4)
        .find_map(|back| Day::of(y, m, x - back))
        .unwrap_or(Day(day.0 + 30 * n))
}

/// A traveller's passport that runs out before the trip lets it.
fn passport(b: &Board) -> Vec<Notice> {
    let mut out = Vec::new();
    for t in trips(b) {
        let rule = b.of("rule").find(|r| r.at.file == t.f.at.file);
        let asked = rule.and_then(|r| r.data["months"].as_i64());
        for who in &t.who {
            // someone's newest: a renewed one settles it
            let Some(p) = b
                .passports
                .iter()
                .filter(|p| p.names.iter().any(|n| same_person(n, who)))
                .max_by_key(|p| p.expires)
            else {
                continue;
            };
            let need = months_after(t.to, asked.unwrap_or(6));
            if p.expires >= need {
                continue;
            }
            let me = b.is_me(who);
            let whose = if me {
                "Your".to_string()
            } else {
                format!("{}’s", first(who))
            };
            let place = if t.place.is_empty() {
                "your trip"
            } else {
                &t.place
            };
            let gone = p.expires < t.to;
            let mut steps = vec![
                Step {
                    label: format!("{whose} passport"),
                    quote: format!("Expires {}", with_year(p.expires)),
                    on: Rests::Paper(p.at.file.clone()),
                    at: Some(p.at.clone()),
                },
                step("The booking", t.f),
            ];
            match rule {
                Some(r) => steps.push(step("The rule", r)),
                None if !gone => steps.push(Step {
                    label: "Often so".into(),
                    quote: "Many countries want up to 6 months left on a passport".into(),
                    on: Rests::Known,
                    at: None,
                }),
                None => {}
            }
            out.push(Notice {
                key: format!("passport {} {}", t.f.at.file, who.to_lowercase()),
                kind: "passport",
                title: format!("{whose} passport {} too soon for {place}", if gone || asked.is_some() { "runs out" } else { "may run out" }),
                why: if gone {
                    format!("It runs out on {}, before you’re back on {}.", with_year(p.expires), with_year(t.to))
                } else if let Some(n) = asked {
                    format!(
                        "It runs out on {}. The booking asks for {n} months after you come back on {}: that’s {}.",
                        with_year(p.expires),
                        date(t.to),
                        with_year(need)
                    )
                } else {
                    format!("It runs out on {}, less than 6 months after you’re back. Check what the country asks for.", with_year(p.expires))
                },
                sure: gone || asked.is_some(),
                day: Some(t.from),
                steps,
                person: (*who).to_string(),
                todo: format!("Renew {} passport before {}", if me { "your".into() } else { whose.clone() }, long(t.from)),
                to: None,
                message: None,
            });
        }
    }
    out
}

/// A line of a gathering's file.
struct Told<'a> {
    text: &'a str,
    f: &'a Fact,
}

/// A gathering: every file that talks about it.
struct Event<'a> {
    topic: &'a str,
    day: Option<Day>,
    facts: Vec<&'a Fact>,
}

fn events(b: &Board) -> Vec<Event<'_>> {
    let mut out: Vec<Event> = Vec::new();
    for f in b.of("gathering") {
        let Some(topic) = f.data["topic"].as_str() else {
            continue;
        };
        if let Some(day) = d(&f.data, "day").filter(|x| *x >= b.today) {
            match out
                .iter_mut()
                .find(|e| e.topic == topic && e.day == Some(day))
            {
                Some(e) => e.facts.push(f),
                None => out.push(Event {
                    topic,
                    day: Some(day),
                    facts: vec![f],
                }),
            }
        }
    }
    // no day of its own: the next one of its sort, when it was said or written in the weeks before
    for f in b.of("gathering") {
        if d(&f.data, "day").is_some() {
            continue;
        }
        let from = f.at.day.unwrap_or(b.today).0;
        if let Some(e) = out
            .iter_mut()
            .filter(|e| Some(e.topic) == f.data["topic"].as_str())
            .filter(|e| e.day.is_some_and(|x| (0..=45).contains(&(x.0 - from))))
            .min_by_key(|e| e.day)
        {
            e.facts.push(f);
        }
    }
    out
}

fn told<'a>(e: &Event<'a>) -> Vec<Told<'a>> {
    e.facts
        .iter()
        .flat_map(|f| {
            f.data["near"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| {
                    Some(Told {
                        text: l["text"].as_str()?,
                        f,
                    })
                })
        })
        .collect()
}

/// The words of a recipe's name that say which dish it is: "Mum's carrot cake" is carrot, cake.
fn dish(title: &str) -> Vec<String> {
    const NOT: &str = " recipe mum mom mother nan nana gran grandma granny best easy my our the and for with card ";
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2 && !NOT.contains(&format!(" {w} ")))
        .map(str::to_string)
        .collect()
}

fn them(food: &str) -> &'static str {
    if food.ends_with('s') { "them" } else { "it" }
}

/// Someone who's coming can't have something that's planned.
fn food(b: &Board) -> Vec<Notice> {
    let mut out = Vec::new();
    let events = events(b);
    for a in b.of("avoid") {
        let (Some(who), Some(f)) = (
            a.data["who"].as_str(),
            a.data["food"].as_str().and_then(foods::food),
        ) else {
            continue;
        };
        for e in &events {
            let lines = told(e);
            // they're coming when the plan names them, or when it came up as the plan was talked about
            let named = lines
                .iter()
                .find(|l| foods::has(l.text, &first(who).to_lowercase()));
            if named.is_none() && !e.facts.iter().any(|g| g.at.file == a.at.file) {
                continue;
            }
            let mut found: Option<(Vec<Step>, bool, String, Option<String>)> = None;
            // written on a plan or a shopping list, or in a dish's own recipe
            for l in &lines {
                let spoken = l.f.at.kind == "recording";
                let plan = Step {
                    quote: l.text.to_string(),
                    ..step(if spoken { "Said about it" } else { "The plan" }, l.f)
                };
                let maker = l.f.at.by.clone().filter(|_| spoken && !l.f.at.by_me);
                if !spoken && let Some(w) = f.on(l.text) {
                    found = Some((vec![plan], true, w.to_string(), None));
                    break;
                }
                let made = b.of("recipe").find_map(|r| {
                    let words = [&r.data["title"], &r.data["file"]]
                        .into_iter()
                        .filter_map(Value::as_str)
                        .map(dish)
                        .find(|w| !w.is_empty() && w.iter().all(|w| foods::has(l.text, w)))?;
                    let line = r.data["lines"]
                        .as_array()?
                        .iter()
                        .filter_map(|x| x["text"].as_str())
                        .find(|x| f.on(x).is_some())?;
                    Some((
                        words.join(" "),
                        Step {
                            quote: line.to_string(),
                            ..step("The recipe", r)
                        },
                    ))
                });
                if let Some((name, r)) = made {
                    // the one who's making it is who to tell
                    let better = found
                        .as_ref()
                        .is_none_or(|(_, sure, _, m)| !sure || (m.is_none() && maker.is_some()));
                    if better {
                        found = Some((vec![plan, r], true, name, maker));
                    }
                    continue;
                }
                if found.is_none()
                    && let Some(w) = f.usually_in(l.text)
                {
                    let mut c = w.chars();
                    let cap: String = c.next().map_or(String::new(), |x| {
                        x.to_uppercase().collect::<String>() + c.as_str()
                    });
                    let known = Step {
                        label: "Usually so".into(),
                        quote: format!("{cap} usually has {} in it", f.name),
                        on: Rests::Known,
                        at: None,
                    };
                    found = Some((vec![plan, known], false, w.to_string(), maker));
                }
            }
            let Some((more, sure, dish, maker)) = found else {
                continue;
            };
            let mut steps = vec![step(
                &a.at.by.as_ref().map_or("Someone said".to_string(), |n| {
                    if a.at.by_me {
                        "You said".into()
                    } else {
                        format!("{n} said")
                    }
                }),
                a,
            )];
            steps.extend(more);
            let on = e.day.map(long).unwrap_or_default();
            let whose = maker.clone();
            out.push(Notice {
                key: format!("food {} {} {} {}", who.to_lowercase(), f.name, e.topic, e.day.map(Day::text).unwrap_or_default()),
                kind: "food",
                title: if dish == f.name || f.on(&dish).is_some() {
                    format!("{who} can’t have {}, and it’s on the plan for the {}", f.name, e.topic)
                } else if sure {
                    format!("{who} can’t have {}, and the {dish} has {}", f.name, them(f.name))
                } else {
                    format!("{who} can’t have {}, and {dish} may have {}", f.name, them(f.name))
                },
                why: format!(
                    "{who} is coming to the {} on {on}.{}",
                    e.topic,
                    if sure { "" } else { " Check the label, or leave it out." }
                ),
                sure,
                day: e.day,
                steps,
                person: whose.clone().unwrap_or_else(|| who.to_string()),
                todo: format!("Keep {} out of the {} on {}: {who} can’t have {}", f.name, e.topic, e.day.map(date).unwrap_or_default(), them(f.name)),
                message: Some(match &whose {
                    Some(m) => format!(
                        "Hi {}, {who} is coming on {on} and can’t have {}. Could you make the {dish} without {}?",
                        first(m), f.name, them(f.name)
                    ),
                    None => format!(
                        "Hi, {who} is coming on {on} and can’t have {}. Could we leave out the {dish}, or find one without?",
                        f.name
                    ),
                }),
                to: whose,
            });
        }
    }
    out
}

fn words_of(v: &Value) -> Vec<&str> {
    v["about"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// A bill for more than was agreed.
fn bill(b: &Board) -> Vec<Notice> {
    let mut out = Vec::new();
    for x in b.of("bill") {
        let (Some(asked), Some(cur)) = (x.data["amount"].as_f64(), x.data["currency"].as_str())
        else {
            continue;
        };
        let on = x.at.day.unwrap_or(b.today);
        if b.today.0 - on.0 > 60 {
            continue;
        }
        let about = words_of(&x.data);
        // the prices said before it by whoever sent it, about the same thing
        let agreed: Vec<&Fact> = b
            .of("price")
            .filter(|p| p.data["currency"].as_str() == Some(cur) && p.at.file != x.at.file)
            .filter(|p| p.at.day.is_some_and(|d| d <= on && on.0 - d.0 <= 200))
            .filter(|p| {
                let same = words_of(&p.data)
                    .iter()
                    .filter(|w| about.contains(w))
                    .count();
                let them = match (&p.at.by, &x.at.by) {
                    (Some(a), Some(c)) => !p.at.by_me && same_person(a, c),
                    _ => false,
                };
                (them && same >= 1) || (p.at.by_me && same >= 3)
            })
            .collect();
        if agreed.iter().any(|p| {
            p.data["amount"]
                .as_f64()
                .is_some_and(|n| (n - asked).abs() < 0.01)
        }) {
            continue;
        }
        let Some((p, n)) = agreed
            .iter()
            .filter(|p| !p.at.by_me)
            .filter_map(|p| Some((*p, p.data["amount"].as_f64()?)))
            .filter(|(_, n)| *n < asked && *n * 3.0 > asked)
            .max_by_key(|(p, _)| p.id)
        else {
            continue;
        };
        let Some(who) = p.at.by.clone() else { continue };
        let more = money(cur, asked - n);
        let by = d(&x.data, "by");
        let said = p.at.day.map(date).unwrap_or_default();
        out.push(Notice {
            key: format!("bill {} {}", x.at.file, p.at.file),
            kind: "bill",
            title: format!("{who}’s bill is {more} more than agreed"),
            why: format!(
                "It asks for {}{}. On {said} the price was {}.",
                money(cur, asked),
                by.map(|x| format!(" by {}", date(x))).unwrap_or_default(),
                money(cur, n)
            ),
            sure: true,
            day: by,
            steps: vec![step(&format!("{who} said"), p), step("The bill", x)],
            todo: format!("Ask {who} about the extra {more} before paying"),
            to: Some(who.clone()),
            message: Some(format!(
                "Hi {}, the bill is for {}, and when we spoke on {said} you said {}. Could you check it and tell me what the extra {more} is for?",
                first(&who),
                money(cur, asked),
                money(cur, n)
            )),
            person: who,
        });
    }
    out
}

fn place_json(p: &Place) -> Value {
    json!({
        "file": p.file, "kind": p.kind, "title": p.title, "day": p.day.map(Day::text), "t": p.t0, "page": p.page,
        "by": p.by, "by_me": p.by_me,
    })
}

impl Notice {
    pub fn json(&self) -> Value {
        json!({
            "key": self.key, "kind": self.kind, "title": self.title, "why": self.why, "sure": self.sure,
            "day": self.day.map(Day::text), "person": self.person, "todo": self.todo, "to": self.to, "message": self.message,
            "steps": self.steps.iter().map(|s| {
                let (on, id) = match &s.on {
                    Rests::Fact(id) => ("fact", json!(id)),
                    Rests::Said(id) => ("said", json!(id)),
                    Rests::Paper(r) => ("paper", json!(r)),
                    Rests::Known => ("known", Value::Null),
                };
                json!({"label": s.label, "quote": s.quote, "on": on, "id": id, "at": s.at.as_ref().map(place_json)})
            }).collect::<Vec<_>>(),
        })
    }
}
