//! Japanese writing to the sounds Kokoro's Japanese voices know (ADR-137). Kanji don't say how they're read, so a text
//! is first cut into words with MeCab's IPA dictionary (13 MB, downloaded once), which gives each word's reading; this
//! reads MeCab's own files, without MeCab.

use std::io::Read as _;
use std::path::Path;

use crate::speech::{Dictionary, Said};
use crate::{MlError, Result};

const URL: &str = "https://files.pythonhosted.org/packages/e7/4e/c459f94d62a0bef89f866857bc51b9105aff236b83928618315b41a26b7b/ipadic-1.0.0.tar.gz";
const PIN: (u64, &str) = (
    13_413_189,
    "f5923d31eca6131acaaf18ed28d8998665b1347b640d3a6476f64650e9a71c07",
);

fn odd(what: &str) -> MlError {
    MlError(format!("the Japanese dictionary can't be read ({what})"))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// One of MeCab's word lists: a double array of spellings, the words each stands for, and what's known of them.
struct Words {
    file: Vec<u8>,
    tokens: usize,
    features: usize,
}

const HEAD: usize = 72;

/// A word where it stands in a text.
#[derive(Clone, Copy)]
struct Word {
    left: u16,
    right: u16,
    cost: i32,
    /// Where its feature starts, and in which list.
    feature: usize,
    listed: bool,
    from: usize,
    to: usize,
}

impl Words {
    fn read(file: Vec<u8>) -> Result<Words> {
        let part = |i: usize| u32_at(&file, i * 4).map(|v| v as usize);
        let (Some(array), Some(tokens), Some(features)) = (part(6), part(7), part(8)) else {
            return Err(odd("a word list"));
        };
        if HEAD + array + tokens + features > file.len() {
            return Err(odd("a word list ends early"));
        }
        Ok(Words {
            tokens: HEAD + array,
            features: HEAD + array + tokens,
            file,
        })
    }

    /// Every spelling that `text` starts with: how long it is, and its entry.
    fn starts(&self, text: &[u8]) -> Vec<(usize, u32)> {
        let unit = |i: usize| {
            let at = HEAD + i * 8;
            (at + 8 <= self.tokens)
                .then(|| Some((u32_at(&self.file, at)? as i32, u32_at(&self.file, at + 4)?)))
                .flatten()
        };
        let mut out = Vec::new();
        let Some((mut base, _)) = unit(0) else {
            return out;
        };
        for i in 0..=text.len() {
            if let Some((n, check)) = unit(base as usize)
                && check == base as u32
                && n < 0
            {
                out.push((i, (-n - 1) as u32));
            }
            let Some(c) = text.get(i) else { break };
            match unit(base as usize + usize::from(*c) + 1) {
                Some((next, check)) if check == base as u32 && next >= 0 => base = next,
                _ => break,
            }
        }
        out
    }

    fn words(&self, entry: u32, from: usize, to: usize, listed: bool) -> Vec<Word> {
        let (many, first) = ((entry & 255) as usize, (entry >> 8) as usize);
        (first..first + many)
            .filter_map(|i| {
                let at = self.tokens + i * 16;
                Some(Word {
                    left: u16_at(&self.file, at)?,
                    right: u16_at(&self.file, at + 2)?,
                    cost: i32::from(u16_at(&self.file, at + 6)? as i16),
                    feature: self.features + u32_at(&self.file, at + 8)? as usize,
                    listed,
                    from,
                    to,
                })
            })
            .collect()
    }

    fn feature(&self, at: usize) -> &str {
        let rest = self.file.get(at..).unwrap_or_default();
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        std::str::from_utf8(&rest[..end]).unwrap_or_default()
    }
}

/// What kind of letter one is, as MeCab groups them.
#[derive(Clone, Copy)]
struct Kind {
    fits: u32,
    main: usize,
    /// Words of up to this many letters are guessed.
    lengths: usize,
    /// A run of them is guessed as one word.
    group: bool,
    /// Guessed even where the list knows a word.
    always: bool,
}

/// MeCab's IPA dictionary.
pub(crate) struct Japanese {
    known: Words,
    guessed: Words,
    joins: Vec<u8>,
    kinds: Vec<u8>,
}

/// A word and how it's said.
#[derive(Debug, PartialEq)]
struct Reading {
    text: String,
    /// In katakana, long vowels as `ー`; empty when the dictionary doesn't know.
    said: String,
    /// What sort of word: `名詞,数`.
    sort: String,
}

impl Japanese {
    /// The dictionary, downloaded into `cache` the first time.
    pub(crate) fn load(cache: &Path) -> Result<Japanese> {
        let dir = cache.join("mecab-ipadic");
        let file = dir.join("ipadic-1.0.0.tar.gz");
        if !file.metadata().is_ok_and(|m| m.len() == PIN.0) {
            eprintln!("downloading MeCab's Japanese dictionary (how kanji are read, once)");
            crate::fetch::fetch_checked(URL, &file, Some(PIN), &|l| eprintln!("{l}"))?;
        }
        let packed = std::fs::read(&file).map_err(|e| odd(&e.to_string()))?;
        let mut all = Vec::new();
        flate2::read::GzDecoder::new(packed.as_slice())
            .read_to_end(&mut all)
            .map_err(|e| odd(&e.to_string()))?;
        let part = |name| archived(&all, name).ok_or_else(|| odd(name));
        Ok(Japanese {
            known: Words::read(part("sys.dic")?)?,
            guessed: Words::read(part("unk.dic")?)?,
            joins: part("matrix.bin")?,
            kinds: part("char.bin")?,
        })
    }

    fn kind(&self, c: char) -> Kind {
        let names = u32_at(&self.kinds, 0).unwrap_or(0) as usize;
        let n = u32::from(c);
        let i = if n < 0xFFFF { n as usize } else { 0 };
        let v = u32_at(&self.kinds, 4 + names * 32 + i * 4).unwrap_or(0);
        Kind {
            fits: v & 0x3_FFFF,
            main: (v >> 18 & 255) as usize,
            lengths: (v >> 26 & 15) as usize,
            group: v >> 30 & 1 == 1,
            always: v >> 31 == 1,
        }
    }

    fn join(&self, before: u16, after: u16) -> i32 {
        let across = usize::from(u16_at(&self.joins, 0).unwrap_or(0));
        let at = 4 + 2 * (usize::from(before) + across * usize::from(after));
        u16_at(&self.joins, at).map_or(i32::MAX / 4, |v| i32::from(v as i16))
    }

    /// The words a text may go on with from `from`.
    fn next(&self, text: &str, from: usize) -> Vec<Word> {
        let rest = &text[from..];
        let mut out: Vec<Word> = self
            .known
            .starts(rest.as_bytes())
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .flat_map(|(n, e)| self.known.words(e, from, from + n, true))
            .collect();
        let Some(first) = rest.chars().next() else {
            return out;
        };
        let kind = self.kind(first);
        if !out.is_empty() && !kind.always {
            return out;
        }
        let run: Vec<usize> = rest
            .char_indices()
            .take_while(|(_, c)| self.kind(*c).fits & (1 << kind.main) != 0)
            .map(|(i, c)| i + c.len_utf8())
            .take(24)
            .collect();
        let mut ends: Vec<usize> = run.iter().copied().take(kind.lengths).collect();
        ends.extend(run.last().filter(|_| kind.group));
        ends.push(first.len_utf8());
        ends.sort_unstable();
        ends.dedup();
        let at = 4 + kind.main * 32;
        let name = self.kinds.get(at..at + 32).unwrap_or_default();
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        let entry = self
            .guessed
            .starts(name)
            .into_iter()
            .find(|(n, _)| *n == name.len());
        if let Some((_, e)) = entry {
            for n in ends {
                out.extend(self.guessed.words(e, from, from + n, false));
            }
        }
        out
    }

    /// The likeliest way to cut `text` into words (the least cost of the words and of each beside the next).
    fn read(&self, text: &str) -> Vec<Reading> {
        // for each place, the words that end there: what the way to them costs, and the one before
        type Way = (Word, i64, Option<(usize, usize)>);
        let mut ends: Vec<Vec<Way>> = vec![Vec::new(); text.len() + 1];
        let best = |ends: &[Vec<Way>], at: usize, left: u16| {
            ends[at]
                .iter()
                .enumerate()
                .map(|(i, (w, c, _))| (c + i64::from(self.join(w.right, left)), i))
                .min()
        };
        for (from, _) in text.char_indices() {
            if from > 0 && ends[from].is_empty() {
                continue;
            }
            for w in self.next(text, from) {
                let (so_far, before) = if from == 0 {
                    (i64::from(self.join(0, w.left)), None)
                } else {
                    match best(&ends, from, w.left) {
                        Some((c, i)) => (c, Some((from, i))),
                        None => continue,
                    }
                };
                ends[w.to].push((w, so_far + i64::from(w.cost), before));
            }
        }
        let mut out = Vec::new();
        let mut at = best(&ends, text.len(), 0).map(|(_, i)| (text.len(), i));
        while let Some((end, i)) = at {
            let Some((w, _, before)) = ends[end].get(i) else {
                break;
            };
            let list = if w.listed { &self.known } else { &self.guessed };
            let f: Vec<&str> = list.feature(w.feature).split(',').collect();
            out.push(Reading {
                text: text[w.from..w.to].into(),
                said: f.get(8).filter(|s| **s != "*").map_or("", |v| v).into(),
                sort: f.iter().take(2).copied().collect::<Vec<_>>().join(","),
            });
            at = *before;
        }
        out.reverse();
        out
    }

    /// A line's words as sounds, and its marks. Words in Latin letters are said as English.
    pub(crate) fn said(&self, line: &str, english: &Dictionary) -> Vec<Said> {
        let line = plain(line);
        let mut out: Vec<Said> = Vec::new();
        let mut number = String::new();
        for r in self.read(&line) {
            if r.sort == "名詞,数"
                && r.text
                    .chars()
                    .all(|c| "〇一二三四五六七八九十百千万億兆".contains(c))
            {
                number.push_str(&r.text);
                continue;
            }
            let after = !number.is_empty();
            let mut unit = None;
            if after {
                let (n, u) = before(&counted(&std::mem::take(&mut number)), &r);
                out.push(Said::word(sounds(&n)));
                unit = u;
            }
            let mut chars = r.text.chars();
            let first = chars.next().unwrap_or(' ');
            let kana = match unit {
                Some(u) => u.into(),
                None if r.said.is_empty() => katakana(&r.text),
                None => r.said,
            };
            if first.is_ascii_alphabetic() {
                out.push(Said::word(english.word(&r.text)));
            } else if kana.chars().any(|c| ('ァ'..='ヶ').contains(&c)) {
                // small words lean on the one before
                let leans = after
                    || ["助詞", "助動詞"].iter().any(|s| r.sort.starts_with(s))
                    || r.sort.ends_with("接尾")
                    || r.sort.ends_with("非自立");
                let s = sounds(&kana);
                match out.last_mut() {
                    Some(Said::Word(w)) if leans => w.push_str(&s),
                    _ => out.push(Said::word(s)),
                }
            } else {
                out.extend(r.text.chars().filter_map(Said::mark));
            }
        }
        if !number.is_empty() {
            out.push(Said::word(sounds(&counted(&number))));
        }
        out
    }
}

/// A file in a tar archive, by its name without folders.
fn archived(all: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut at = 0;
    while let Some(head) = all.get(at..at + 512).filter(|h| h[0] != 0) {
        let text = |r: std::ops::Range<usize>| {
            let b = head[r].split(|b| *b == 0).next().unwrap_or_default();
            String::from_utf8_lossy(b).trim().to_string()
        };
        let long = usize::from_str_radix(&text(124..136), 8).ok()?;
        if text(0..100).rsplit('/').next() == Some(name) {
            return all.get(at + 512..at + 512 + long).map(<[u8]>::to_vec);
        }
        at += 512 + long.div_ceil(512) * 512;
    }
    None
}

/// Wide letters made plain, Japanese marks the ones the voice knows, and numbers written as Japanese writes them.
fn plain(line: &str) -> String {
    let c: Vec<char> = line
        .chars()
        .filter_map(|c| match c {
            '！'..='～' => char::from_u32(u32::from(c) - 0xFEE0),
            '。' => Some('.'),
            '、' => Some(','),
            '「' | '」' | '『' | '』' | '　' | ' ' => Some(' '),
            c => Some(c),
        })
        .collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let mut n = String::new();
        while i < c.len()
            && (c[i].is_ascii_digit()
                || (c[i] == ',' && c.get(i + 1).is_some_and(char::is_ascii_digit)))
        {
            if c[i] != ',' {
                n.push(c[i]);
            }
            i += 1;
        }
        out.push_str(&kanji(&n));
        // 3.14: a point, then digit by digit
        if c.get(i) == Some(&'.') && c.get(i + 1).is_some_and(char::is_ascii_digit) {
            out.push('点');
            i += 1;
            while let Some(d) = c.get(i).and_then(|c| c.to_digit(10)) {
                out.push(DIGITS[d as usize]);
                i += 1;
            }
        } else if c.get(i) == Some(&':') && c.get(i + 1).is_some_and(char::is_ascii_digit) {
            out.push('時');
            i += 1;
            let mut m = String::new();
            while let Some(d) = c.get(i).filter(|c| c.is_ascii_digit()) {
                m.push(*d);
                i += 1;
            }
            if m.trim_start_matches('0').is_empty() {
                continue;
            }
            out.push_str(&kanji(m.trim_start_matches('0')));
            out.push('分');
        }
    }
    out
}

