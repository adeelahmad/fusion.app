//! pytts/lines.py: what each line carries beyond its words, with an emoji each: sentiment
//! (people::score, cached), emotion and sounds (SenseVoice's, when it has listened), and mentions
//! (people, family, places, money, dates and times, occasions, numbers, phones, emails, links: rules
//! and word lists for Roman Urdu and English).

use std::sync::{LazyLock, Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::re::{IGNORECASE, Re};
use pycompat::{Dict, Py};
use sha1::{Digest, Sha1};

use crate::db::{self, at, set};
use crate::py::{dict, int, s, str_or_empty};

pub fn emotion_emoji(e: &str) -> &'static str {
    match e {
        "happy" => "😊",
        "sad" => "😢",
        "angry" => "😠",
        "neutral" => "😐",
        "fearful" => "😨",
        "disgusted" => "🤢",
        "surprised" => "😮",
        _ => "",
    }
}

pub fn event_emoji(e: &str) -> &'static str {
    match e {
        "laughter" => "😂",
        "applause" => "👏",
        "bgm" | "music" => "🎵",
        "cry" => "😭",
        "sneeze" => "🤧",
        "cough" => "😷",
        "breath" => "😮‍💨",
        _ => "",
    }
}

pub fn kind_emoji(k: &str) -> &'static str {
    match k {
        "person" => "👤",
        "family" => "👪",
        "place" => "📍",
        "money" => "💰",
        "date" => "📅",
        "time" => "🕒",
        "event" => "🎉",
        "number" => "🔢",
        "phone" => "📞",
        "email" => "✉️",
        "link" => "🔗",
        _ => "",
    }
}

pub fn kind_label(k: &str) -> &'static str {
    match k {
        "person" => "People",
        "family" => "Family",
        "place" => "Places",
        "money" => "Money",
        "date" => "Dates",
        "time" => "Times",
        "event" => "Occasions",
        "number" => "Numbers",
        "phone" => "Phone numbers",
        "email" => "Emails",
        "link" => "Links",
        _ => "",
    }
}

pub fn sentiment_emoji(sv: Option<f64>) -> &'static str {
    let Some(x) = sv else {
        return "";
    };
    if x >= 0.5 {
        "😀"
    } else if x >= 0.15 {
        "🙂"
    } else if x <= -0.5 {
        "😞"
    } else if x <= -0.15 {
        "🙁"
    } else {
        "😐"
    }
}

