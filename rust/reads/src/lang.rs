//! Languages as BCP-47 tags (ADR-121): every resource's `language` (its own, the native one) and `translations`
//! (the languages it has been translated into) are tags like `en`, `ur`, `ur-Latn` (Urdu written in Latin
//! letters, "Roman Urdu"), `pa-Guru`, `zh-Hant` or `en-GB`: language in lower case (two letters where ISO 639-1 has
//! one, else three), script in title case, region in upper case. `mul` is several languages at once.
//!
//! - [`tag`] makes any label Fusion has stored or been given into a tag: the transcripts' older labels
//!   (`english`, `roman-urdu`, `mixed`), Whisper's language names and codes, ISO 639-2 and 639-3 codes, locale forms
//!   like `en_US`, and tags in any case. None for what isn't a language (`unknown`, `und`, rubbish).
//! - [`name`] says a tag in English ("Urdu (Latin script)").
//! - [`detect`] finds the language of a text on this computer: Roman Urdu by the transcripts' own word lists, every
//!   other language by whatlang (a pure-Rust detector of 69 languages; nothing downloads).

use crate::text::{ENGLISH_WORDS, ROMAN_URDU_SHARE_MIN, ROMAN_URDU_WORDS};

/// (ISO 639-1 code or "", ISO 639-3 and 639-2 codes, English name, default script).
const LANGUAGES: &[(&str, &[&str], &str, &str)] = &[
    ("af", &["afr"], "Afrikaans", "Latn"),
    ("ak", &["aka"], "Akan", "Latn"),
    ("am", &["amh"], "Amharic", "Ethi"),
    ("ar", &["ara", "arb"], "Arabic", "Arab"),
    ("as", &["asm"], "Assamese", "Beng"),
    ("az", &["aze", "azj"], "Azerbaijani", "Latn"),
    ("ba", &["bak"], "Bashkir", "Cyrl"),
    ("be", &["bel"], "Belarusian", "Cyrl"),
    ("bg", &["bul"], "Bulgarian", "Cyrl"),
    ("bn", &["ben"], "Bengali", "Beng"),
    ("bo", &["bod", "tib"], "Tibetan", "Tibt"),
    ("br", &["bre"], "Breton", "Latn"),
    ("bs", &["bos"], "Bosnian", "Latn"),
    ("ca", &["cat"], "Catalan", "Latn"),
    ("cs", &["ces", "cze"], "Czech", "Latn"),
    ("cy", &["cym", "wel"], "Welsh", "Latn"),
    ("da", &["dan"], "Danish", "Latn"),
    ("de", &["deu", "ger"], "German", "Latn"),
    ("el", &["ell", "gre"], "Greek", "Grek"),
    ("en", &["eng"], "English", "Latn"),
    ("eo", &["epo"], "Esperanto", "Latn"),
    ("es", &["spa"], "Spanish", "Latn"),
    ("et", &["est", "ekk"], "Estonian", "Latn"),
    ("eu", &["eus", "baq"], "Basque", "Latn"),
    ("fa", &["fas", "per", "pes"], "Persian", "Arab"),
    ("fi", &["fin"], "Finnish", "Latn"),
    ("fo", &["fao"], "Faroese", "Latn"),
    ("fr", &["fra", "fre"], "French", "Latn"),
    ("gl", &["glg"], "Galician", "Latn"),
    ("gu", &["guj"], "Gujarati", "Gujr"),
    ("ha", &["hau"], "Hausa", "Latn"),
    ("he", &["heb"], "Hebrew", "Hebr"),
    ("hi", &["hin"], "Hindi", "Deva"),
    ("hr", &["hrv"], "Croatian", "Latn"),
    ("ht", &["hat"], "Haitian Creole", "Latn"),
    ("hu", &["hun"], "Hungarian", "Latn"),
    ("hy", &["hye", "arm"], "Armenian", "Armn"),
    ("id", &["ind"], "Indonesian", "Latn"),
    ("is", &["isl", "ice"], "Icelandic", "Latn"),
    ("it", &["ita"], "Italian", "Latn"),
    ("ja", &["jpn"], "Japanese", "Jpan"),
    ("jv", &["jav"], "Javanese", "Latn"),
    ("ka", &["kat", "geo"], "Georgian", "Geor"),
    ("kk", &["kaz"], "Kazakh", "Cyrl"),
    ("km", &["khm"], "Khmer", "Khmr"),
    ("kn", &["kan"], "Kannada", "Knda"),
    ("ko", &["kor"], "Korean", "Kore"),
    ("la", &["lat"], "Latin", "Latn"),
    ("lb", &["ltz"], "Luxembourgish", "Latn"),
    ("ln", &["lin"], "Lingala", "Latn"),
    ("lo", &["lao"], "Lao", "Laoo"),
    ("lt", &["lit"], "Lithuanian", "Latn"),
    ("lv", &["lav", "lvs"], "Latvian", "Latn"),
    ("mg", &["mlg"], "Malagasy", "Latn"),
    ("mi", &["mri", "mao"], "Māori", "Latn"),
    ("mk", &["mkd", "mac"], "Macedonian", "Cyrl"),
    ("ml", &["mal"], "Malayalam", "Mlym"),
    ("mn", &["mon", "khk"], "Mongolian", "Cyrl"),
    ("mr", &["mar"], "Marathi", "Deva"),
    ("ms", &["msa", "may", "zsm"], "Malay", "Latn"),
    ("mt", &["mlt"], "Maltese", "Latn"),
    ("my", &["mya", "bur"], "Burmese", "Mymr"),
    ("nb", &["nob"], "Norwegian Bokmål", "Latn"),
    ("ne", &["nep", "npi"], "Nepali", "Deva"),
    ("nl", &["nld", "dut"], "Dutch", "Latn"),
    ("nn", &["nno"], "Norwegian Nynorsk", "Latn"),
    ("no", &["nor"], "Norwegian", "Latn"),
    ("oc", &["oci"], "Occitan", "Latn"),
    ("or", &["ori", "ory"], "Odia", "Orya"),
    ("pa", &["pan"], "Punjabi", "Guru"),
    ("pl", &["pol"], "Polish", "Latn"),
    ("ps", &["pus", "pbt"], "Pashto", "Arab"),
    ("pt", &["por"], "Portuguese", "Latn"),
    ("ro", &["ron", "rum"], "Romanian", "Latn"),
    ("ru", &["rus"], "Russian", "Cyrl"),
    ("sa", &["san"], "Sanskrit", "Deva"),
    ("sd", &["snd"], "Sindhi", "Arab"),
    ("si", &["sin"], "Sinhala", "Sinh"),
    ("sk", &["slk", "slo"], "Slovak", "Latn"),
    ("sl", &["slv"], "Slovenian", "Latn"),
    ("sn", &["sna"], "Shona", "Latn"),
    ("so", &["som"], "Somali", "Latn"),
    ("sq", &["sqi", "alb", "als"], "Albanian", "Latn"),
    ("sr", &["srp"], "Serbian", "Cyrl"),
    ("su", &["sun"], "Sundanese", "Latn"),
    ("sv", &["swe"], "Swedish", "Latn"),
    ("sw", &["swa", "swh"], "Swahili", "Latn"),
    ("ta", &["tam"], "Tamil", "Taml"),
    ("te", &["tel"], "Telugu", "Telu"),
    ("tg", &["tgk"], "Tajik", "Cyrl"),
    ("th", &["tha"], "Thai", "Thai"),
    ("tk", &["tuk"], "Turkmen", "Latn"),
    ("tl", &["tgl", "fil"], "Tagalog", "Latn"),
    ("tr", &["tur"], "Turkish", "Latn"),
    ("tt", &["tat"], "Tatar", "Cyrl"),
    ("uk", &["ukr"], "Ukrainian", "Cyrl"),
    ("ur", &["urd"], "Urdu", "Arab"),
    ("uz", &["uzb", "uzn"], "Uzbek", "Latn"),
    ("vi", &["vie"], "Vietnamese", "Latn"),
    ("yi", &["yid", "ydd"], "Yiddish", "Hebr"),
    ("yo", &["yor"], "Yoruba", "Latn"),
    ("zh", &["zho", "chi", "cmn"], "Chinese", "Hani"),
    ("zu", &["zul"], "Zulu", "Latn"),
    ("", &["yue"], "Cantonese", "Hani"),
    ("", &["haw"], "Hawaiian", "Latn"),
    ("", &["pnb"], "Western Punjabi", "Arab"),
    ("", &["skr"], "Saraiki", "Arab"),
    ("", &["mul"], "Several languages", ""),
];

