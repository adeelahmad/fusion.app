//! The voices of Pocket TTS (Kyutai, CC BY 4.0) for the languages Kokoro has no dictionary for: French, German,
//! Spanish, Italian, Portuguese and Dutch, and eight more English voices (ADR-137).
//!
//! Google keeps all of it in one 760 MB file. Only the parts a voice needs are downloaded, each once and checked: its
//! language's model and word pieces (100 MB), the decoder they share (21 MB) and the voice itself (3 MB).
//!
//! And Phonon's (Gradium, Apache-2.0), which grew out of it: five voices that speak English, 86 MB, also a part of
//! Google's file at a time.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use fusion_candle::pocket::{Decoder, MOST_PIECES, Pocket, Voice as Heard};

use crate::spm::Pieces;
use crate::{MlError, Result};

/// Where a file of Google's is.
struct Place {
    repo: &'static str,
    commit: &'static str,
    file: &'static str,
}

const POCKET: Place = Place {
    repo: "litert-community/pocket-tts",
    commit: "00c866f2397788f514ab6bbcb931be22afc3b58f",
    file: "pocket_tts_int8.litertlm",
};
const PHONON: Place = Place {
    repo: "litert-community/phonon-31m-en",
    commit: "ee374c33f0f6f8ed1d9f761e21cdb97df6accfe8",
    file: "phonon_int8.litertlm",
};

/// What its voices are kept under, beside the languages' codes.
pub(crate) const PHONON_CODE: &str = "phonon";
const PHONON_MODEL: Part = Part(
    "model",
    8_290_304,
    77_598_775,
    "3249bf9b67c9ac401fa89c13f685739fef9e2e0042a0d75b63ddeb5f5077e1da",
);
const PHONON_WORDS: Part = Part(
    "words",
    82_468,
    8_194_048,
    "4a41cf481b98ddad78ec6f50dda7eca2a5033ea75cd1fa54d7381231d65818e7",
);
const PHONON_PIECES: Part = Part(
    "pieces",
    16_384,
    65_045,
    "82e4572006d64d483317074c22c368e87779640b6f3a9dcd07b7caae32b030ce",
);
const PHONON_VOICES: [Part; 5] = [
    Part(
        "freya",
        85_901_312,
        256_000,
        "4673e5e403ada407aaf5d498ceb24b9ab23a735d15f5c0cbbad4354180cbb753",
    ),
    Part(
        "claire",
        86_163_456,
        256_000,
        "b2ca2af0b2c3f8675131cfac54561a5ee518156a3637c85820e1b636ae87b87d",
    ),
    Part(
        "lukas",
        86_425_600,
        256_000,
        "c71cb89eeb73c231fd71c5a9ddb4185b39ea9959c57825e24f290e36f4634016",
    ),
    Part(
        "sofia",
        86_687_744,
        256_000,
        "e451b511eed8820787b11492a93324c7dd9a936b11f25bdf053b89a713af7332",
    ),
    Part(
        "lucas",
        86_949_888,
        256_000,
        "0db08ad9939c0587b754afb9a0da01e861d05a076d41a2aa6923f5b62cb55ee8",
    ),
];

/// A part of the file: where it starts, how long it is, and its SHA-256.
struct Part(&'static str, u64, u64, &'static str);

const DECODER: Part = Part(
    "decoder",
    99_559_487,
    20_613_251,
    "9b8e4db86ee8e144a8766533247bc28b58a6d90af6e65890a855ef6881b2620e",
);

struct Language {
    code: &'static str,
    model: Part,
    pieces: Part,
    /// Marks its model never learnt, and what is said instead.
    instead: &'static [(char, &'static str)],
}

const PLAIN: &[(char, &str)] = &[
    ('"', ""),
    ('“', ""),
    ('”', ""),
    ('„', ""),
    ('«', ""),
    ('»', ""),
    ('’', "'"),
    ('‘', "'"),
    ('(', ""),
    (')', ""),
    ('[', ""),
    (']', ""),
    ('–', ","),
    ('—', ","),
    ('¡', ""),
    ('¿', ""),
];
const FRENCH: &[(char, &str)] = &[(':', ","), (';', ",")];
const GERMAN: &[(char, &str)] = &[(';', ",")];

