//! PII masking (research/fusion-plan-2026-12-02.md §4; ADR-028, ADR-030).
//!
//! What is found, most certain first (a span is taken only where nothing taken before overlaps it):
//! 1. what's there already and must stay: masks made before (`[PERSON_3f2a9c]`, `[CARD]`) and the windows' role labels
//!    at a line's start (`Me: `, `Other 2: `);
//! 2. secrets in URLs: a password in `scheme://user:password@host`, and the values of query parameters that carry
//!    tokens or keys (`?token=`, `&api_key=`, `&sig=`...); then API keys, tokens, private keys and passwords by their
//!    shapes (secrets.rs);
//! 3. e-mail addresses, written (`a.b@example.com`) or spoken after "email" (`a dot b at example dot com`);
//! 4. IBANs (a country's length, mod 97);
//! 5. runs of digits, read whole (a run glued to letters is a code, not a number): card numbers (13 to 19 digits, Luhn
//!    and a card network's prefix), Australian TFNs (the ATO's weights, mod 11) and ABNs (mod 89) where they're written
//!    as such or named, phone numbers (Australian mobiles, landlines and 1300/1800, Pakistani and UK numbers with their
//!    leading 0, North American 3-3-4, and any
//!    `+<country>` number of 8 to 15 digits);
//! 6. street addresses (a number, capitalized words, a street type; `PO Box n`);
//! 7. the owner's own rules (`pii_rules`: regular expressions and lists);
//! 8. names the knowledge graph knows (people, places, organisations, their other names, voices' names, the owner's
//!    own names), whole words, longest first; a name that is also a common word ("Will", "Mark") only where it's
//!    capitalized and not starting a sentence, and any name only capitalized when the text has capitals at all.
//!
//! How each type is masked: `pseudonym` (`[PERSON_3f2a9c]`, the same for the same name within a dataset: keys.rs),
//! `redact` (`[CARD]`) or `keep`. What a masked text keeps of each span: its position in the masked text (in
//! characters), its type, the rule that found it, how it was masked and the mask: never the original.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::keys::DatasetKey;

/// What a span is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PiiType {
    Person,
    Place,
    Org,
    Email,
    Phone,
    Card,
    Iban,
    Tfn,
    Abn,
    Secret,
    Address,
    /// An owner's rule: its own word.
    Custom(String),
}

impl PiiType {
    /// Its word, as rows and params name it.
    pub fn word(&self) -> &str {
        match self {
            PiiType::Person => "person",
            PiiType::Place => "place",
            PiiType::Org => "org",
            PiiType::Email => "email",
            PiiType::Phone => "phone",
            PiiType::Card => "card",
            PiiType::Iban => "iban",
            PiiType::Tfn => "tfn",
            PiiType::Abn => "abn",
            PiiType::Secret => "secret",
            PiiType::Address => "address",
            PiiType::Custom(w) => w,
        }
    }

    pub fn parse(word: &str) -> PiiType {
        match word {
            "person" => PiiType::Person,
            "place" => PiiType::Place,
            "org" => PiiType::Org,
            "email" => PiiType::Email,
            "phone" => PiiType::Phone,
            "card" => PiiType::Card,
            "iban" => PiiType::Iban,
            "tfn" => PiiType::Tfn,
            "abn" => PiiType::Abn,
            "secret" => PiiType::Secret,
            "address" => PiiType::Address,
            other => PiiType::Custom(other.to_string()),
        }
    }

    /// The upper-case label of its masks.
    pub fn label(&self) -> String {
        self.word()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// The built-in types, in the order the step's params list them.
    pub const BUILT_IN: [&'static str; 11] = [
        "person", "place", "org", "email", "phone", "card", "iban", "tfn", "abn", "secret",
        "address",
    ];
}

/// How a type is masked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    Pseudonym,
    Redact,
    Keep,
}

impl How {
    pub fn word(self) -> &'static str {
        match self {
            How::Pseudonym => "pseudonym",
            How::Redact => "redact",
            How::Keep => "keep",
        }
    }

    pub fn parse(w: &str) -> Option<How> {
        match w {
            "pseudonym" => Some(How::Pseudonym),
            "redact" => Some(How::Redact),
            "keep" => Some(How::Keep),
            _ => None,
        }
    }
}

/// How each type is masked unless the step's params say otherwise: names, e-mail addresses and phone numbers get
/// pseudonyms (who's who stays readable), the rest is redacted.
pub fn default_how(t: &PiiType) -> How {
    match t {
        PiiType::Person | PiiType::Place | PiiType::Org | PiiType::Email | PiiType::Phone => {
            How::Pseudonym
        }
        _ => How::Redact,
    }
}

/// A span found in a text: its bytes in the text, its type, the rule that found it, and what its pseudonym is made
/// from (kept in memory only: it is never returned in a masked text's spans).
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub kind: PiiType,
    pub rule: String,
    norm: String,
    /// A mask made before, or a role label: left as it is.
    carried: bool,
}