const NUM_WORDS: &str = "ek|do|teen|char|chaar|panch|paanch|chay|chhe|saat|aath|nau|das|gyarah|barah|baara|terah|chaudah|pandrah|\
solah|satrah|atharah|unees|bees|pachees|tees|chalees|pachas|pachaas|saath|sattar|assi|nabbe|sau|\
one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|\
seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety|hundred|half|aadha|\
dhai|dedh|sawa|paune";
pub const MONTHS: &str = "january|february|march|april|may|june|july|august|september|october|november|december|jan|feb|mar|apr|\
jun|jul|aug|sep|sept|oct|nov|dec";
const DAYS: &str = "monday|tuesday|wednesday|thursday|friday|saturday|sunday|peer|pir|somvar|mangal|budh|jumeraat|jumerat|\
jumma|juma|hafta|itwar|itwaar|ithwar";
const PLACES: &str = "lahore|karachi|islamabad|rawalpindi|pindi|peshawar|quetta|multan|faisalabad|sialkot|gujranwala|hyderabad|\
sargodha|bahawalpur|abbottabad|murree|swat|gilgit|skardu|hunza|mirpur|muzaffarabad|sukkur|larkana|\
gujrat|jhelum|sahiwal|okara|kasur|sheikhupura|mardan|nowshera|dera ismail khan|\
delhi|mumbai|bombay|amritsar|lucknow|hyderabad deccan|kolkata|calcutta|dhaka|kabul|\
dubai|abu dhabi|sharjah|doha|riyadh|jeddah|makkah|mecca|makka|madina|medina|muscat|kuwait|bahrain|\
london|manchester|birmingham|bradford|glasgow|new york|chicago|houston|toronto|vancouver|\
melbourne|sydney|perth|brisbane|adelaide|canberra|auckland|\
pakistan|india|bangladesh|afghanistan|iran|saudi arabia|saudia|emirates|uae|qatar|oman|turkey|\
england|uk|britain|america|usa|canada|australia|new zealand|germany|france|china|japan|malaysia|\
thailand|bangkok|singapore|indonesia|bali|jakarta|kuala lumpur|sri lanka|colombo|nepal|kathmandu|maldives|\
egypt|cairo|morocco|kenya|nairobi|south africa|nigeria|ireland|dublin|scotland|wales|netherlands|holland|\
amsterdam|belgium|brussels|switzerland|zurich|geneva|austria|vienna|italy|rome|milan|spain|madrid|barcelona|\
portugal|lisbon|greece|athens|sweden|stockholm|norway|oslo|denmark|copenhagen|finland|poland|russia|moscow|\
ukraine|istanbul|ankara|azerbaijan|baku|uzbekistan|tashkent|kazakhstan|georgia|tbilisi|iraq|baghdad|karbala|najaf|\
syria|damascus|jordan|amman|lebanon|beirut|palestine|israel|yemen|tehran|mashhad|mexico|brazil|argentina|\
paris|berlin|munich|frankfurt|tokyo|beijing|shanghai|hong kong|seoul|korea|vietnam|philippines|manila|\
los angeles|san francisco|washington|boston|dallas|seattle|montreal|calgary|ottawa|leeds|leicester|luton|\
oslo|gold coast|hobart|darwin|wellington|christchurch|fiji";

fn num() -> String {
    format!(r"(?:\d[\d,.]*|(?:{NUM_WORDS})(?:[\s-](?:{NUM_WORDS}))*)")
}

fn compiled(pattern: String, flags: u32) -> Option<Re> {
    pycompat::re::compile(&pattern, flags).ok()
}

static MONEY: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        format!(
            r"(?:(?:rs\.?|pkr|inr|usd|aud|\$|£|€)\s?\d[\d,.]*(?:\s?(?:k|lakh|lac|crore|million|m|bn))?|\b{}\s?(?:lakh|lac|lakhs|crore|karor|hazaar|hazar|thousand|million|billion|arab|rupay|rupaye|rupees?|rs|dollars?|bucks|pounds?|riyal|dirhams?)\b)",
            num()
        ),
        IGNORECASE,
    )
});
static DATE: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        format!(
            r"(?:\b\d{{4}}-\d{{2}}-\d{{2}}\b|\b\d{{1,2}}[/.-]\d{{1,2}}[/.-]\d{{2,4}}\b|\b\d{{1,2}}(?:st|nd|rd|th)?\s+(?:of\s+)?(?:{MONTHS})\b|\b(?:{MONTHS})\s+\d{{1,2}}(?:st|nd|rd|th)?\b|\b{}\s+tareekh\b|\b(?:{DAYS})\b|\b(?:aaj|kal|parson|tomorrow|yesterday|today|tonight)\b|\b(?:agle|pichle|is|next|last|this)\s+(?:hafte|haftay|mahine|saal|week|month|year)\b|\b(?:{MONTHS})\b)",
            num()
        ),
        IGNORECASE,
    )
});
static TIME: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        format!(
            r"(?:\b\d{{1,2}}(?::\d{{2}})?\s?(?:am|pm|a\.m\.|p\.m\.)|\b{}\s+(?:baje|bajay|bje)\b|\b(?:subah|shaam|sham|raat|dopahar|dopehar|morning|evening|afternoon|midnight|noon)\b)",
            num()
        ),
        IGNORECASE,
    )
});
static PHONE: LazyLock<Option<Re>> =
    LazyLock::new(|| compiled(r"(?<![\w.])\+?\d(?:[\s-]?\d){8,13}(?![\w.])".into(), 0));