const LANGUAGES: [Language; 7] = [
    Language {
        code: "en",
        model: Part(
            "en.model",
            81_920,
            120_090_818,
            "8a4a7fc73b872b3cdd899d64608aafda24a0dcbb56127a2cb2f75ccc7d15f723",
        ),
        pieces: Part(
            "en.pieces",
            16_384,
            59_339,
            "d461765ae179566678c93091c5fa6f2984c31bbe990bf1aa62d92c64d91bc3f6",
        ),
        instead: &[],
    },
    Language {
        code: "fr",
        model: Part(
            "fr.model",
            120_242_176,
            99_477_567,
            "2ff30bd3344e48fb61ecb2e7efc85eb10a3a4f370023403255f51125d6682ce3",
        ),
        pieces: Part(
            "fr.pieces",
            120_176_640,
            60_690,
            "dd8dc8cfad3c4b3711a8629ede27d5be934eb98bcb00462bf91ed40fb8f6f38a",
        ),
        instead: FRENCH,
    },
    Language {
        code: "de",
        model: Part(
            "de.model",
            219_791_360,
            99_477_567,
            "10eacb79829d15debe542663e9081e856b58e173eb7ed41aa5e3fc25976e7427",
        ),
        pieces: Part(
            "de.pieces",
            219_725_824,
            60_347,
            "b3d6fb751a0bbc0b18df78687a03c11e4f2fbb0fa4b8f85e83064cd9d80ee34b",
        ),
        instead: GERMAN,
    },
    Language {
        code: "es",
        model: Part(
            "es.model",
            319_340_544,
            99_477_567,
            "0ef82911d1eac603f56f8ac4011bbbc245277bd85e61afa290febc78c9e27d06",
        ),
        pieces: Part(
            "es.pieces",
            319_275_008,
            61_063,
            "9714c8ce180d8147ab4c1406cd759619828f95d7000c87c41dc9ccec527a3e89",
        ),
        instead: &[],
    },
    Language {
        code: "it",
        model: Part(
            "it.model",
            418_889_728,
            99_477_567,
            "66a9c9078b4230a5a4e5192151635420d8a724d273e3f50923d65e9a27e2b114",
        ),
        pieces: Part(
            "it.pieces",
            418_824_192,
            60_905,
            "1ef32ed65d0264239fb9d9ecb36a089a637f6e6c5c5a1a8e7df37ce486ec21da",
        ),
        instead: &[],
    },
    Language {
        code: "pt",
        model: Part(
            "pt.model",
            518_438_912,
            99_477_567,
            "05b83704b85f401e0059630286d4773dbd4bfe38060b1a28402753904019aba4",
        ),
        pieces: Part(
            "pt.pieces",
            518_373_376,
            61_351,
            "fe9db388dc987c8a26bb88789d2f20989e68e00d8534442a141ecccec21cedba",
        ),
        instead: &[],
    },
    Language {
        code: "nl",
        model: Part(
            "nl.model",
            617_988_096,
            99_477_567,
            "7fac2d2a476878af9950aec0a36de7d53929c3bfe9dfdda37fc4d6b12daf06b9",
        ),
        pieces: Part(
            "nl.pieces",
            617_922_560,
            59_454,
            "6f99bae414f08c9cb88a3370204afc5e860dbfa0e3df074be423c84f91990d6b",
        ),
        instead: &[],
    },
];