/// Other names Fusion has met for these languages (Whisper's among them), lower case.
const ALSO: &[(&str, &str)] = &[
    ("roman-urdu", "ur-Latn"),
    ("roman urdu", "ur-Latn"),
    ("mixed", "mul"),
    ("multiple", "mul"),
    ("several languages", "mul"),
    ("panjabi", "pa"),
    ("shahmukhi", "pa-Arab"),
    ("pushto", "ps"),
    ("farsi", "fa"),
    ("mandarin", "zh"),
    ("castilian", "es"),
    ("valencian", "ca"),
    ("flemish", "nl"),
    ("letzeburgesch", "lb"),
    ("moldavian", "ro"),
    ("moldovan", "ro"),
    ("sinhalese", "si"),
    ("myanmar", "my"),
    ("haitian", "ht"),
    ("bokmal", "nb"),
    ("maori", "mi"),
    ("filipino", "tl"),
    ("hinglish", "hi-Latn"),
];

const SCRIPTS: &[(&str, &str)] = &[
    ("Arab", "Arabic script"),
    ("Armn", "Armenian script"),
    ("Beng", "Bengali script"),
    ("Cyrl", "Cyrillic"),
    ("Deva", "Devanagari"),
    ("Ethi", "Ethiopic script"),
    ("Geor", "Georgian script"),
    ("Grek", "Greek script"),
    ("Gujr", "Gujarati script"),
    ("Guru", "Gurmukhi"),
    ("Hani", "Han characters"),
    ("Hans", "Simplified"),
    ("Hant", "Traditional"),
    ("Hebr", "Hebrew script"),
    ("Jpan", "Japanese script"),
    ("Khmr", "Khmer script"),
    ("Knda", "Kannada script"),
    ("Kore", "Korean script"),
    ("Laoo", "Lao script"),
    ("Latn", "Latin script"),
    ("Mlym", "Malayalam script"),
    ("Mymr", "Myanmar script"),
    ("Orya", "Odia script"),
    ("Sinh", "Sinhala script"),
    ("Taml", "Tamil script"),
    ("Telu", "Telugu script"),
    ("Thai", "Thai script"),
    ("Tibt", "Tibetan script"),
];