const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

/// `2026` as `二千二十六`; a number that starts with nought, or a very long one, digit by digit.
fn kanji(n: &str) -> String {
    let digits: Vec<usize> = n
        .bytes()
        .map(|b| usize::from(b.saturating_sub(b'0').min(9)))
        .collect();
    if (digits.len() > 1 && digits[0] == 0) || digits.len() > 16 || digits == [0] {
        return digits.iter().map(|d| DIGITS[*d]).collect();
    }
    let mut out = String::new();
    let long = digits.len();
    let mut four = false;
    for (i, d) in digits.into_iter().enumerate() {
        let place = long - 1 - i;
        if d > 0 {
            four = true;
            if d > 1 || place.is_multiple_of(4) {
                out.push(DIGITS[d]);
            }
            out.extend([None, Some('十'), Some('百'), Some('千')][place % 4]);
        }
        if place.is_multiple_of(4) && std::mem::take(&mut four) {
            out.extend([None, Some('万'), Some('億'), Some('兆')][(place / 4).min(3)]);
        }
    }
    out
}

/// A number in kanji as it's said: some pairs run together (三百, さんびゃく).
fn counted(n: &str) -> String {
    let c: Vec<char> = n.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        let pair = match (c[i], c.get(i + 1)) {
            ('三', Some('百')) => "サンビャク",
            ('六', Some('百')) => "ロッピャク",
            ('八', Some('百')) => "ハッピャク",
            ('三', Some('千')) => "サンゼン",
            ('八', Some('千')) => "ハッセン",
            ('一', Some('兆')) => "イッチョー",
            _ => "",
        };
        if !pair.is_empty() {
            out.push_str(pair);
            i += 2;
            continue;
        }
        out.push_str(match c[i] {
            '〇' => "ゼロ",
            '一' => "イチ",
            '二' => "ニ",
            '三' => "サン",
            '四' => "ヨン",
            '五' => "ゴ",
            '六' => "ロク",
            '七' => "ナナ",
            '八' => "ハチ",
            '九' => "キュー",
            '十' => "ジュー",
            '百' => "ヒャク",
            '千' => "セン",
            '万' => "マン",
            '億' => "オク",
            _ => "チョー",
        });
        i += 1;
    }
    out
}