const VOICES: [Part; 14] = [
    Part(
        "alba",
        717_471_744,
        3_121_160,
        "ab6e2960588917638ca4be2c3bc45dcfabc1c19acc23e64e168cd18c24bf129b",
    ),
    Part(
        "azelma",
        739_704_832,
        3_588_104,
        "6a914eb506085f8d14c6877990ec639bb837e4109ec1cb026aa8d94b6cc5aac7",
    ),
    Part(
        "cosette",
        733_102_080,
        3_121_160,
        "99428c8df101141932b488703ac8f1c98ae0474a37fe8d8a2362f6d4ee26bc82",
    ),
    Part(
        "eponine",
        736_231_424,
        3_465_224,
        "d264371b20df34499da937dfd7d383f9f4b206ee66069602595f60aecf121c09",
    ),
    Part(
        "fantine",
        729_874_432,
        3_219_464,
        "f89888f1663c5e573832467ea9f9aa241e7890369531917cea9ff7dcd7981caa",
    ),
    Part(
        "javert",
        723_730_432,
        3_072_008,
        "f64685c415b30b2d9f044c2e24b1e18173395f01db13e7229f47cca079661d3c",
    ),
    Part(
        "jean",
        726_810_624,
        3_047_432,
        "6898b78bbc157116c4d7f5202f3f1d59270b560f317b1ed79d5730ab02e7ae1b",
    ),
    Part(
        "marius",
        720_601_088,
        3_121_160,
        "4c766e1a2daa58fa4aff6af8636b49e0962f0892a3a8a26c97801ce10d7d7c2c",
    ),
    Part(
        "estelle",
        743_309_312,
        3_784_712,
        "32093b5c81d6f216aacdb7fc5a869f63cf44289c8aec63bc9d5764635ad50b4e",
    ),
    Part(
        "juergen",
        747_110_400,
        3_047_432,
        "8d39ead8214f70c46c84e85639b5ccf4c991e1aaeb6b41333919cab547fb2bc4",
    ),
    Part(
        "lola",
        750_174_208,
        2_727_944,
        "97c5d563f000c0e9f321ead473cde4a83480dc2bc2ecc39be92f2f21c0ab0796",
    ),
    Part(
        "giovanni",
        756_039_680,
        2_064_392,
        "416e464391ec40f756f6ac285a9de46b72c30e331f18e3defffc0436e83809a0",
    ),
    Part(
        "rafael",
        752_910_336,
        3_121_160,
        "3bc03538159b0c70a3723609426230c1e4f5a5e383c587e6280e93f35583d7d8",
    ),
    Part(
        "daan",
        758_120_448,
        1_941_512,
        "4f15365982b6f9cafa343e3f6a5cab70bf7ca9d2239494539d0aabcc436b05b1",
    ),
];

/// A part's file, downloaded if it isn't there yet.
fn part(cache: &Path, of: &Place, p: &Part) -> Result<PathBuf> {
    let Part(name, from, long, sha256) = p;
    let Place { repo, commit, file } = of;
    let dest = cache
        .join(format!("models--{}", repo.replace('/', "--")))
        .join("snapshots")
        .join(commit)
        .join(name);
    if dest
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == *long)
    {
        return Ok(dest);
    }
    eprintln!("downloading a part of {repo} (a voice that reads aloud, once): {name}");
    let url = format!("https://huggingface.co/{repo}/resolve/{commit}/{file}");
    crate::fetch::fetch_part(&url, *from, &dest, (*long, sha256), &|l| eprintln!("{l}"))
}

fn read(cache: &Path, of: &Place, p: &Part) -> Result<Vec<u8>> {
    let f = part(cache, of, p)?;
    std::fs::read(&f).map_err(|e| MlError(format!("{}: {e}", f.display())))
}

fn failed(e: fusion_candle::Error) -> MlError {
    MlError(e.to_string())
}

/// The one language kept ready.
struct Loaded {
    code: &'static str,
    model: Pocket,
    decoder: Decoder,
    pieces: Pieces,
    voice: (String, Heard),
}

type Kept = Option<(Loaded, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

fn voice_part<'a>(voices: &'a [Part], id: &str) -> Result<&'a Part> {
    voices
        .iter()
        .find(|p| p.0 == id)
        .ok_or_else(|| MlError(format!("there's no voice called {id}")))
}

