//! What a label says, whoever wrote it: the cat a detector boxes in a photo, CLIP's `cat` and the `Meow` of a
//! recording are one thing, so one answer settles them all.

/// What a find is about, and so how it's asked.
pub const TOPICS: [&str; 10] = [
    "things",
    "actions",
    "sounds",
    "places",
    "dates",
    "gender",
    "feelings",
    "facts",
    "questions",
    "descriptions",
];

/// How a node's results are taken: the derivative's kind, the topic its labels are about, and the confidence that
/// counts as half sure (every node has a scale of its own; [`sure`] puts them on one).
pub struct Source {
    pub kind: &'static str,
    pub topic: &'static str,
    pub floor: f64,
    pub heard: bool,
}

const fn src(kind: &'static str, topic: &'static str, floor: f64, heard: bool) -> Source {
    Source {
        kind,
        topic,
        floor,
        heard,
    }
}

pub const SOURCES: &[Source] = &[
    // image.detect, image.find, a plugin's
    src("objects", "things", 0.5, false),
    src("found", "things", 0.5, false),
    src("detections", "things", 0.5, false),
    // image.embed (CLIP's share among 68 subjects), sound.embed (CLAP's among 38), sound.classify (YAMNet)
    src("tags", "things", 0.3, false),
    src("sounds", "sounds", 0.4, true),
    src("sound_classes", "sounds", 0.4, true),
    // see.happening
    src("actions-seen", "actions", 0.4, false),
    src("places-seen", "places", 0.4, false),
    // text.dates, people.look, people.sound
    src("dates-said", "dates", 0.5, false),
    src("looks", "gender", 0.5, false),
    src("voices-told", "gender", 0.5, true),
    // image.caption, image.describe
    src("caption", "descriptions", 0.5, false),
];

pub fn source(kind: &str) -> Option<&'static Source> {
    SOURCES.iter().find(|s| s.kind == kind)
}

/// A node's confidence on the scale every node shares: 0.5 at its floor, 1 when it's certain. None: under the floor,
/// where a find isn't worth a question. A node that doesn't say is taken as half sure.
pub fn sure(conf: Option<f64>, floor: f64) -> Option<f64> {
    let Some(c) = conf else { return Some(0.5) };
    if !c.is_finite() || c < floor {
        return None;
    }
    let s = 0.5 + 0.5 * (c.min(1.0) - floor) / (1.0 - floor).max(1e-6);
    Some((s * 1000.0).round() / 1000.0)
}