static EMAIL: LazyLock<Option<Re>> =
    LazyLock::new(|| compiled(r"\b[\w.+-]+@[\w-]+\.[\w.-]+\b".into(), 0));
static LINK: LazyLock<Option<Re>> =
    LazyLock::new(|| compiled(r"\b(?:https?://|www\.)\S+".into(), IGNORECASE));
static NUMBER: LazyLock<Option<Re>> =
    LazyLock::new(|| compiled(r"(?<![\w:/.-])\d+(?:[.,]\d+)?(?![\w:/-])".into(), 0));
static PLACE: LazyLock<Option<Re>> =
    LazyLock::new(|| compiled(format!(r"\b(?:{PLACES})\b"), IGNORECASE));
static FAMILY: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        r"\b(?:ammi(?: jaan| ji)?|ammijan|amma|abbu(?: jaan| ji)?|abba|abbu ji|walida|walid|bhai(?:jaan)?|behen|bahen|baji|apa|aapi|beta|beti|bete|phupho|phuppo|phupha|khala|khalu|chacha|chachi|mamu|mamani|nana|nani|dada|dadi|bhabhi|jija|saas|sasur|devar|nand|sala|sali|cousin|uncle|aunty|auntie|mother|father|mum|mom|dad|brother|sister|son|daughter|grandma|grandpa|wife|husband|begum|shohar|biwi|miyan)\b".into(),
        IGNORECASE,
    )
});
static HONORIFIC: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        r"\b([A-Z][a-z]{2,})\s+(?:sahab|sahib|saheb|bhai|baji|ji|jee|bhaijaan|uncle|aunty|apa|mian|chaudhry|khan)\b".into(),
        0,
    )
});
static TITLED: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        r"\b(?:mr|mrs|ms|dr|doctor|professor|sir|madam|haji|hafiz|maulana|molvi|chaudhry|syed|sheikh|mian|rana|malik|raja)\.?\s+([A-Z][a-z]{2,})\b".into(),
        0,
    )
});
static OCCASION: LazyLock<Option<Re>> = LazyLock::new(|| {
    compiled(
        r"\b(?:shaadi|shadi|nikah|nikkah|walima|valima|mehndi|mehendi|barat|baraat|rukhsati|dholki|mayun|eid|eid ul fitr|eid ul adha|bakra eid|ramzan|ramadan|iftar|sehri|aqeeqa|aqiqa|janaza|funeral|chehlum|quran khwani|milad|birthday|salgirah|anniversary|graduation|wedding|engagement|mangni|party|dawat|picnic)\b".into(),
        IGNORECASE,
    )
});

/// The pattern of the people's names, kept from one line to the next: a library's names take longer to compile than a
/// line takes to read.
fn names_pattern(pattern: String) -> Option<Re> {
    static LAST: Mutex<Option<Re>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last.as_ref().is_none_or(|r| r.pattern != pattern) {
        *last = compiled(pattern, IGNORECASE);
    }
    last.clone()
}