impl Loaded {
    fn load(cache: &Path, l: &Language, voice: &str) -> Result<Loaded> {
        let device = fusion_candle::Device::Cpu;
        let read = |p| read(cache, &POCKET, p);
        Ok(Loaded {
            code: l.code,
            pieces: Pieces::read(&read(&l.pieces)?)?,
            voice: (
                voice.to_string(),
                Heard::read(&read(voice_part(&VOICES, voice)?)?, &device).map_err(failed)?,
            ),
            decoder: Decoder::load(&read(&DECODER)?, &device).map_err(failed)?,
            model: Pocket::load(&read(&l.model)?, &device).map_err(failed)?,
        })
    }

    fn phonon(cache: &Path, voice: &str) -> Result<Loaded> {
        let device = fusion_candle::Device::Cpu;
        let read = |p| read(cache, &PHONON, p);
        let file = read(&PHONON_MODEL)?;
        let model = Pocket::phonon(&file, &read(&PHONON_WORDS)?, &device).map_err(failed)?;
        Ok(Loaded {
            code: PHONON_CODE,
            pieces: Pieces::read(&read(&PHONON_PIECES)?)?,
            voice: (
                voice.to_string(),
                model
                    .hear(&read(voice_part(&PHONON_VOICES, voice)?)?)
                    .map_err(failed)?,
            ),
            decoder: Decoder::load(&file, &device).map_err(failed)?,
            model,
        })
    }

    /// Speaks as `id` from now on.
    fn become_voice(&mut self, cache: &Path, id: &str) -> Result<()> {
        if self.voice.0 == id {
            return Ok(());
        }
        let v = if self.code == PHONON_CODE {
            let rows = read(cache, &PHONON, voice_part(&PHONON_VOICES, id)?)?;
            self.model.hear(&rows)
        } else {
            let file = read(cache, &POCKET, voice_part(&VOICES, id)?)?;
            Heard::read(&file, &fusion_candle::Device::Cpu)
        };
        self.voice = (id.to_string(), v.map_err(failed)?);
        Ok(())
    }
}

/// `text` read aloud by the voice `id`, in the language `code` (`fr`, or [`PHONON_CODE`]): samples at 24,000 a second. `stop` is asked
/// all the way through.
pub(crate) fn speak(
    cache: &Path,
    text: &str,
    id: &str,
    code: &str,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<f32>> {
    let language = LANGUAGES.iter().find(|l| l.code == code);
    if language.is_none() && code != PHONON_CODE {
        return Err(MlError(format!("there's no voice for {code}")));
    }
    let here = |k: &Kept| k.as_ref().is_some_and(|(l, _)| l.code == code);
    let ready = {
        let mut k = kept().lock().unwrap_or_else(PoisonError::into_inner);
        if !here(&k) {
            // another language's model goes before room is asked for this one
            *k = None;
        }
        here(&k)
    };
    let lease = if ready {
        None
    } else {
        Some(
            fusion_memory::admit(
                "the voice model",
                900 * fusion_memory::MIB,
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| MlError(e.to_string()))?,
        )
    };
    let mut k = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lease) = lease.filter(|_| !here(&k)) {
        *k = None;
        let l = match language {
            Some(l) => Loaded::load(cache, l, id)?,
            None => Loaded::phonon(cache, id)?,
        };
        let room = lease.keep(|| kept().try_lock().is_ok_and(|mut k| k.take().is_some()));
        *k = Some((l, room));
    }
    let (l, room) = k
        .as_mut()
        .filter(|(l, _)| l.code == code)
        .ok_or_else(|| MlError("the voice model was let go of: try again".into()))?;
    room.touch();
    l.become_voice(cache, id)?;
    let mut out = Vec::new();
    for line in text.lines() {
        for s in sentences(line, language.map_or(&[], |l| l.instead), &|t| {
            l.pieces.encode(t).len()
        }) {
            if stop() {
                return Ok(out);
            }
            // (a short text needs longer to die away)
            let after = if s.split_whitespace().count() <= 4 {
                5
            } else {
                3
            };
            let pieces = l.pieces.encode(&s);
            out.extend(
                l.model
                    .say(&l.decoder, &l.voice.1, &pieces, after, stop)
                    .map_err(failed)?,
            );
        }
    }
    Ok(out)
}