/// Labels that say the same thing as another: (the labels, their one name). The name is what's asked.
const SAME: &[(&[&str], &str)] = &[
    (&["people", "group photo", "crowd"], "person"),
    (
        &[
            "bark",
            "yip",
            "bow-wow",
            "growling",
            "whimper (dog)",
            "dog barking",
            "howl",
        ],
        "dog",
    ),
    (&["purr", "meow", "caterwaul"], "cat"),
    (
        &[
            "birds",
            "bird vocalization, bird call, bird song",
            "chirp, tweet",
            "squawk",
            "bird flight, flapping wings",
        ],
        "bird",
    ),
    (&["neigh, whinny", "clip-clop"], "horse"),
    (&["cattle, bovinae", "moo"], "cow"),
    (&["bleat"], "sheep"),
    (
        &[
            "rooster",
            "chicken, rooster",
            "cluck",
            "crowing, cock-a-doodle-doo",
            "fowl",
        ],
        "chicken",
    ),
    (&["oink"], "pig"),
    (&["quack"], "duck"),
    (&["car passing by"], "car"),
    (
        &[
            "rail transport",
            "train whistle",
            "train horn",
            "railroad car, train wagon",
        ],
        "train",
    ),
    (
        &[
            "plane",
            "aeroplane",
            "aircraft",
            "fixed-wing aircraft, airplane",
        ],
        "airplane",
    ),
    (
        &["boat, water vehicle", "motorboat, speedboat", "ship"],
        "boat",
    ),
    (&["phone", "cell phone"], "phone"),
    (&["computer"], "laptop"),
    (
        &[
            "musical instrument",
            "pop music",
            "rock music",
            "background music",
            "song",
        ],
        "music",
    ),
    (&["choir", "vocal music", "a capella"], "singing"),
    (&["conversation", "narration, monologue"], "speech"),
    (&["clapping"], "applause"),
    (&["electric guitar", "acoustic guitar", "strum"], "guitar"),
    (&["electric piano", "keyboard (musical)"], "piano"),
    (&["drum", "drum kit", "snare drum", "bass drum"], "drums"),
    (
        &["chatter", "hubbub, speech noise, speech babble"],
        "crowd noise",
    ),
    (&["walk, footsteps"], "footsteps"),
    (&["vehicle horn, car horn, honking", "toot"], "car horn"),
    (
        &[
            "police car (siren)",
            "ambulance (siren)",
            "fire engine, fire truck (siren)",
            "emergency vehicle",
            "civil defense siren",
        ],
        "siren",
    ),
    (&["traffic noise, roadway noise"], "traffic"),
    (&["raindrop", "rain on surface"], "rain"),
    (&["thunderstorm"], "thunder"),
    (&["wind noise (microphone)"], "wind"),
    (&["ocean", "waves, surf"], "waves"),
    (&["stream", "water tap, faucet"], "water"),
    (&["computer keyboard", "typewriter"], "typing"),
    (
        &["telephone", "telephone bell ringing", "ringtone"],
        "phone ringing",
    ),
    (&["knock"], "knocking"),
    (
        &["alarm clock", "smoke detector, smoke alarm", "fire alarm"],
        "alarm",
    ),
    (&["beep, bleep"], "beep"),
    (&["tick", "tick-tock"], "clock"),
    (&["dishes, pots, and pans", "cutlery, silverware"], "dishes"),
    (&["frying (food)", "sizzle"], "cooking"),
    (&["shatter"], "glass breaking"),
    (&["firecracker"], "fireworks"),
    (
        &[
            "medium engine (mid frequency)",
            "heavy engine (low frequency)",
            "idling",
        ],
        "engine",
    ),
];

/// Heard or seen, these are the thing itself: a dog barking is a dog.
const THINGS_HEARD: &[&str] = &[
    "dog",
    "cat",
    "bird",
    "horse",
    "cow",
    "sheep",
    "chicken",
    "pig",
    "goat",
    "duck",
    "car",
    "bus",
    "train",
    "truck",
    "motorcycle",
    "airplane",
    "helicopter",
    "boat",
    "bicycle",
    "animal",
];

/// Subjects CLIP tags a picture with that are a kind of place.
const PLACES: &[&str] = &[
    "classroom",
    "restaurant",
    "kitchen",
    "beach",
    "sea",
    "mountains",
    "forest",
    "garden",
    "desert",
    "city",
    "room",
    "mosque",
    "church",
    "road",
    "house",
    "building",
];

/// Labels nobody needs to be asked about: what the sound or the picture is like, not what's in it.
const NEVER: &[&str] = &[
    "silence",
    "noise",
    "environmental noise",
    "static",
    "mains hum",
    "distortion",
    "sidetone",
    "cacophony",
    "white noise",
    "pink noise",
    "throbbing",
    "vibration",
    "reverberation",
    "echo",
    "sine wave",
    "harmonic",
    "chirp tone",
    "sound effect",
    "pulse",
    "inside, small room",
    "inside, large room or hall",
    "inside, public space",
    "outside, urban or manmade",
    "outside, rural or natural",
    "field recording",
    "effects unit",
    "chorus effect",
    "mechanisms",
    "tools",
    "text",
    "document",
    "screenshot",
    "phone screenshot",
    "night",
    "sky",
    "vehicle",
    "motor vehicle (road)",
    "domestic animals, pets",
    "wild animals",
    "livestock, farm animals, working animals",
    "canidae, dogs, wolves",
    "speech synthesizer",
    "electronic tuner",
    "liquid",
    "wood",
    "hands",
];