impl Found {
    fn new(start: usize, end: usize, kind: PiiType, rule: &str, norm: String) -> Found {
        Found {
            start,
            end,
            kind,
            rule: rule.to_string(),
            norm,
            carried: false,
        }
    }

    /// A mask made before or a role label (left as it is), not something found.
    pub fn is_carried(&self) -> bool {
        self.carried
    }

    /// The span's text in `text`.
    pub fn text<'a>(&self, text: &'a str) -> &'a str {
        text.get(self.start..self.end).unwrap_or("")
    }
}

/// A masked span as a row keeps it: where the mask is in the masked text (characters), its type, the rule that found
/// it, how it was masked and the mask itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskSpan {
    pub field: String,
    pub start: usize,
    pub end: usize,
    #[serde(rename = "type")]
    pub kind: String,
    pub rule: String,
    pub how: String,
    pub mask: String,
}

// ------------------------------------------------------------------------------------------------ names

/// A name the graph (or a list rule) knows.
#[derive(Clone, Debug)]
struct NameEntry {
    kind: PiiType,
    /// What its pseudonym is made from: the entity's key, so its other names share it.
    key: String,
    /// It's also an everyday word: only taken capitalized, and not at a sentence's start.
    common: bool,
    rule: String,
}

/// The names to mask, by their words in lower case (`"priya raman"`), longest first when matched.
#[derive(Clone, Debug, Default)]
pub struct Names {
    by_words: HashMap<String, NameEntry>,
    max_words: usize,
}

/// Everyday English words that are also given names (and the like): taken as names only when capitalized away from a
/// sentence's start.
const COMMON: &[&str] = &[
    "may", "will", "mark", "bill", "grace", "hope", "joy", "art", "rose", "faith", "june", "april",
    "august", "summer", "dawn", "max", "sky", "rich", "frank", "jack", "pat", "sue", "don", "guy",
    "ray", "rob", "gene", "lily", "ruby", "page", "chase", "drew", "lane", "reed", "sage", "wade",
    "dean", "earl", "case", "cliff", "glen", "major", "miles", "penny", "ivy", "holly", "iris",
    "angel", "king", "beta", "amber", "autumn", "bob", "brook", "carol", "chip", "crystal",
    "destiny", "ed", "fern", "gay", "heather", "hunter", "jade", "jean", "jewel", "ken", "mason",
    "matt", "pearl", "price", "young",
];

/// The words of a text, in lower case, with their byte ranges: maximal runs of letters and digits (any script).
fn words(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            out.push((s, i, text[s..i].to_lowercase()));
        }
    }
    if let Some(s) = start {
        out.push((s, text.len(), text[s..].to_lowercase()));
    }
    out
}

/// A name's words joined by a space, in lower case ("Priya  Raman-Iyer" -> "priya raman iyer").
pub fn name_words(name: &str) -> String {
    words(name)
        .into_iter()
        .map(|(_, _, w)| w)
        .collect::<Vec<_>>()
        .join(" ")
}

impl Names {
    pub fn new() -> Names {
        Names::default()
    }

    /// A name of `kind`, its pseudonym made from `key` (names sharing a key share it). Names under two letters, or
    /// only digits, are left out; a name already there keeps its first kind and key.
    pub fn add(&mut self, name: &str, kind: PiiType, key: &str, rule: &str) {
        let w = name_words(name);
        if w.chars().count() < 2 || w.chars().all(|c| c.is_numeric() || c == ' ') {
            return;
        }
        let n = w.split(' ').count();
        let common = n == 1 && COMMON.contains(&w.as_str());
        self.max_words = self.max_words.max(n);
        self.by_words.entry(w).or_insert(NameEntry {
            kind,
            key: key.to_string(),
            common,
            rule: rule.to_string(),
        });
    }

    pub fn len(&self) -> usize {
        self.by_words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_words.is_empty()
    }

    /// The names' fingerprint (for what depends on them): the SHA-256 of their words, kinds and keys, sorted.
    pub fn digest(&self) -> String {
        let mut all: Vec<String> = self
            .by_words
            .iter()
            .map(|(w, e)| format!("{w}\t{}\t{}\n", e.kind.word(), e.key))
            .collect();
        all.sort();
        fusion_flow::memo::sha256_hex(all.concat().as_bytes())
    }
}

/// Whether the byte `at` starts a sentence: the text's start, a line's start, or after `.`, `?`, `!` (and spaces), or
/// right after a role label.
fn sentence_start(text: &str, at: usize) -> bool {
    let before = text[..at].trim_end_matches([' ', '\t', '"', '\'', '(', '“']);
    before.is_empty() || before.ends_with(['.', '?', '!', '\n', ':'])
}