/// Things a line mentions: [{kind, text, emoji, start, end}] in order, none overlapping (start and
/// end in characters).
pub fn mentions(text: &str, people: &[String]) -> Vec<Py> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(usize, usize, &'static str)> = Vec::new();
    let mut add = |kind: &'static str, rx: Option<&Re>, group: usize| {
        let Some(rx) = rx else {
            return;
        };
        for m in rx.find_iter(text) {
            let (a, b) = if group == 0 {
                (m.start, m.end)
            } else {
                match m.groups.get(group - 1).copied().flatten() {
                    Some(span) => span,
                    None => continue,
                }
            };
            if a < b && !found.iter().any(|&(x, y, _)| a < y && x < b) {
                found.push((a, b, kind));
            }
        }
    };
    for (kind, rx) in [
        ("link", &*LINK),
        ("email", &*EMAIL),
        ("money", &*MONEY),
        ("phone", &*PHONE),
        ("time", &*TIME),
        ("date", &*DATE),
        ("place", &*PLACE),
        ("event", &*OCCASION),
    ] {
        add(kind, rx.as_ref(), 0);
    }
    if !people.is_empty() {
        let mut names: Vec<&String> = people
            .iter()
            .filter(|p| !p.is_empty() && !p.starts_with("Unknown "))
            .collect();
        names.sort();
        names.dedup();
        names.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
        if !names.is_empty() {
            let pattern = format!(
                r"\b(?:{})\b",
                names
                    .iter()
                    .map(|n| pycompat::re::escape(n))
                    .collect::<Vec<_>>()
                    .join("|")
            );
            add("person", names_pattern(pattern).as_ref(), 0);
        }
    }
    add("person", HONORIFIC.as_ref(), 1);
    add("person", TITLED.as_ref(), 1);
    add("family", FAMILY.as_ref(), 0);
    add("number", NUMBER.as_ref(), 0);
    found.sort();
    let chars_at = |b: usize| text[..b].chars().count();
    found
        .into_iter()
        .map(|(a, b, kind)| {
            dict([
                ("kind", s(kind)),
                ("text", s(&text[a..b])),
                ("emoji", s(kind_emoji(kind))),
                ("start", int(chars_at(a) as i64)),
                ("end", int(chars_at(b) as i64)),
            ])
        })
        .collect()
}

/// Whether that's all it says: a relative or an occasion ("Mother", "Party"), which is nobody's name.
pub fn is_plain_word(text: &str) -> bool {
    [&*FAMILY, &*OCCASION].into_iter().flatten().any(|rx| {
        rx.find_iter(text)
            .first()
            .is_some_and(|m| m.start == 0 && m.end == text.len())
    })
}

fn norm(kind: &str, text: &str) -> String {
    let t = pycompat::lower(pycompat::strip(text));
    let t = pycompat::re!(r"\s+").sub_with(&t, 0, |_| " ".into());
    if kind == "person" || kind == "place" {
        pycompat::title(&t)
    } else {
        t
    }
}

/// Whether SenseVoice can listen here: its model (sherpa-onnx, which runs it, is part of this program).
pub fn sensevoice_ready(home: &std::path::Path) -> bool {
    let dir = home.join("models").join("sensevoice");
    ["model.int8.onnx", "tokens.txt"]
        .iter()
        .all(|f| dir.join(f).is_file())
}