/// A label's topic and its one name; None when it isn't asked about.
pub fn of(topic: &'static str, label: &str) -> Option<(&'static str, String)> {
    let l = pycompat::lower(
        label
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim(),
    );
    if l.is_empty() {
        return None;
    }
    // words someone wrote or a model did are themselves
    if !matches!(topic, "things" | "sounds" | "places" | "actions") {
        return Some((topic, l));
    }
    if NEVER.contains(&l.as_str()) {
        return None;
    }
    let one = SAME
        .iter()
        .find(|(from, _)| from.contains(&l.as_str()))
        .map_or(l, |(_, to)| (*to).to_string());
    let topic = match topic {
        "sounds" if THINGS_HEARD.contains(&one.as_str()) => "things",
        "things" if PLACES.contains(&one.as_str()) => "places",
        t => t,
    };
    Some((topic, one))
}

/// Names that take no "a": there's more than one of them, or they can't be counted.
const NO_ARTICLE: &[&str] = &[
    "food",
    "snow",
    "flowers",
    "shoes",
    "clothes",
    "furniture",
    "money",
    "mountains",
    "handwriting",
    "skis",
    "scissors",
    "broccoli",
    "sport",
    "headphones",
    "glasses",
    "grass",
    "luggage",
    "jewellery",
];

/// `a dog`, `an umbrella`, `flowers`.
pub fn a(name: &str) -> String {
    if NO_ARTICLE.contains(&name) {
        return name.to_string();
    }
    // (said "yoo": a uniform)
    let vowel = name.starts_with(['a', 'e', 'i', 'o', 'u'])
        && !["uni", "use", "eur", "one"]
            .iter()
            .any(|p| name.starts_with(p));
    format!("{} {name}", if vowel { "an" } else { "a" })
}

/// Sounds of one thing, which say "a": the sound of an alarm, but of rain.
const ONE_OF: &[&str] = &[
    "alarm",
    "siren",
    "car horn",
    "beep",
    "clock",
    "engine",
    "phone ringing",
    "guitar",
    "piano",
    "bell",
    "door",
    "doorbell",
    "baby crying",
    "vacuum cleaner",
    "chainsaw",
    "whistle",
    "violin",
    "flute",
    "trumpet",
    "gunshot",
    "bee",
];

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

/// A date as people write it: `2024-06-12` is `12 June 2024`, `--06-12` (no year said) `12 June`, `2024-06` `June
/// 2024`; `15:30` stays.
pub fn date(key: &str) -> String {
    let month = |m: &str| {
        m.parse::<usize>()
            .ok()
            .and_then(|m| MONTHS.get(m.wrapping_sub(1)))
            .copied()
    };
    let day = |d: &str| d.parse::<u32>().ok();
    let parts: Vec<&str> = key.trim_start_matches("--").split('-').collect();
    let said = match (key.starts_with("--"), parts.as_slice()) {
        (true, [m, d]) => month(m).zip(day(d)).map(|(m, d)| format!("{d} {m}")),
        (false, [y, m, d]) => month(m).zip(day(d)).map(|(m, d)| format!("{d} {m} {y}")),
        (false, [y, m]) => month(m).map(|m| format!("{m} {y}")),
        _ => None,
    };
    said.unwrap_or_else(|| key.to_string())
}

/// A sound's name as people would say it: the sound model's own list has "bee, wasp, etc." and "filing (rasp)".
pub fn plain(name: &str) -> &str {
    let end = name.find([',', '(']).unwrap_or(name.len());
    let short = name[..end].trim();
    if short.is_empty() { name } else { short }
}