fn find_names(text: &str, names: &Names, out: &mut Vec<Found>) {
    if names.by_words.is_empty() {
        return;
    }
    let cased = text.chars().any(char::is_uppercase);
    let ws = words(text);
    let mut i = 0;
    while i < ws.len() {
        let mut taken = 0;
        for n in (1..=names.max_words.min(ws.len() - i)).rev() {
            let key: Vec<&str> = ws[i..i + n].iter().map(|w| w.2.as_str()).collect();
            let Some(e) = names.by_words.get(&key.join(" ")) else {
                continue;
            };
            let (start, end) = (ws[i].0, ws[i + n - 1].1);
            // the words must be one name: only spaces (or a hyphen, an apostrophe, a dot) between them
            let joined = text[start..end]
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '.' | '’'));
            if !joined {
                continue;
            }
            let first = text[start..].chars().next().unwrap_or(' ');
            // (a script without capitals counts as capitalized)
            let capital = !first.is_lowercase();
            if cased && !capital {
                continue;
            }
            if e.common && (!capital || !cased || sentence_start(text, start)) {
                continue;
            }
            out.push(Found::new(
                start,
                end,
                e.kind.clone(),
                &e.rule,
                e.key.clone(),
            ));
            taken = n;
            break;
        }
        i += taken.max(1);
    }
}

// ------------------------------------------------------------------------------------------------ patterns

/// A pattern of this file's own (None only if it were written wrong: the tests compile every one).
fn re(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

/// The matches of one of this file's patterns.
fn hits<'t>(
    pattern: &'static Option<Regex>,
    text: &'t str,
) -> impl Iterator<Item = regex::Match<'t>> {
    pattern.iter().flat_map(move |r| r.find_iter(text))
}

fn named(pattern: &'static Option<Regex>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|r| r.is_match(text))
}

static MASKS: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r"\[[A-Z][A-Z0-9_]*(?:_[0-9a-f]{6})?\]"));
static ROLES: LazyLock<Option<Regex>> = LazyLock::new(|| re(r"(?m)^(?:Me|Other \d{1,3}): "));
static URLS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:https?|ftps?|sftp|ssh|wss?|postgres(?:ql)?|mysql|mongodb(?:\+srv)?|redis|amqps?)://[^\s<>]+",
    )
});
static QUERY_SECRET: LazyLock<Option<Regex>> = LazyLock::new(|| {
    re(
        r"(?i)[?&](?:token|access_token|refresh_token|id_token|api_key|apikey|key|secret|client_secret|password|passwd|pwd|sig|signature|auth|session|sid|code)=([^&#\s]+)",
    )
});
static EMAIL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    // (letters of any script: internationalized addresses and domains)
    re(
        r"\b[\p{L}\p{N}][\p{L}\p{N}._%+-]*@[\p{L}\p{N}](?:[\p{L}\p{N}-]*[\p{L}\p{N}])?(?:\.[\p{L}\p{N}](?:[\p{L}\p{N}-]*[\p{L}\p{N}])?)*\.\p{L}{2,24}\b",
    )
});
static SPOKEN_EMAIL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    re(
        r"(?i)\b([a-z0-9][a-z0-9_-]*(?:\s+dot\s+[a-z0-9][a-z0-9_-]*)*)\s+at\s+([a-z0-9][a-z0-9-]*(?:\s+dot\s+[a-z0-9][a-z0-9-]*)*)\s+dot\s+(com|org|net|io|ai|au|co|edu|gov|uk|nz|pk|in|info|biz|me|dev|app)\b",
    )
});
static EMAIL_WORDS: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r"(?i)\b(?:e-?mail|mail\s+me|address)\b"));
static DIGIT_RUN: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r"\+?\(?\d+\)?\d*(?:[ .-]\(?\d+\)?\d*)*"));
static IBAN: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r"\b[A-Z]{2}[0-9]{2}(?: ?[A-Z0-9]){10,30}"));
static ADDRESS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    re(
        r"\b(?:(?:Unit|Apt|Apartment|Suite|Level|Flat|Shop)\s+\d{1,4}[A-Za-z]?,?\s+)?\d{1,5}[A-Za-z]?(?:[/-]\d{1,5}[A-Za-z]?)?\s+(?:[A-Z][a-z'’]+\s+){1,3}(?:Street|St|Road|Rd|Avenue|Ave|Lane|Ln|Drive|Dr|Court|Ct|Place|Pl|Boulevard|Blvd|Parade|Pde|Crescent|Cres|Terrace|Tce|Highway|Hwy|Way|Close|Circuit|Cct|Grove|Square|Sq|Esplanade|Esp|Mews|Row|Walk|Rise|Track)\b\.?",
    )
});
static PO_BOX: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r"(?i)\bP\.?\s?O\.?\s+Box\s+\d{1,6}\b"));
static TFN_WORDS: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r"(?i)\b(?:TFN|tax\s+file(?:\s+number)?)\b"));
static ABN_WORDS: LazyLock<Option<Regex>> =
    LazyLock::new(|| re(r"(?i)\b(?:ABN|business\s+number)\b"));