/// A number as it's said before what it counts, and what it counts where that changes too: 九時, 四月, 十分.
fn before(n: &str, counted: &Reading) -> (String, Option<&'static str>) {
    let other = |list: &[(&str, &str)]| {
        list.iter()
            .find_map(|(from, to)| n.strip_suffix(from).map(|head| format!("{head}{to}")))
            .unwrap_or_else(|| n.to_string())
    };
    match counted.text.chars().next() {
        Some('時') => (
            other(&[("キュー", "ク"), ("ヨン", "ヨ"), ("ナナ", "シチ")]),
            None,
        ),
        Some('月') => (
            other(&[("キュー", "ク"), ("ヨン", "シ"), ("ナナ", "シチ")]),
            (counted.text == "月").then_some("ガツ"),
        ),
        Some('年') => (other(&[("ヨン", "ヨ")]), None),
        Some('分') if counted.text == "分" => {
            let n = other(&[
                ("イチ", "イッ"),
                ("ロク", "ロッ"),
                ("ハチ", "ハッ"),
                ("ジュー", "ジュッ"),
            ]);
            let hard = n.ends_with('ッ') || n.ends_with('ン');
            (n, Some(if hard { "プン" } else { "フン" }))
        }
        _ => (n.to_string(), None),
    }
}