/// A line as the sentences the model reads one at a time, none longer than it can manage (`long` counts a text's word
/// pieces), each starting with a capital and ending as a sentence does.
fn sentences(line: &str, instead: &[(char, &str)], long: &dyn Fn(&str) -> usize) -> Vec<String> {
    let mut text = String::with_capacity(line.len());
    for c in line.chars() {
        match instead.iter().chain(PLAIN).find(|(from, _)| *from == c) {
            Some((_, to)) => text.push_str(to),
            None => text.push(c),
        }
    }
    let ends = |w: &str, marks: &[char]| w.ends_with(marks);
    let words: Vec<&str> = text.split_whitespace().collect();
    // a sentence, or a clause of one that's too long, or as many of its words as fit
    let mut parts: Vec<String> = Vec::new();
    for s in words.split_inclusive(|w| ends(w, &['.', '!', '?', '…'])) {
        if long(&s.join(" ")) <= MOST_PIECES {
            parts.push(s.join(" "));
            continue;
        }
        for c in s.split_inclusive(|w| ends(w, &[',', ';', ':'])) {
            let mut now = String::new();
            for w in c {
                let more = if now.is_empty() {
                    (*w).to_string()
                } else {
                    format!("{now} {w}")
                };
                if !now.is_empty() && long(&more) > MOST_PIECES {
                    parts.push(std::mem::replace(&mut now, (*w).to_string()));
                } else {
                    now = more;
                }
            }
            parts.push(now);
        }
    }
    let mut out: Vec<String> = Vec::new();
    for p in parts
        .into_iter()
        .filter(|p| p.chars().any(char::is_alphanumeric))
    {
        match out.last_mut() {
            Some(last) if long(&format!("{last} {p}")) <= MOST_PIECES => {
                last.push(' ');
                last.push_str(&p);
            }
            _ => out.push(p),
        }
    }
    for s in &mut out {
        if !ends(s, &['.', '!', '?', '…']) {
            let whole = s.trim_end_matches([',', ';', ':', '-', ' ']).len();
            s.truncate(whole);
            s.push('.');
        }
        let mut c = s.chars();
        if let Some(first) = c.next().filter(|f| f.is_lowercase()) {
            *s = first.to_uppercase().chain(c).collect();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(t: &str) -> usize {
        t.split_whitespace().count() * 10
    }

    #[test]
    fn a_line_becomes_sentences_the_model_can_manage() {
        assert_eq!(
            sentences("bonjour. « ça va ? » dit-elle", FRENCH, &words),
            ["Bonjour. ça va ? dit-elle."]
        );
        assert_eq!(
            sentences("one two three four, five six seven", &[], &words),
            ["One two three four.", "Five six seven."]
        );
        assert_eq!(
            sentences("a b c d e f g. Pi is 3.14 now", &[], &words),
            ["A b c d e.", "F g.", "Pi is 3.14 now."]
        );
        assert!(sentences(" ... ", &[], &words).is_empty());
    }

    #[test]
    fn parts_lie_in_the_file_and_dont_overlap() {
        let mut all: Vec<(u64, u64)> = LANGUAGES
            .iter()
            .flat_map(|l| [&l.model, &l.pieces])
            .chain(&VOICES)
            .map(|p| (p.1, p.1 + p.2))
            .collect();
        all.sort_unstable();
        assert!(all.windows(2).all(|w| w[0].1 <= w[1].0));
        assert!(all.iter().all(|p| p.1 <= 760_061_960));
        assert_eq!(
            DECODER.1 + DECODER.2,
            LANGUAGES[0].model.1 + LANGUAGES[0].model.2
        );
    }
}