fn find_masks_and_roles(text: &str, out: &mut Vec<Found>) {
    for m in hits(&MASKS, text) {
        let inner = m.as_str().trim_start_matches('[').trim_end_matches(']');
        let (label, how) = match inner.rsplit_once('_') {
            Some((l, h)) if h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()) => {
                (l, How::Pseudonym)
            }
            _ => (inner, How::Redact),
        };
        let mut f = Found::new(
            m.start(),
            m.end(),
            PiiType::parse(&label.to_lowercase()),
            "mask",
            how.word().to_string(),
        );
        f.carried = true;
        out.push(f);
    }
    for m in hits(&ROLES, text) {
        let mut f = Found::new(
            m.start(),
            m.end(),
            PiiType::Custom("role".into()),
            "role",
            String::new(),
        );
        f.carried = true;
        out.push(f);
    }
}

fn find_url_secrets(text: &str, out: &mut Vec<Found>) {
    for m in hits(&URLS, text) {
        let url = m
            .as_str()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '"']);
        let base = m.start();
        if let Some(rest_at) = url.find("://") {
            let after = rest_at + 3;
            let authority_end = url[after..]
                .find(['/', '?', '#'])
                .map_or(url.len(), |i| after + i);
            if let Some(at) = url[after..authority_end].rfind('@') {
                let userinfo = &url[after..after + at];
                if userinfo.contains(':') {
                    out.push(Found::new(
                        base + after,
                        base + after + at,
                        PiiType::Secret,
                        "url.userinfo",
                        userinfo.to_string(),
                    ));
                }
            }
        }
        for c in QUERY_SECRET.iter().flat_map(|r| r.captures_iter(url)) {
            if let Some(v) = c.get(1) {
                out.push(Found::new(
                    base + v.start(),
                    base + v.end(),
                    PiiType::Secret,
                    "url.query",
                    v.as_str().to_string(),
                ));
            }
        }
    }
}

/// API keys, tokens, private keys and passwords by their shapes (secrets.rs, ADR-126).
fn find_known_secrets(text: &str, out: &mut Vec<Found>) {
    for s in crate::secrets::find(text) {
        out.push(Found::new(
            s.start,
            s.end,
            PiiType::Secret,
            &format!("secret.{}", s.rule),
            text[s.start..s.end].to_string(),
        ));
    }
}

fn find_emails(text: &str, out: &mut Vec<Found>) {
    for m in hits(&EMAIL, text) {
        // (`ssh://git@host`: a URL's user, not an e-mail address)
        if text[..m.start()].ends_with("://") {
            continue;
        }
        out.push(Found::new(
            m.start(),
            m.end(),
            PiiType::Email,
            "email",
            m.as_str().to_lowercase(),
        ));
    }
    for c in SPOKEN_EMAIL.iter().flat_map(|r| r.captures_iter(text)) {
        let Some(m) = c.get(0) else { continue };
        // said aloud, only where it's said to be an e-mail address (the 40 characters before)
        let from = text[..m.start()]
            .char_indices()
            .rev()
            .nth(39)
            .map_or(0, |(i, _)| i);
        if !named(&EMAIL_WORDS, &text[from..m.end()]) {
            continue;
        }
        let dots = |s: &str| {
            s.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                .replace(" dot ", ".")
        };
        let (Some(local), Some(domain), Some(tld)) = (c.get(1), c.get(2), c.get(3)) else {
            continue;
        };
        let norm = format!(
            "{}@{}.{}",
            dots(local.as_str()),
            dots(domain.as_str()),
            tld.as_str().to_lowercase()
        );
        out.push(Found::new(
            m.start(),
            m.end(),
            PiiType::Email,
            "email.spoken",
            norm,
        ));
    }
}

/// Luhn's check (card numbers).
pub fn luhn(digits: &[u8]) -> bool {
    let mut sum = 0u32;
    for (i, d) in digits.iter().rev().enumerate() {
        let mut x = u32::from(*d);
        if i % 2 == 1 {
            x *= 2;
            if x > 9 {
                x -= 9;
            }
        }
        sum += x;
    }
    !digits.is_empty() && sum.is_multiple_of(10)
}

/// A card network's prefix (IIN): Visa, Mastercard, American Express, Discover, JCB, Diners Club, UnionPay, Maestro.
fn card_prefix(d: &[u8]) -> bool {
    let n = |k: usize| -> u32 { d.iter().take(k).fold(0, |a, x| a * 10 + u32::from(*x)) };
    let len = d.len();
    match d.first() {
        Some(4) => matches!(len, 13 | 16 | 19),
        Some(5) => (51..=55).contains(&n(2)) && len == 16,
        Some(2) => (2221..=2720).contains(&n(4)) && len == 16,
        Some(3) => {
            (matches!(n(2), 34 | 37) && len == 15)
                || (n(2) == 35 && (16..=19).contains(&len))
                || ((matches!(n(2), 36 | 38 | 39) || (300..=305).contains(&n(3)))
                    && (14..=19).contains(&len))
        }
        Some(6) => {
            (n(4) == 6011 || n(2) == 65 || (644..=649).contains(&n(3)) || n(2) == 62 || n(2) == 67)
                && (16..=19).contains(&len)
        }
        _ => false,
    }
}