fn katakana(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ぁ'..='ゖ' => char::from_u32(u32::from(c) + 0x60).unwrap_or(c),
            c => c,
        })
        .collect()
}

/// Two kana that make one sound.
const PAIRS: &[(&str, &str)] = &[
    ("イェ", "je"),
    ("ウィ", "βi"),
    ("ウェ", "βe"),
    ("ウォ", "βo"),
    ("ヴァ", "va"),
    ("ヴィ", "vʲi"),
    ("ヴェ", "ve"),
    ("ヴォ", "vo"),
    ("キャ", "kʲa"),
    ("キュ", "kʲɨ"),
    ("キョ", "kʲo"),
    ("ギャ", "ɡʲa"),
    ("ギュ", "ɡʲɨ"),
    ("ギョ", "ɡʲo"),
    ("クァ", "kᵝa"),
    ("クィ", "kᵝi"),
    ("クェ", "kᵝe"),
    ("クォ", "kᵝo"),
    ("シャ", "ɕa"),
    ("シュ", "ɕɨ"),
    ("シェ", "ɕe"),
    ("ショ", "ɕo"),
    ("ジャ", "ʥa"),
    ("ジュ", "ʥɨ"),
    ("ジェ", "ʥe"),
    ("ジョ", "ʥo"),
    ("チャ", "ʨa"),
    ("チュ", "ʨɨ"),
    ("チェ", "ʨe"),
    ("チョ", "ʨo"),
    ("ツァ", "ʦa"),
    ("ツィ", "ʦʲi"),
    ("ツェ", "ʦe"),
    ("ツォ", "ʦo"),
    ("ティ", "tʲi"),
    ("テュ", "tʲɨ"),
    ("ディ", "dʲi"),
    ("デュ", "dʲɨ"),
    ("トゥ", "tɯ"),
    ("ドゥ", "dɯ"),
    ("ニャ", "ɲa"),
    ("ニュ", "ɲɨ"),
    ("ニョ", "ɲo"),
    ("ヒャ", "ça"),
    ("ヒュ", "çɨ"),
    ("ヒョ", "ço"),
    ("ビャ", "bʲa"),
    ("ビュ", "bʲɨ"),
    ("ビョ", "bʲo"),
    ("ピャ", "pʲa"),
    ("ピュ", "pʲɨ"),
    ("ピョ", "pʲo"),
    ("ファ", "ɸa"),
    ("フィ", "ɸʲi"),
    ("フェ", "ɸe"),
    ("フォ", "ɸo"),
    ("フュ", "ɸʲɨ"),
    ("ミャ", "mʲa"),
    ("ミュ", "mʲɨ"),
    ("ミョ", "mʲo"),
    ("リャ", "ɾʲa"),
    ("リュ", "ɾʲɨ"),
    ("リョ", "ɾʲo"),
];