/// Per line: sentiment (+ emoji), emotion and sounds (if SenseVoice has listened), mentions; and
/// the recording's summary: tone over time and what's mentioned most.
pub fn analyse(st: &Store, media_id: i64, home: &std::path::Path) -> Result<Py> {
    let rows = db::all(
        st,
        "SELECT s.idx, s.t0, s.t1, s.text, s.translation, s.language, COALESCE(v.name, s.speaker) AS speaker, \
         ls.sentiment, ls.digest, ls.method, lt.emotion, lt.events FROM segments s LEFT JOIN speakers sp ON \
         sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id \
         LEFT JOIN line_scores ls ON ls.media_id = s.media_id AND ls.idx = s.idx \
         LEFT JOIN line_tags lt ON lt.media_id = s.media_id AND lt.idx = s.idx WHERE s.media_id = ? ORDER BY s.idx",
        &[int(media_id)],
    )?;
    let people: Vec<String> = db::all(
        st,
        "SELECT name FROM voices WHERE COALESCE(auto, 0) = 0",
        &[],
    )?
    .iter()
    .map(|r| at(r, "name").to_str())
    .collect();
    let mut fresh: Vec<Vec<Py>> = Vec::new();
    let mut lines: Vec<Dict> = Vec::new();
    let mut tally: Vec<(String, Vec<(String, i64)>)> = Vec::new();
    let mut tone: Vec<(Py, f64)> = Vec::new();
    let mut sentiments: Vec<Option<f64>> = Vec::new();
    for r in &rows {
        let text = at(r, "text").to_str();
        let tr = str_or_empty(at(r, "translation"));
        let digest = format!("{:x}", Sha1::digest(format!("{text}|{tr}").as_bytes()));
        let digest = &digest[..16];
        let mut sentiment = crate::py::number(at(r, "sentiment"));
        if matches!(at(r, "sentiment"), Py::None) || *at(r, "digest") != s(digest) {
            let tr_opt = match at(r, "translation") {
                Py::None => None,
                t => Some(t.to_str()),
            };
            let lang = match at(r, "language") {
                Py::None => None,
                l => Some(l.to_str()),
            };
            let (sc, how) = crate::people::score(&text, tr_opt.as_deref(), lang.as_deref());
            sentiment = Some(sc);
            fresh.push(vec![
                int(media_id),
                at(r, "idx").clone(),
                Py::Float(sc),
                s(how),
                s(digest),
            ]);
        }
        let ms = mentions(&text, &people);
        for m in &ms {
            let kind = crate::py::get_or_none(m, "kind").to_str();
            if kind != "number" {
                let key = norm(&kind, &crate::py::get_or_none(m, "text").to_str());
                let slot = match tally.iter().position(|(k, _)| *k == kind) {
                    Some(p) => p,
                    None => {
                        tally.push((kind.clone(), Vec::new()));
                        tally.len() - 1
                    }
                };
                match tally[slot].1.iter_mut().find(|(t, _)| *t == key) {
                    Some(e) => e.1 += 1,
                    None => tally[slot].1.push((key, 1)),
                }
            }
        }
        let events: Vec<Py> = match db::loads_or(at(r, "events"), Py::List(Vec::new()))? {
            Py::List(l) => l,
            other => crate::py::iter_or_empty(Some(&other))?,
        };
        let emotion = at(r, "emotion").clone();
        let mut l = Dict::new();
        set(&mut l, "idx", at(r, "idx").clone());
        set(&mut l, "t0", at(r, "t0").clone());
        set(&mut l, "speaker", at(r, "speaker").clone());
        set(&mut l, "sentiment", sentiment.map_or(Py::None, Py::Float));
        set(&mut l, "sentiment_emoji", s(sentiment_emoji(sentiment)));
        set(&mut l, "emotion", emotion.clone());
        set(
            &mut l,
            "emotion_emoji",
            s(emotion_emoji(&str_or_empty(&emotion))),
        );
        set(
            &mut l,
            "events",
            Py::List(
                events
                    .iter()
                    .map(|e| dict([("event", e.clone()), ("emoji", s(event_emoji(&e.to_str())))]))
                    .collect(),
            ),
        );
        set(&mut l, "mentions", Py::List(ms));
        lines.push(l);
        sentiments.push(sentiment);
        let speaker = at(r, "speaker");
        if speaker.truthy() {
            let add = sentiment.unwrap_or(0.0);
            match tone.iter_mut().find(|(k, _)| k == speaker) {
                Some(t) => t.1 += add,
                None => tone.push((speaker.clone(), add)),
            }
        }
    }
    if !fresh.is_empty() {
        db::many(
            st,
            "INSERT INTO line_scores(media_id, idx, sentiment, method, digest) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(media_id, idx) DO UPDATE SET sentiment = excluded.sentiment, method = excluded.method, \
             digest = excluded.digest",
            &fresh,
        )?;
        db::commit(st)?;
    }
    let mut counts: Vec<(Py, i64)> = Vec::new();
    for r in &rows {
        let sp = at(r, "speaker");
        let k = if sp.truthy() { sp.clone() } else { s("") };
        match counts.iter_mut().find(|(x, _)| *x == k) {
            Some(c) => c.1 += 1,
            None => counts.push((k, 1)),
        }
    }
    let scored: Vec<f64> = sentiments.iter().flatten().copied().collect();
    let mut emotions: Vec<(String, i64)> = Vec::new();
    let mut sounds: Vec<(String, i64)> = Vec::new();
    for l in &lines {
        let e = at(l, "emotion");
        if e.truthy() && *e != s("neutral") {
            let k = e.to_str();
            match emotions.iter_mut().find(|(x, _)| *x == k) {
                Some(c) => c.1 += 1,
                None => emotions.push((k, 1)),
            }
        }
        if let Py::List(evs) = at(l, "events") {
            for ev in evs {
                let k = crate::py::get_or_none(ev, "event").to_str();
                match sounds.iter_mut().find(|(x, _)| *x == k) {
                    Some(c) => c.1 += 1,
                    None => sounds.push((k, 1)),
                }
            }
        }
    }
    let average = if scored.is_empty() {
        Py::None
    } else {
        let mut t = 0.0;
        for x in &scored {
            t += x;
        }
        Py::Float(pycompat::round_float(t / scored.len() as f64, 3))
    };
    let by_speaker: Vec<Py> = tone
        .iter()
        .map(|(k, v)| {
            let n = counts
                .iter()
                .find(|(x, _)| x == k)
                .map_or(1, |c| c.1)
                .max(1);
            let avg = v / n as f64;
            dict([
                ("speaker", k.clone()),
                ("average", Py::Float(pycompat::round_float(avg, 3))),
                ("emoji", s(sentiment_emoji(Some(avg)))),
            ])
        })
        .collect();
    tally.sort_by_key(|(_, v)| std::cmp::Reverse(v.iter().map(|(_, n)| n).sum::<i64>()));
    let mentioned: Vec<Py> = tally
        .into_iter()
        .map(|(k, mut v)| {
            v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            dict([
                ("kind", s(k.clone())),
                ("label", s(kind_label(&k))),
                ("emoji", s(kind_emoji(&k))),
                (
                    "items",
                    Py::List(
                        v.into_iter()
                            .take(15)
                            .map(|(t, n)| dict([("text", s(t)), ("count", int(n))]))
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();
    emotions.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    sounds.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let listened = lines.iter().any(|l| at(l, "emotion").truthy());
    Ok(dict([
        ("lines", Py::List(lines.into_iter().map(Py::Dict).collect())),
        ("average", average),
        ("by_speaker", Py::List(by_speaker)),
        ("mentioned", Py::List(mentioned)),
        (
            "emotions",
            Py::List(
                emotions
                    .into_iter()
                    .map(|(k, n)| {
                        dict([
                            ("emotion", s(k.clone())),
                            ("emoji", s(emotion_emoji(&k))),
                            ("lines", int(n)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "sounds",
            Py::List(
                sounds
                    .into_iter()
                    .map(|(k, n)| {
                        dict([
                            ("event", s(k.clone())),
                            ("emoji", s(event_emoji(&k))),
                            ("lines", int(n)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("listened", Py::Bool(listened)),
        ("sensevoice", Py::Bool(sensevoice_ready(home))),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_alone_is_a_plain_word() {
        assert!(is_plain_word("Mother") && is_plain_word("Party") && is_plain_word("cousin"));
        assert!(!is_plain_word("Aunt Rosa") && !is_plain_word("Peter") && !is_plain_word(""));
        assert!(!is_plain_word("Party of Five"));
    }

    #[test]
    fn every_pattern_compiles() {
        for rx in [
            &*MONEY,
            &*DATE,
            &*TIME,
            &*PHONE,
            &*EMAIL,
            &*LINK,
            &*NUMBER,
            &*PLACE,
            &*FAMILY,
            &*HONORIFIC,
            &*TITLED,
            &*OCCASION,
        ] {
            assert!(rx.is_some());
        }
    }
}

#[cfg(test)]
mod long {
    use super::*;

    /// What's said far into a long text is found too.
    #[test]
    fn far_into_a_long_text() {
        for n in [500, 2_000, 10_000] {
            let text = format!(
                "{}on 12 June 2024 at 5 pm in London for £500",
                "and so ".repeat(n)
            );
            let kinds: Vec<String> = mentions(&text, &["Sara".into()])
                .iter()
                .map(|m| crate::py::get_or_none(m, "kind").to_str())
                .collect();
            assert_eq!(kinds, ["date", "number", "time", "place", "money"], "{n}");
        }
    }
}