/// The ATO's TFN check: weights 1 4 3 7 5 8 6 9 10 (nine digits) or 10 7 8 4 6 3 5 1 (eight), mod 11.
pub fn tfn_ok(d: &[u8]) -> bool {
    let w: &[u32] = match d.len() {
        9 => &[1, 4, 3, 7, 5, 8, 6, 9, 10],
        8 => &[10, 7, 8, 4, 6, 3, 5, 1],
        _ => return false,
    };
    let sum: u32 = d.iter().zip(w).map(|(x, w)| u32::from(*x) * w).sum();
    sum.is_multiple_of(11) && d.iter().any(|x| *x != d[0])
}

/// The ABN check: one taken from the first digit, weights 10 1 3 5 7 9 11 13 15 17 19, mod 89.
pub fn abn_ok(d: &[u8]) -> bool {
    if d.len() != 11 || d[0] == 0 {
        return false;
    }
    let w = [10u32, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19];
    let sum: u32 = d
        .iter()
        .enumerate()
        .map(|(i, x)| (u32::from(*x) - u32::from(i == 0)) * w[i])
        .sum();
    sum.is_multiple_of(89)
}

/// The digit groups of a run (`(03) 9123-4567` -> [2, 4, 4]... with the parentheses' digits as a group).
fn groups(run: &str) -> Vec<usize> {
    run.split(|c: char| !c.is_ascii_digit())
        .filter(|g| !g.is_empty())
        .map(str::len)
        .collect()
}

/// Whether a word that names the number comes in the 30 characters before it.
fn named_before(text: &str, start: usize, words: &'static Option<Regex>) -> bool {
    let from = text[..start]
        .char_indices()
        .rev()
        .nth(29)
        .map_or(0, |(i, _)| i);
    named(words, &text[from..start])
}

/// The phone number in a run's digits, normalized with its country code (the digits only), and the rule; or None.
fn phone_of(run: &str, d: &[u8], g: &[usize]) -> Option<(String, &'static str)> {
    let digits: String = d.iter().map(|x| char::from(b'0' + x)).collect();
    let len = d.len();
    if run.starts_with('+') {
        // E.164: a country code and the number, 8 to 15 digits, written in at least two groups or 10 or more digits
        return match len {
            11 if digits.starts_with("61") => Some((digits, "phone.au")),
            8..=15 if g.len() >= 2 || len >= 10 => Some((digits, "phone.intl")),
            _ => None,
        };
    }
    let first2 = digits.get(..2).unwrap_or("");
    match len {
        // Australian mobiles and landlines, written with the leading 0
        10 if first2 == "04" || matches!(first2, "02" | "03" | "07" | "08") => {
            Some((format!("61{}", &digits[1..]), "phone.au"))
        }
        10 if digits.starts_with("1300") || digits.starts_with("1800") => {
            Some((digits, "phone.au"))
        }
        // North American 3-3-4 (an area code and an exchange that don't start with 0 or 1)
        10 if g == [3, 3, 4] && d[0] >= 2 && d[3] >= 2 => {
            Some((format!("1{digits}"), "phone.nanp"))
        }
        // Pakistan's mobiles (0300 1234567) and landlines (042 35761234), written with the leading 0
        11 if matches!(first2, "03" | "04" | "05" | "06") => {
            Some((format!("92{}", &digits[1..]), "phone.pk"))
        }
        // the UK's, the same length (020 7946 0958, 07700 900123)
        11 if matches!(first2, "01" | "02" | "07" | "08") => {
            Some((format!("44{}", &digits[1..]), "phone.uk"))
        }
        11 if g == [1, 3, 3, 4] && d[0] == 1 && d[1] >= 2 && d[4] >= 2 => {
            Some((digits, "phone.nanp"))
        }
        _ => None,
    }
}