fn kana(c: char) -> &'static str {
    match c {
        'ア' | 'ァ' => "a",
        'イ' | 'ィ' | 'ヰ' => "i",
        'ウ' | 'ゥ' => "ɯ",
        'エ' | 'ェ' | 'ヱ' => "e",
        'オ' | 'ォ' | 'ヲ' => "o",
        'カ' | 'ヵ' => "ka",
        'キ' => "kʲi",
        'ク' => "kɯ",
        'ケ' | 'ヶ' => "ke",
        'コ' => "ko",
        'ガ' => "ɡa",
        'ギ' => "ɡʲi",
        'グ' => "ɡɯ",
        'ゲ' => "ɡe",
        'ゴ' => "ɡo",
        'サ' => "sa",
        'シ' => "ɕi",
        'ス' => "sɨ",
        'セ' => "se",
        'ソ' => "so",
        'ザ' => "ʣa",
        'ジ' | 'ヂ' => "ʥi",
        'ズ' | 'ヅ' => "zɨ",
        'ゼ' => "ʣe",
        'ゾ' => "ʣo",
        'タ' => "ta",
        'チ' => "ʨi",
        'ツ' => "ʦɨ",
        'テ' => "te",
        'ト' => "to",
        'ダ' => "da",
        'デ' => "de",
        'ド' => "do",
        'ナ' => "na",
        'ニ' => "ɲi",
        'ヌ' => "nɯ",
        'ネ' => "ne",
        'ノ' => "no",
        'ハ' => "ha",
        'ヒ' => "çi",
        'フ' => "ɸɯ",
        'ヘ' => "he",
        'ホ' => "ho",
        'バ' => "ba",
        'ビ' => "bʲi",
        'ブ' => "bɯ",
        'ベ' => "be",
        'ボ' => "bo",
        'パ' => "pa",
        'ピ' => "pʲi",
        'プ' => "pɯ",
        'ペ' => "pe",
        'ポ' => "po",
        'マ' => "ma",
        'ミ' => "mʲi",
        'ム' => "mɯ",
        'メ' => "me",
        'モ' => "mo",
        'ヤ' | 'ャ' => "ja",
        'ユ' | 'ュ' => "jɨ",
        'ヨ' | 'ョ' => "jo",
        'ラ' => "ɾa",
        'リ' => "ɾʲi",
        'ル' => "ɾɯ",
        'レ' => "ɾe",
        'ロ' => "ɾo",
        'ワ' | 'ヮ' => "βa",
        'ヴ' => "vɯ",
        'ッ' => "ʔ",
        'ー' => "ː",
        _ => "",
    }
}