const REGIONS: &[(&str, &str)] = &[
    ("AE", "United Arab Emirates"),
    ("AU", "Australia"),
    ("BR", "Brazil"),
    ("CA", "Canada"),
    ("CN", "China"),
    ("DE", "Germany"),
    ("ES", "Spain"),
    ("FR", "France"),
    ("GB", "United Kingdom"),
    ("HK", "Hong Kong"),
    ("IE", "Ireland"),
    ("IN", "India"),
    ("MX", "Mexico"),
    ("NZ", "New Zealand"),
    ("PK", "Pakistan"),
    ("PT", "Portugal"),
    ("SA", "Saudi Arabia"),
    ("TW", "Taiwan"),
    ("US", "United States"),
    ("ZA", "South Africa"),
    ("419", "Latin America"),
];

fn find(
    code: &str,
) -> Option<&'static (
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static str,
)> {
    LANGUAGES
        .iter()
        .find(|(two, three, _, _)| *two == code || three.contains(&code))
}

/// The language subtag for a code or an English name: two letters where there are two, else three.
fn language_code(word: &str) -> Option<&'static str> {
    let w = word.to_ascii_lowercase();
    if let Some((two, three, _, _)) = find(&w) {
        return Some(if two.is_empty() { three[0] } else { two });
    }
    LANGUAGES
        .iter()
        .find(|(_, _, name, _)| name.eq_ignore_ascii_case(&w))
        .map(|(two, three, _, _)| if two.is_empty() { three[0] } else { *two })
}