fn find_digit_runs(text: &str, out: &mut Vec<Found>) {
    for m in hits(&DIGIT_RUN, text) {
        let mut run = m.as_str();
        let mut start = m.start();
        // a run may start with "(" that isn't the number's ("(call 0412 345 678)" is fine: the run starts at a digit)
        let trimmed = run.trim_end_matches(['.', '-', ' ', ')']);
        let end = start + trimmed.len();
        run = trimmed;
        if run.starts_with('(') && !run.contains(')') {
            run = &run[1..];
            start += 1;
        }
        // a run glued to letters is part of a code or an identifier (`INV0412345678`, an IBAN without spaces)
        let glued = text[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_alphabetic)
            || text[end..].chars().next().is_some_and(char::is_alphabetic);
        if glued {
            continue;
        }
        let d: Vec<u8> = run
            .bytes()
            .filter(u8::is_ascii_digit)
            .map(|b| b - b'0')
            .collect();
        let g = groups(run);
        if d.len() < 8 {
            continue;
        }
        let digits: String = d.iter().map(|x| char::from(b'0' + x)).collect();
        // a card number, whole or with more digits after it (a date, a code): the longest prefix that ends a group
        if (13..=19).contains(&d.len()) && luhn(&d) && card_prefix(&d) && !run.starts_with('+') {
            out.push(Found::new(start, end, PiiType::Card, "card.luhn", digits));
            continue;
        }
        if d.len() > 19 {
            let mut taken = false;
            let mut seen = 0usize;
            for (i, c) in run.char_indices() {
                if c.is_ascii_digit() {
                    seen += 1;
                    let next = run[i + 1..].chars().next();
                    let ends_group = !next.is_some_and(|n| n.is_ascii_digit());
                    if ends_group
                        && (13..=19).contains(&seen)
                        && luhn(&d[..seen])
                        && card_prefix(&d[..seen])
                    {
                        out.push(Found::new(
                            start,
                            start + i + 1,
                            PiiType::Card,
                            "card.luhn",
                            digits[..seen].to_string(),
                        ));
                        taken = true;
                        break;
                    }
                }
            }
            if taken {
                continue;
            }
        }
        if d.len() == 11
            && abn_ok(&d)
            && (g == [2, 3, 3, 3] || named_before(text, start, &ABN_WORDS))
        {
            out.push(Found::new(start, end, PiiType::Abn, "abn.checksum", digits));
            continue;
        }
        if (8..=9).contains(&d.len())
            && tfn_ok(&d)
            && ((d.len() == 9 && g == [3, 3, 3]) || named_before(text, start, &TFN_WORDS))
        {
            out.push(Found::new(start, end, PiiType::Tfn, "tfn.checksum", digits));
            continue;
        }
        if let Some((norm, rule)) = phone_of(run, &d, &g) {
            out.push(Found::new(start, end, PiiType::Phone, rule, norm));
        }
    }
}

/// IBAN lengths by country (ISO 13616's registry, the countries most often met).
fn iban_length(country: &str) -> Option<usize> {
    Some(match country {
        "AD" | "CZ" | "ES" | "MD" | "PK" | "RO" | "SA" | "SE" | "SK" | "TN" | "VG" => 24,
        "AE" | "GI" | "IL" => 23,
        "AT" | "BA" | "EE" | "KZ" | "LT" | "LU" | "XK" => 20,
        "AZ" | "CY" | "DO" | "GT" | "HU" | "LB" | "PL" => 28,
        "BE" => 16,
        "BG" | "BH" | "CR" | "DE" | "GB" | "GE" | "IE" | "ME" | "RS" => 22,
        "BR" | "EG" | "PS" | "QA" | "UA" => 29,
        "CH" | "HR" | "LI" | "LV" => 21,
        "DK" | "FI" | "FO" | "GL" | "NL" => 18,
        "FR" | "GR" | "IT" | "MC" | "MR" | "SM" => 27,
        "IS" | "TR" => 26,
        "JO" | "KW" | "MU" => 30,
        "MK" | "SI" => 19,
        "MT" => 31,
        "NO" => 15,
        "PT" => 25,
        _ => return None,
    })
}

/// mod 97 of an IBAN rearranged (its first four characters moved to the end, letters as 10..35).
pub fn iban_ok(iban: &str) -> bool {
    let b = iban.as_bytes();
    if b.len() < 15 || !b.iter().all(u8::is_ascii_alphanumeric) {
        return false;
    }
    let mut rem: u32 = 0;
    for c in b[4..].iter().chain(&b[..4]) {
        let v = match c {
            b'0'..=b'9' => u32::from(c - b'0'),
            b'A'..=b'Z' => u32::from(c - b'A') + 10,
            _ => return false,
        };
        rem = if v >= 10 {
            (rem * 100 + v) % 97
        } else {
            (rem * 10 + v) % 97
        };
    }
    rem == 1
}

fn find_ibans(text: &str, out: &mut Vec<Found>) {
    for m in hits(&IBAN, text) {
        let s = m.as_str();
        let Some(len) = iban_length(&s[..2]) else {
            continue;
        };
        // take exactly the country's length (a word in capitals may follow)
        let mut chars = 0usize;
        let mut end = None;
        for (i, c) in s.char_indices() {
            if c != ' ' {
                chars += 1;
                if chars == len {
                    end = Some(i + c.len_utf8());
                    break;
                }
            }
        }
        let Some(end) = end else { continue };
        let candidate: String = s[..end].chars().filter(|c| *c != ' ').collect();
        let after = s[end..].chars().next();
        if after.is_some_and(|c| c.is_ascii_alphanumeric()) {
            continue; // the IBAN would run on into more characters: not one
        }
        if iban_ok(&candidate) {
            out.push(Found::new(
                m.start(),
                m.start() + end,
                PiiType::Iban,
                "iban.mod97",
                candidate,
            ));
        }
    }
}