/// A reading in katakana as sounds.
fn sounds(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut held = false;
    let mut i = 0;
    while i < c.len() {
        if c[i] == 'ン' {
            held = true;
            i += 1;
            continue;
        }
        let two: String = c[i..(i + 2).min(c.len())].iter().collect();
        let (sound, n) = match PAIRS.iter().find(|(p, _)| *p == two) {
            Some((_, s)) => (*s, 2),
            None => (kana(c[i]), 1),
        };
        if std::mem::take(&mut held) {
            // (n, said where the next sound is)
            out.push(match sound.chars().next() {
                Some('m' | 'p' | 'b') => 'm',
                Some('k' | 'ɡ') => 'ŋ',
                Some('ɲ' | 'ʨ' | 'ʥ') => 'ɲ',
                Some('n' | 't' | 'd' | 'ɾ' | 'z' | 'ʣ' | 'ʦ') => 'n',
                _ => 'ɴ',
            });
        }
        out.push_str(sound);
        i += n;
    }
    if held {
        out.push('ɴ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_japanese_writes_and_says_them() {
        assert_eq!(kanji("2026"), "二千二十六");
        assert_eq!(kanji("10000"), "一万");
        assert_eq!(kanji("0120"), "〇一二〇");
        assert_eq!(plain("９:30、3.14。"), "九時三十分,三点一四.");
        assert_eq!(counted("三千三百"), "サンゼンサンビャク");
    }

    #[test]
    fn what_is_counted_changes_the_number() {
        let r = |t: &str| Reading {
            text: t.into(),
            said: String::new(),
            sort: String::new(),
        };
        assert_eq!(before("キュー", &r("時")).0, "ク");
        assert_eq!(before("ジューナナ", &r("時間")).0, "ジューシチ");
        assert_eq!(
            before("サンジュー", &r("分")),
            ("サンジュッ".into(), Some("プン"))
        );
        assert_eq!(before("ゴ", &r("分")), ("ゴ".into(), Some("フン")));
        assert_eq!(before("ヨン", &r("月")), ("シ".into(), Some("ガツ")));
    }

    #[test]
    fn readings_as_sounds() {
        assert_eq!(sounds("コンニチワ"), "koɲɲiʨiβa");
        assert_eq!(sounds("トーキョー"), "toːkʲoː");
        assert_eq!(sounds("ニッポン"), "ɲiʔpoɴ");
        assert_eq!(sounds("サンポ"), "sampo");
    }

    /// With `FUSION_SPEECH_DIR` (a cache folder): the dictionary itself.
    #[test]
    fn kanji_are_read() {
        let Some(dir) = std::env::var_os("FUSION_SPEECH_DIR") else {
            return;
        };
        let j = Japanese::load(Path::new(&dir)).unwrap();
        let said = |t: &str| j.read(t).into_iter().map(|r| r.said).collect::<Vec<_>>();
        assert_eq!(
            said("今日は東京で会議があります"),
            [
                "キョー",
                "ワ",
                "トーキョー",
                "デ",
                "カイギ",
                "ガ",
                "アリ",
                "マス"
            ]
        );
        assert_eq!(said("すもももももももものうち").len(), 7);
        assert_eq!(j.read("ズンドコ節").len(), 2);
    }
}