/// Any label as a BCP-47 tag (see the module's words), or None when it isn't a language.
pub fn tag(label: &str) -> Option<String> {
    let raw = label.trim();
    if raw.is_empty() || raw.len() > 40 {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "und" | "unknown" | "none" | "null" | "zxx" | "?"
    ) {
        return None;
    }
    if let Some((_, t)) = ALSO.iter().find(|(k, _)| *k == lower) {
        return Some((*t).to_string());
    }
    if let Some(code) = language_code(&lower) {
        return Some(code.to_string());
    }
    let parts: Vec<&str> = raw.split(['-', '_']).filter(|p| !p.is_empty()).collect();
    let (first, rest) = parts.split_first()?;
    if !(2..=8).contains(&first.len()) || !first.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let lang = match language_code(first) {
        Some(c) => c.to_string(),
        None if first.len() <= 3 => first.to_ascii_lowercase(),
        None => return None,
    };
    let mut out = vec![lang];
    for p in rest {
        let ok = p.chars().all(|c| c.is_ascii_alphanumeric()) && p.len() <= 8;
        if !ok {
            return None;
        }
        out.push(
            if p.len() == 4 && p.chars().all(|c| c.is_ascii_alphabetic()) {
                let mut c = p.chars();
                c.next().map_or(String::new(), |f| {
                    f.to_ascii_uppercase().to_string() + &c.as_str().to_ascii_lowercase()
                })
            } else if p.len() == 2 || (p.len() == 3 && p.chars().all(|c| c.is_ascii_digit())) {
                p.to_ascii_uppercase()
            } else {
                p.to_ascii_lowercase()
            },
        );
    }
    Some(out.join("-"))
}

/// Whether a stored value is a tag as [`tag`] writes it.
pub fn is_tag(value: &str) -> bool {
    tag(value).as_deref() == Some(value)
}

/// A tag said in English: "Urdu (Latin script)", "English (United Kingdom)", "Several languages". A language this
/// build doesn't know is said as its tag.
pub fn name(t: &str) -> String {
    let mut parts = t.split('-');
    let lang = parts.next().unwrap_or_default();
    let base = find(lang).map_or_else(|| t.to_string(), |(_, _, n, _)| (*n).to_string());
    if find(lang).is_none() {
        return base;
    }
    let extra: Vec<String> = parts
        .map(|p| {
            SCRIPTS
                .iter()
                .chain(REGIONS)
                .find(|(k, _)| *k == p)
                .map_or_else(|| p.to_string(), |(_, v)| (*v).to_string())
        })
        .collect();
    if extra.is_empty() {
        base
    } else {
        format!("{base} ({})", extra.join(", "))
    }
}

/// A text's language as [`detect`] found it.
#[derive(Debug, Clone, PartialEq)]
pub struct Detected {
    /// The BCP-47 tag.
    pub tag: String,
    /// 0 to 1.
    pub confidence: f64,
    /// Which detector said so: `roman-urdu` (the word lists) or `whatlang`.
    pub by: &'static str,
}

/// The most text a detection reads: plenty to tell, and quick.
pub const READ_AT_MOST: usize = 20_000;
/// Fewer letters than this and nothing is said.
pub const LETTERS_AT_LEAST: usize = 20;