fn find_addresses(text: &str, out: &mut Vec<Found>) {
    for m in hits(&ADDRESS, text).chain(hits(&PO_BOX, text)) {
        out.push(Found::new(
            m.start(),
            m.end(),
            PiiType::Address,
            "address",
            name_words(m.as_str()),
        ));
    }
}

// ------------------------------------------------------------------------------------------------ the owner's rules

/// One of the owner's rules (`pii_rules`): a regular expression, or a list of words (each a name of its own).
#[derive(Clone, Debug)]
pub struct Rule {
    pub name: String,
    pub how: How,
    re: Option<Regex>,
}

impl Rule {
    /// A rule from its row; a list becomes names (added to `names`), a pattern that doesn't compile is refused.
    pub fn from_row(
        name: &str,
        kind: &str,
        pattern: &str,
        how: How,
        names: &mut Names,
    ) -> Result<Option<Rule>, String> {
        let word = name_words(name).replace(' ', "_");
        if word.is_empty() {
            return Err(format!("the PII rule '{name}' has no name to mask with"));
        }
        match kind {
            "regex" => {
                let re = Regex::new(pattern).map_err(|e| format!("the PII rule '{name}': {e}"))?;
                Ok(Some(Rule {
                    name: word,
                    how,
                    re: Some(re),
                }))
            }
            "list" => {
                let items: Vec<String> = match serde_json::from_str::<Vec<String>>(pattern) {
                    Ok(v) => v,
                    Err(_) => pattern.lines().map(str::to_string).collect(),
                };
                for item in items.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    names.add(
                        item,
                        PiiType::Custom(word.clone()),
                        &format!("{word}:{}", name_words(item)),
                        &format!("rule.{word}"),
                    );
                }
                // (its words are names now; the rule stays for how they're masked)
                Ok(Some(Rule {
                    name: word,
                    how,
                    re: None,
                }))
            }
            other => Err(format!(
                "the PII rule '{name}': kind {other:?} isn't regex or list"
            )),
        }
    }
}

fn find_rules(text: &str, rules: &[Rule], out: &mut Vec<Found>) {
    for r in rules {
        let Some(re) = &r.re else { continue };
        for m in re.find_iter(text).filter(|m| !m.is_empty()) {
            out.push(Found::new(
                m.start(),
                m.end(),
                PiiType::Custom(r.name.clone()),
                &format!("rule.{}", r.name),
                m.as_str().to_lowercase(),
            ));
        }
    }
}

// ------------------------------------------------------------------------------------------------ the masker