/// The question about a group, over a clip that's seen, heard or read. `name`: the person's, where it's about one.
pub fn question(topic: &str, concept: &str, clip: &str, name: Option<&str>) -> String {
    let heard = clip == "sound";
    let concept = if topic == "sounds" {
        plain(concept)
    } else {
        concept
    };
    match topic {
        "things" if heard => format!("Can you hear {}?", a(concept)),
        "things" | "places" => format!("Is this {}?", a(concept)),
        "sounds" if ONE_OF.contains(&concept) => format!("Is this the sound of {}?", a(concept)),
        "sounds" => format!("Is this the sound of {concept}?"),
        "actions" => format!("Is someone {concept} here?"),
        // ("tomorrow" doesn't say the day it means)
        "dates" if !concept.contains(':') => format!("Is this about {}?", date(concept)),
        "dates" => format!("Does this say {concept}?"),
        "gender" => match name {
            Some(n) => format!("Is {n} {}?", a(concept)),
            None if heard => format!("Is this {}'s voice?", a(concept)),
            None => format!("Is this {}?", a(concept)),
        },
        "feelings" if heard => format!("Does this voice sound {concept}?"),
        "feelings" => format!("Does this face look {concept}?"),
        "facts" => "Is this right?".into(),
        "questions" => "Is this answer right?".into(),
        _ => "Does this describe it?".into(),
    }
}

/// One answer says it all: the finds of these groups are one and the same, so how sure the model was doesn't matter.
pub fn same_for_all(topic: &str, who: &str) -> bool {
    matches!(topic, "dates" | "facts" | "questions" | "descriptions")
        || (topic == "gender" && one_person(who))
}

/// Whose it is, is one person (not "someone in this file").
pub fn one_person(who: &str) -> bool {
    who.starts_with('v') || who.starts_with('g') || who.contains(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_of_one_thing_says_a() {
        assert_eq!(
            question("sounds", "alarm", "sound", None),
            "Is this the sound of an alarm?"
        );
        assert_eq!(
            question("sounds", "rain", "sound", None),
            "Is this the sound of rain?"
        );
    }

    #[test]
    fn seen_and_heard_are_one_thing() {
        let dog = Some(("things", "dog".to_string()));
        assert_eq!(of("things", "Dog"), dog);
        assert_eq!(of("sounds", "Bow-wow"), dog);
        assert_eq!(of("sounds", "dog barking"), dog);
        assert_eq!(of("things", "beach"), Some(("places", "beach".into())));
        assert_eq!(
            of("sounds", "Rain on surface"),
            Some(("sounds", "rain".into()))
        );
        assert_eq!(of("sounds", "Silence"), None);
        assert_eq!(of("facts", "Text"), Some(("facts", "text".into())));
    }

    #[test]
    fn a_label_is_in_one_group_only() {
        let mut seen = std::collections::BTreeSet::new();
        for (from, to) in SAME {
            for f in *from {
                assert!(seen.insert(*f), "{f} twice");
                assert_eq!(*f, pycompat::lower(f));
            }
            assert!(!NEVER.contains(to), "{to} is never asked about");
            // (a name that is itself another's label would never be reached)
            assert!(
                !SAME.iter().any(|(o, t)| t != to && o.contains(to)),
                "{to} goes on to another"
            );
        }
    }

    #[test]
    fn every_node_on_one_scale() {
        assert_eq!(sure(Some(0.4), 0.4), Some(0.5));
        assert_eq!(sure(Some(1.0), 0.4), Some(1.0));
        assert_eq!(sure(Some(0.7), 0.4), Some(0.75));
        assert_eq!(sure(Some(0.39), 0.4), None);
        assert_eq!(sure(None, 0.4), Some(0.5));
    }

    #[test]
    fn asked_in_plain_words() {
        assert_eq!(
            question("things", "umbrella", "picture", None),
            "Is this an umbrella?"
        );
        assert_eq!(
            question("things", "dog", "sound", None),
            "Can you hear a dog?"
        );
        assert_eq!(
            question("things", "flowers", "picture", None),
            "Is this flowers?"
        );
        assert_eq!(
            question("actions", "dancing", "video", None),
            "Is someone dancing here?"
        );
        assert_eq!(
            question("dates", "2024-06-12", "text", None),
            "Is this about 12 June 2024?"
        );
        assert_eq!(date("--06-12"), "12 June");
        assert_eq!(date("2024-06"), "June 2024");
        assert_eq!(date("15:30"), "15:30");
        assert_eq!(
            question("gender", "woman", "sound", Some("Anna")),
            "Is Anna a woman?"
        );
        assert_eq!(
            question("gender", "man", "sound", None),
            "Is this a man's voice?"
        );
    }
}