fn whatlang_script(s: whatlang::Script) -> &'static str {
    use whatlang::Script as S;
    match s {
        S::Latin => "Latn",
        S::Cyrillic => "Cyrl",
        S::Arabic => "Arab",
        S::Devanagari => "Deva",
        S::Hiragana | S::Katakana => "Jpan",
        S::Ethiopic => "Ethi",
        S::Hebrew => "Hebr",
        S::Bengali => "Beng",
        S::Georgian => "Geor",
        S::Mandarin => "Hani",
        S::Hangul => "Kore",
        S::Greek => "Grek",
        S::Kannada => "Knda",
        S::Tamil => "Taml",
        S::Thai => "Thai",
        S::Gujarati => "Gujr",
        S::Gurmukhi => "Guru",
        S::Telugu => "Telu",
        S::Malayalam => "Mlym",
        S::Oriya => "Orya",
        S::Myanmar => "Mymr",
        S::Sinhala => "Sinh",
        S::Khmer => "Khmr",
        S::Armenian => "Armn",
    }
}

/// The share of a text's known words that are Roman Urdu, and how many known words it has.
fn roman_urdu(text: &str) -> (f64, usize) {
    let lower = text.to_lowercase();
    let (mut ur, mut en) = (0usize, 0usize);
    for w in lower
        .split(|c: char| !c.is_ascii_lowercase())
        .filter(|w| !w.is_empty())
    {
        ur += usize::from(ROMAN_URDU_WORDS.contains(w));
        en += usize::from(ENGLISH_WORDS.contains(w));
    }
    let hits = ur + en;
    (
        if hits == 0 {
            0.0
        } else {
            ur as f64 / hits as f64
        },
        hits,
    )
}

/// A text's language, found here and now; None when there's too little text to tell.
pub fn detect(text: &str) -> Option<Detected> {
    let cut: String = text.chars().take(READ_AT_MOST).collect();
    if cut.chars().filter(|c| c.is_alphabetic()).count() < LETTERS_AT_LEAST {
        return None;
    }
    // Urdu (and Punjabi, Hindi) written in Latin letters: whatlang reads it as some Latin-script language
    let (share, hits) = roman_urdu(&cut);
    if hits >= 6 && share >= ROMAN_URDU_SHARE_MIN {
        return Some(Detected {
            tag: "ur-Latn".into(),
            confidence: share.min(0.99),
            by: "roman-urdu",
        });
    }
    let info = whatlang::detect(&cut)?;
    let code = info.lang().code();
    let lang = language_code(code).unwrap_or(code);
    let script = whatlang_script(info.script());
    let default = find(lang).map_or("", |(_, _, _, s)| *s);
    let t = match (lang, script) {
        ("zh", _) | ("ja", _) | ("ko", _) => lang.to_string(),
        (_, s) if !default.is_empty() && s != default => format!("{lang}-{s}"),
        _ => lang.to_string(),
    };
    Some(Detected {
        tag: t,
        confidence: (info.confidence() * 1000.0).round() / 1000.0,
        by: "whatlang",
    })
}