/// Everything found in a text, overlaps resolved (most certain first; the earliest, then the longest, within a
/// detector), in order. Masks made before and role labels come back `carried`.
pub fn find(text: &str, names: &Names, rules: &[Rule]) -> Vec<Found> {
    let mut accepted: Vec<Found> = Vec::new();
    let take = |mut found: Vec<Found>, accepted: &mut Vec<Found>| {
        found.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        for f in found {
            if f.end > f.start && !accepted.iter().any(|a| f.start < a.end && a.start < f.end) {
                accepted.push(f);
            }
        }
    };
    let mut v = Vec::new();
    find_masks_and_roles(text, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_url_secrets(text, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_known_secrets(text, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_emails(text, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_ibans(text, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_digit_runs(text, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_addresses(text, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_rules(text, rules, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    find_names(text, names, &mut v);
    take(std::mem::take(&mut v), &mut accepted);
    accepted.sort_by_key(|f| f.start);
    accepted
}

/// What the masker is given: the names, the owner's rules, the dataset's key and how each type is masked.
pub struct Masker {
    pub names: Names,
    pub rules: Vec<Rule>,
    key: DatasetKey,
    how: BTreeMap<String, How>,
}

impl Masker {
    pub fn new(names: Names, rules: Vec<Rule>, key: DatasetKey) -> Masker {
        Masker {
            names,
            rules,
            key,
            how: BTreeMap::new(),
        }
    }

    /// How a type is masked: the params' word for it, else the rule's own (an owner's rule), else the default.
    pub fn set_how(&mut self, kind: &str, how: How) {
        self.how.insert(kind.to_string(), how);
    }

    fn how_of(&self, f: &Found) -> How {
        if let Some(h) = self.how.get(f.kind.word()) {
            return *h;
        }
        if let PiiType::Custom(w) = &f.kind
            && let Some(r) = self.rules.iter().find(|r| &r.name == w)
        {
            return r.how;
        }
        default_how(&f.kind)
    }

    /// The text with every span found masked, and the masks' spans (in the masked text, in characters) under
    /// `field`. Masks already there are listed too (rule `mask`), so a row's spans name every mask in it.
    pub fn mask(&self, field: &str, text: &str) -> (String, Vec<MaskSpan>) {
        // the numbers the owner keeps hidden on their documents, whatever the rules say (ADR-148)
        let clean = fusion_config::screen::text(text);
        let text = clean.as_deref().unwrap_or(text);
        let found = find(text, &self.names, &self.rules);
        let mut out = String::with_capacity(text.len());
        let mut spans = Vec::new();
        let mut at = 0usize; // bytes of text copied
        let mut chars = 0usize; // characters written
        for f in found {
            let before = &text[at..f.start];
            out.push_str(before);
            chars += before.chars().count();
            if f.carried {
                let own = f.text(text);
                if f.rule == "mask" {
                    spans.push(MaskSpan {
                        field: field.to_string(),
                        start: chars,
                        end: chars + own.chars().count(),
                        kind: f.kind.word().to_string(),
                        rule: "mask".into(),
                        how: f.norm.clone(),
                        mask: own.to_string(),
                    });
                }
                out.push_str(own);
                chars += own.chars().count();
                at = f.end;
                continue;
            }
            let how = self.how_of(&f);
            let replacement = match how {
                How::Keep => f.text(text).to_string(),
                How::Redact => format!("[{}]", f.kind.label()),
                How::Pseudonym => self.key.pseudonym(f.kind.word(), &f.norm),
            };
            let n = replacement.chars().count();
            if how != How::Keep {
                spans.push(MaskSpan {
                    field: field.to_string(),
                    start: chars,
                    end: chars + n,
                    kind: f.kind.word().to_string(),
                    rule: f.rule.clone(),
                    how: how.word().to_string(),
                    mask: replacement.clone(),
                });
            }
            out.push_str(&replacement);
            chars += n;
            at = f.end;
        }
        out.push_str(&text[at..]);
        (out, spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_compiles() {
        for (name, p) in [
            ("masks", &*MASKS),
            ("roles", &*ROLES),
            ("urls", &*URLS),
            ("query", &*QUERY_SECRET),
            ("email", &*EMAIL),
            ("spoken email", &*SPOKEN_EMAIL),
            ("email words", &*EMAIL_WORDS),
            ("digits", &*DIGIT_RUN),
            ("iban", &*IBAN),
            ("address", &*ADDRESS),
            ("po box", &*PO_BOX),
            ("tfn words", &*TFN_WORDS),
            ("abn words", &*ABN_WORDS),
        ] {
            assert!(p.is_some(), "{name}");
        }
    }

    #[test]
    fn checksums() {
        let digits = |s: &str| -> Vec<u8> {
            s.bytes()
                .filter(u8::is_ascii_digit)
                .map(|b| b - b'0')
                .collect()
        };
        assert!(luhn(&digits("4111 1111 1111 1111")) && card_prefix(&digits("4111111111111111")));
        assert!(luhn(&digits("3782 822463 10005")) && card_prefix(&digits("378282246310005")));
        assert!(!luhn(&digits("4111 1111 1111 1112")));
        assert!(tfn_ok(&digits("123 456 782")) && !tfn_ok(&digits("123 456 789")));
        assert!(abn_ok(&digits("51 824 753 556")) && !abn_ok(&digits("51 824 753 557")));
        assert!(iban_ok("GB82WEST12345698765432") && !iban_ok("GB83WEST12345698765432"));
        assert!(iban_ok("DE89370400440532013000"));
    }

    #[test]
    fn masks_and_roles_stay() {
        let mut names = Names::new();
        names.add("Person", PiiType::Person, "kg:person", "graph.person");
        let m = Masker::new(
            names,
            Vec::new(),
            crate::keys::InstallKey::from_bytes([7; 32]).dataset("d"),
        );
        let (text, spans) = m.mask("output", "Me: ask [PERSON_3f2a9c] about [CARD].");
        assert_eq!(text, "Me: ask [PERSON_3f2a9c] about [CARD].");
        assert_eq!(spans.len(), 2);
        assert_eq!(
            (spans[0].start, spans[0].end, spans[0].kind.as_str()),
            (8, 23, "person")
        );
        assert_eq!(
            (spans[1].how.as_str(), spans[1].kind.as_str()),
            ("redact", "card")
        );
    }

    #[test]
    fn positions_count_characters() {
        let mut names = Names::new();
        names.add("Zoë Ångström", PiiType::Person, "kg:zoe", "graph.person");
        let m = Masker::new(
            names,
            Vec::new(),
            crate::keys::InstallKey::from_bytes([7; 32]).dataset("d"),
        );
        let (text, spans) = m.mask("input", "Ça va, Zoë Ångström? Écris à zoë@example.com.");
        let chars: Vec<char> = text.chars().collect();
        for s in &spans {
            let got: String = chars[s.start..s.end].iter().collect();
            assert_eq!(got, s.mask);
        }
        assert_eq!(spans.len(), 2, "{text}");
        assert!(
            !text.contains("Zoë") && !text.contains("example.com"),
            "{text}"
        );
    }
}
