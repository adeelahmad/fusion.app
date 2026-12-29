//! Which voice can read a text: one that knows its alphabet. An English voice given Urdu says nothing, or nonsense.

use crate::Voice;

/// The language a text's letters say it's in (ISO 639-1); None for Latin letters, which any Latin voice reads.
pub fn letters(text: &str) -> Option<&'static str> {
    let mut found: Vec<(&'static str, usize)> = Vec::new();
    let mut all = 0usize;
    let mut kana = false;
    // letters Urdu (and Punjabi in the same alphabet) has and Arabic hasn't
    let mut urdu = 0usize;
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        all += 1;
        let l = match c {
            '\u{0590}'..='\u{05ff}' => "he",
            '\u{0600}'..='\u{06ff}' | '\u{0750}'..='\u{077f}' | '\u{fb50}'..='\u{fdff}' => {
                if "ٹڈڑںےہھچپگکی".contains(c) {
                    urdu += 1;
                }
                "ar"
            }
            '\u{0900}'..='\u{097f}' => "hi",
            '\u{0980}'..='\u{09ff}' => "bn",
            '\u{0a00}'..='\u{0a7f}' => "pa",
            '\u{0a80}'..='\u{0aff}' => "gu",
            '\u{0b80}'..='\u{0bff}' => "ta",
            '\u{0c00}'..='\u{0c7f}' => "te",
            '\u{0c80}'..='\u{0cff}' => "kn",
            '\u{0d00}'..='\u{0d7f}' => "ml",
            '\u{0e00}'..='\u{0e7f}' => "th",
            '\u{0370}'..='\u{03ff}' => "el",
            '\u{0400}'..='\u{04ff}' => "ru",
            '\u{3040}'..='\u{30ff}' => {
                kana = true;
                "zh"
            }
            '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' => "zh",
            '\u{ac00}'..='\u{d7af}' | '\u{1100}'..='\u{11ff}' => "ko",
            _ => continue,
        };
        match found.iter_mut().find(|(x, _)| *x == l) {
            Some(x) => x.1 += 1,
            None => found.push((l, 1)),
        }
    }
    let (l, n) = found.into_iter().max_by_key(|(_, n)| *n)?;
    // a foreign word or two in an English answer doesn't change who reads it
    if n * 3 < all {
        return None;
    }
    Some(match l {
        "ar" if urdu * 12 > n => "ur",
        "zh" if kana => "ja",
        l => l,
    })
}

/// A language's name, for a message.
pub fn name(language: &str) -> &'static str {
    match language {
        "ur" => "Urdu",
        "pa" => "Punjabi",
        "hi" => "Hindi",
        "ar" => "Arabic",
        "he" => "Hebrew",
        "bn" => "Bengali",
        "gu" => "Gujarati",
        "ta" => "Tamil",
        "te" => "Telugu",
        "kn" => "Kannada",
        "ml" => "Malayalam",
        "th" => "Thai",
        "el" => "Greek",
        "ru" => "Russian",
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        _ => "this language",
    }
}

/// The language of a voice that reads whatever Fusion's Punjabi and Urdu model can (your own voice): its letters.
pub const ANY: &str = "mul";

fn reads(v: &Voice, language: &str) -> bool {
    if v.language == ANY {
        return ["pa", "ur", "hi"].contains(&language);
    }
    v.language
        .split(['-', '_'])
        .next()
        .is_some_and(|l| l.eq_ignore_ascii_case(language))
}

/// The voice to read `text`: the one picked (`voice`, "" for the default) when it can, else the best for the text's
/// language. Err: that language, which no voice here reads.
pub fn voice(text: &str, voice: &str, voices: &[Voice]) -> Result<String, &'static str> {
    let Some(want) = letters(text) else {
        return Ok(voice.to_string());
    };
    // (Punjabi is written in Urdu's letters too: a Punjabi voice picked for them reads them)
    let punjabi = |v: &Voice| want == "ur" && reads(v, "pa");
    if voices
        .iter()
        .any(|v| v.id == voice && (reads(v, want) || punjabi(v)))
    {
        return Ok(voice.to_string());
    }
    let rank = |v: &&Voice| match v.quality.as_str() {
        "premium" => 0,
        "enhanced" => 1,
        _ => 2,
    };
    voices
        .iter()
        .filter(|v| reads(v, want) && v.language != ANY)
        .min_by_key(rank)
        .map(|v| v.id.clone())
        .ok_or(want)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str, language: &str, quality: &str) -> Voice {
        Voice {
            id: id.into(),
            name: id.into(),
            language: language.into(),
            quality: quality.into(),
        }
    }

    #[test]
    fn a_text_is_read_by_a_voice_that_knows_its_letters() {
        let all = [
            v("daniel", "en-GB", "default"),
            v("lekha", "hi-IN", "default"),
            v("neel", "hi-IN", "premium"),
        ];
        assert_eq!(
            voice("Your letter came on Monday.", "daniel", &all),
            Ok("daniel".into())
        );
        assert_eq!(voice("Your letter came.", "", &all), Ok(String::new()));
        assert_eq!(voice("आपका पत्र आया", "daniel", &all), Ok("neel".into()));
        assert_eq!(voice("आपका पत्र आया", "lekha", &all), Ok("lekha".into()));
        assert_eq!(voice("آپ کا خط پیر کو آیا تھا۔", "daniel", &all), Err("ur"));
    }

    #[test]
    fn a_picked_voice_reads_every_alphabet_of_its_language() {
        let all = [
            v("pa_arjun", "pa", "default"),
            v("ur_arjun", "ur", "default"),
            v("mine", ANY, "default"),
        ];
        let urdu = "یہ خط کس نے بھیجا ہے؟";
        assert_eq!(voice(urdu, "pa_arjun", &all), Ok("pa_arjun".into()));
        assert_eq!(voice(urdu, "", &all), Ok("ur_arjun".into()));
        assert_eq!(voice("ਚਿੱਠੀ ਆ ਗਈ", "ur_arjun", &all), Ok("pa_arjun".into()));
        assert_eq!(voice("ਚਿੱਠੀ ਆ ਗਈ", "mine", &all), Ok("mine".into()));
        // your own voice speaks only when you picked it
        assert_eq!(voice(urdu, "", &all[2..]), Err("ur"));
        assert_eq!(voice("您的信到了", "mine", &all), Err("zh"));
    }

    #[test]
    fn letters_tell_the_language() {
        assert_eq!(letters("وصلت رسالتك يوم الاثنين"), Some("ar"));
        assert_eq!(letters("یہ خط کس نے بھیجا ہے؟"), Some("ur"));
        assert_eq!(letters("ਤੁਹਾਡੀ ਚਿੱਠੀ ਆ ਗਈ"), Some("pa"));
        assert_eq!(letters("手紙が届きました"), Some("ja"));
        assert_eq!(letters("您的信到了"), Some("zh"));
        assert_eq!(
            letters("The Urdu word خط means letter, as in many poems."),
            None
        );
        assert_eq!(letters("12:30, 5%"), None);
    }
}