/// A transcript's language label: `label`, what [`crate::text::language_probe`] made of it, unless hardly any of its
/// words are English or Roman Urdu and it's plainly another language. Then it's that language's name (`spanish`),
/// which [`tag`] reads.
pub fn of_transcript(texts: &[String], label: &str) -> String {
    let text = texts.join(" ");
    let words = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .count();
    let (_, hits) = roman_urdu(&text);
    if hits * 5 >= words {
        return label.to_string();
    }
    // (Roman Urdu spelled its own way looks like some other language: that one has to be sure)
    let sure = if matches!(label, "unknown" | "english") {
        0.7
    } else {
        0.9
    };
    let Some(found) = detect(&text).filter(|d| d.confidence >= sure) else {
        return label.to_string();
    };
    let said = name(&found.tag).to_lowercase();
    if tag(&said).as_deref() == Some(found.tag.as_str()) {
        said
    } else {
        found.tag
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transcript_in_another_language_says_which() {
        let label = |t: &str| {
            let texts = vec![t.to_string()];
            of_transcript(&texts, crate::text::language_probe(&texts).0)
        };
        // Spanish has words that English has too (a, he, me), enough of them to have read as English
        let spanish = "La mayoría de los alimentos que ingerimos son plantas. Voy a ir a la casa de mi hermano, he visto \
                       a mi madre y me dijo que no iba a venir. Le he pedido a Juan que me ayude a pintar la cocina.";
        assert_eq!(label(&spanish.repeat(3)), "spanish");
        assert_eq!(
            label(
                "نتیجے کے طور پر کسی رکاوٹ پر قابو پانے کے لیے مل کر کام کرنے والی کسی تنظیم کا عمل بہت اہم ہے۔"
            ),
            "urdu"
        );
        assert_eq!(
            label(
                &"We were going to the shop and then it was so cold that they just went home. "
                    .repeat(3)
            ),
            "english"
        );
        assert_eq!(
            label(&"main ghar ja raha hun aur tum kya kar rahe ho, woh nahi aaya kyunki baad mein kaam tha. ".repeat(3)),
            "roman-urdu"
        );
        assert_eq!(label("ok"), "unknown");
    }

    #[test]
    fn labels_become_tags() {
        let cases = [
            ("english", Some("en")),
            ("English", Some("en")),
            ("roman-urdu", Some("ur-Latn")),
            ("urdu", Some("ur")),
            ("mixed", Some("mul")),
            ("unknown", None),
            ("und", None),
            ("", None),
            ("en_us", Some("en-US")),
            ("EN-gb", Some("en-GB")),
            ("eng", Some("en")),
            ("ger", Some("de")),
            ("zh-hant-tw", Some("zh-Hant-TW")),
            ("pan", Some("pa")),
            ("pa-arab", Some("pa-Arab")),
            ("pnb", Some("pnb")),
            ("es-419", Some("es-419")),
            ("punjabi", Some("pa")),
            ("haitian creole", Some("ht")),
            ("not a language at all", None),
            ("x!", None),
        ];
        for (label, want) in cases {
            assert_eq!(tag(label).as_deref(), want, "{label}");
        }
        assert!(is_tag("ur-Latn"));
        assert!(!is_tag("english"));
    }

    #[test]
    fn tags_are_said_in_english() {
        assert_eq!(name("ur-Latn"), "Urdu (Latin script)");
        assert_eq!(name("en-GB"), "English (United Kingdom)");
        assert_eq!(name("mul"), "Several languages");
        assert_eq!(name("pa"), "Punjabi");
        assert_eq!(name("qaa"), "qaa");
    }

    #[test]
    fn texts_are_told_apart() {
        let en = "The meeting moved to Thursday because most of the team will be travelling on Wednesday morning.";
        assert_eq!(detect(en).map(|d| d.tag), Some("en".into()));
        let fr = "La réunion a été déplacée à jeudi parce que la plupart de l'équipe voyagera mercredi matin.";
        assert_eq!(detect(fr).map(|d| d.tag), Some("fr".into()));
        let ur = "یہ میٹنگ جمعرات کو ہوگی کیونکہ زیادہ تر لوگ بدھ کی صبح سفر کر رہے ہوں گے اور واپس نہیں آئیں گے";
        assert_eq!(detect(ur).map(|d| d.tag), Some("ur".into()));
        let roman = "yaar main kal ghar aaunga lekin abhi bahut kaam hai, tum bhi aa jao phir baat karte hain";
        let d = detect(roman);
        assert_eq!(d.as_ref().map(|d| d.tag.as_str()), Some("ur-Latn"));
        assert_eq!(d.map(|d| d.by), Some("roman-urdu"));
        let ru = "Встреча перенесена на четверг, потому что большая часть команды будет в пути в среду утром.";
        assert_eq!(detect(ru).map(|d| d.tag), Some("ru".into()));
        assert_eq!(detect("ok 12"), None);
    }
}
