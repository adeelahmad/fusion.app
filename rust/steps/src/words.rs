//! Text as atomic nodes (ADR-087), from the owner's analysis scripts. Each reads the text that comes in, or else the
//! text found in the resource (a document's pages, an email, OCR, captions; a recording's transcript):
//!
//! - `text.keywords` (extract): the key phrases (RAKE: runs of words between stop words and punctuation, scored by
//!   how their words keep company), as words to search.
//! - `text.links` (extract): web addresses, email addresses and their domains.
//! - `text.clean` (derive): OCR'd text tidied: words broken over lines joined, lines of a paragraph put together,
//!   the usual misreadings ("l'm") fixed, spaces collapsed.
//! - `text.sentiment` (extract): how positive or negative the words are, VADER's way (its MIT lexicon, built in):
//!   documents, emails and web pages only, from the words alone; never from a face or a voice.
//! - `text.entities` (extract): the people, places, organisations, dates and things named, by the model Settings ›
//!   AI names (local by default), each with its type.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock};

use fusion_flow::step::{
    Class, Inputs, NewFacts, NewText, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, ResourceView, Role, StepError};
use fusion_ml::sentiment;
use fusion_reads::py::{dict, s};
use serde_json::{Value, json};

use crate::app_of;
use crate::llm::{self, Model, extra_for, json_answer, server_of, with_model};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Keywords::new()),
        Arc::new(Links::new()),
        Arc::new(Clean::new()),
        Arc::new(Sentiment::new()),
        Arc::new(Entities::new()),
    ]
}

pub(crate) const GROUP: &str = "take-in/text";

fn text_in() -> Port {
    Port::new("text", PortType::Text)
        .optional()
        .doc("the text (none: the text found in the resource)")
}

/// The text a node reads: its input, else the resource's.
pub(crate) fn the_text(ctx: &StepCtx<'_>, inputs: &Inputs) -> Result<String, StepError> {
    if let Some(v) = inputs.get("text").filter(|v| !v.is_null()) {
        return Ok(llm::as_text(v));
    }
    let app = app_of(ctx.env).ok_or_else(llm::no_app)?;
    Ok(llm::resource_text(app, ctx.resource)?.text())
}

// ------------------------------------------------------------------------------------------------ text.keywords

/// English stop words (RAKE's split points).
const STOP: &[&str] = &[
    "a",
    "about",
    "above",
    "after",
    "again",
    "against",
    "all",
    "am",
    "an",
    "and",
    "any",
    "are",
    "as",
    "at",
    "be",
    "because",
    "been",
    "before",
    "being",
    "below",
    "between",
    "both",
    "but",
    "by",
    "can",
    "could",
    "did",
    "do",
    "does",
    "doing",
    "down",
    "during",
    "each",
    "few",
    "for",
    "from",
    "further",
    "had",
    "has",
    "have",
    "having",
    "he",
    "her",
    "here",
    "hers",
    "herself",
    "him",
    "himself",
    "his",
    "how",
    "i",
    "if",
    "in",
    "into",
    "is",
    "it",
    "its",
    "itself",
    "just",
    "me",
    "more",
    "most",
    "my",
    "myself",
    "no",
    "nor",
    "not",
    "now",
    "of",
    "off",
    "on",
    "once",
    "only",
    "or",
    "other",
    "our",
    "ours",
    "ourselves",
    "out",
    "over",
    "own",
    "same",
    "she",
    "should",
    "so",
    "some",
    "such",
    "than",
    "that",
    "the",
    "their",
    "theirs",
    "them",
    "themselves",
    "then",
    "there",
    "these",
    "they",
    "this",
    "those",
    "through",
    "to",
    "too",
    "under",
    "until",
    "up",
    "very",
    "was",
    "we",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "whom",
    "why",
    "will",
    "with",
    "would",
    "you",
    "your",
    "yours",
    "yourself",
    "yourselves",
    "also",
    "may",
    "might",
    "must",
    "shall",
    "us",
    "yes",
    "ok",
    "okay",
    "like",
    "get",
    "got",
    "one",
    "really",
    "well",
    "going",
    "know",
    "think",
    "say",
    "said",
    "thing",
    "things",
    "lot",
    "yeah",
    "um",
    "uh",
];

/// Key phrases by RAKE (Rose et al. 2010): candidate phrases are runs of words between stop words and punctuation
/// (at most `max_words` long); a word scores its degree over its frequency; a phrase the sum of its words'. The top
/// `n`, each with its score, best first.
pub fn keywords(text: &str, n: usize, max_words: usize) -> Vec<(String, f64)> {
    let mut phrases: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let flush = |cur: &mut Vec<String>, phrases: &mut Vec<Vec<String>>| {
        if !cur.is_empty() && cur.len() <= max_words {
            phrases.push(std::mem::take(cur));
        }
        cur.clear();
    };
    let mut word = String::new();
    let end_word = |word: &mut String, cur: &mut Vec<String>, phrases: &mut Vec<Vec<String>>| {
        if word.is_empty() {
            return;
        }
        let w = word.to_lowercase();
        word.clear();
        let numeric = w.chars().all(|c| c.is_ascii_digit());
        if STOP.contains(&w.as_str()) || numeric || w.chars().count() < 2 {
            flush(cur, phrases);
        } else {
            cur.push(w);
        }
    };
    for c in text.chars() {
        if c.is_alphanumeric() || c == '\'' || c == '-' {
            word.push(c);
        } else {
            end_word(&mut word, &mut cur, &mut phrases);
            if !c.is_whitespace() {
                flush(&mut cur, &mut phrases);
            }
        }
    }
    end_word(&mut word, &mut cur, &mut phrases);
    flush(&mut cur, &mut phrases);
    let mut freq: HashMap<&str, f64> = HashMap::new();
    let mut degree: HashMap<&str, f64> = HashMap::new();
    for p in &phrases {
        for w in p {
            *freq.entry(w.as_str()).or_insert(0.0) += 1.0;
            *degree.entry(w.as_str()).or_insert(0.0) += p.len() as f64;
        }
    }
    let mut scored: BTreeMap<String, f64> = BTreeMap::new();
    for p in &phrases {
        let score: f64 = p
            .iter()
            .map(|w| degree[w.as_str()] / freq[w.as_str()])
            .sum();
        scored.insert(p.join(" "), score);
    }
    let mut out: Vec<(String, f64)> = scored.into_iter().collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.truncate(n);
    out.into_iter()
        .map(|(p, s)| (p, (s * 100.0).round() / 100.0))
        .collect()
}

/// `text.keywords`: the key phrases.
pub struct Keywords {
    spec: StepSpec,
}

impl Keywords {
    pub fn new() -> Keywords {
        Keywords {
            spec: StepSpec::new("text.keywords", 1, Class::Cpu)
                .title("Key phrases")
                .doc(
                    "The phrases that say what a text is about (RAKE, English; no model), best first, kept as words \
                     to search and as the fact keywords. Fast enough for every document, email and transcript.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("keywords", PortType::Tags).doc("[{label, score}]"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "n": {"type": "integer", "minimum": 1, "maximum": 200, "default": 15, "title": "How many"},
                        "max_words": {"type": "integer", "minimum": 1, "maximum": 8, "default": 4, "title": "Longest phrase (words)"}
                    }
                })),
        }
    }
}

impl Default for Keywords {
    fn default() -> Keywords {
        Keywords::new()
    }
}

#[async_trait::async_trait]
impl Step for Keywords {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let n = usize::try_from(ctx.params.get("n").and_then(Value::as_u64).unwrap_or(15))
            .unwrap_or(15)
            .clamp(1, 200);
        let max_words = usize::try_from(
            ctx.params
                .get("max_words")
                .and_then(Value::as_u64)
                .unwrap_or(4),
        )
        .unwrap_or(4)
        .clamp(1, 8);
        let text = the_text(&ctx, &inputs)?;
        let found = keywords(&text, n, max_words);
        let items: Vec<Value> = found
            .iter()
            .map(|(p, s)| json!({"label": p, "score": s}))
            .collect();
        let mut out = StepOutputs::default();
        if !found.is_empty() {
            out.texts.push(NewText {
                kind: "keyword".into(),
                text: found
                    .iter()
                    .map(|(p, _)| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                ..NewText::default()
            });
            out.facts.push(NewFacts {
                source: FactSource::Derived,
                data: json!({"keywords": found.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>()}),
                confidence: None,
            });
        }
        Ok(out.value("keywords", Value::Array(items)))
    }
}

// ------------------------------------------------------------------------------------------------ text.links

/// What `text.links` found: web addresses, email addresses and the domains of both, each once, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinksFound {
    pub urls: Vec<String>,
    pub emails: Vec<String>,
    pub domains: Vec<String>,
}

fn push_once(list: &mut Vec<String>, v: String) {
    if !list.contains(&v) {
        list.push(v);
    }
}

fn domain_ok(d: &str) -> bool {
    let parts: Vec<&str> = d.split('.').collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && parts
            .last()
            .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Web addresses (`http://`, `https://`, `www.`), email addresses, and their domains (lowercase), from text.
pub fn links(text: &str) -> LinksFound {
    let mut f = LinksFound::default();
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '|')) {
        let tok = raw
            .trim_start_matches(['(', '[', '{', '\''])
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'']);
        let lower = tok.to_lowercase();
        let url = if lower.starts_with("http://") || lower.starts_with("https://") {
            Some(tok.to_string())
        } else if lower.starts_with("www.") {
            Some(format!("https://{tok}"))
        } else {
            None
        };
        if let Some(u) = url {
            let host = u
                .split("://")
                .nth(1)
                .unwrap_or("")
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("");
            let host = host
                .rsplit('@')
                .next()
                .unwrap_or(host)
                .split(':')
                .next()
                .unwrap_or("")
                .to_lowercase();
            if domain_ok(&host) {
                push_once(&mut f.urls, u);
                push_once(&mut f.domains, host.trim_start_matches("www.").to_string());
            }
            continue;
        }
        let tok = tok.strip_prefix("mailto:").unwrap_or(tok);
        if let Some((local, domain)) = tok.split_once('@') {
            let local_ok = !local.is_empty()
                && local
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c));
            let domain = domain.to_lowercase();
            if local_ok && domain_ok(&domain) {
                push_once(&mut f.emails, format!("{local}@{domain}"));
                push_once(&mut f.domains, domain);
            }
        }
    }
    f
}

/// `text.links`: web and email addresses.
pub struct Links {
    spec: StepSpec,
}

impl Links {
    pub fn new() -> Links {
        Links {
            spec: StepSpec::new("text.links", 1, Class::Cpu)
                .title("Links and addresses")
                .doc(
                    "Finds the web addresses and email addresses in a text (a screen recording's OCR, a document, an \
                     email) and their domains, each once: kept as words to search and as the fact links.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("urls", PortType::Json).doc("[url]"))
                .output(Port::new("emails", PortType::Json).doc("[address]"))
                .output(Port::new("domains", PortType::Json).doc("[domain]"))
                .params(json!({"type": "object", "properties": {}})),
        }
    }
}

impl Default for Links {
    fn default() -> Links {
        Links::new()
    }
}

#[async_trait::async_trait]
impl Step for Links {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let f = links(&the_text(&ctx, &inputs)?);
        let mut out = StepOutputs::default();
        if !f.urls.is_empty() || !f.emails.is_empty() {
            let mut all = f.urls.clone();
            all.extend(f.emails.iter().cloned());
            out.texts.push(NewText {
                kind: "link".into(),
                text: all.join("\n"),
                ..NewText::default()
            });
            out.facts.push(NewFacts {
                source: FactSource::Derived,
                data: json!({"links": {"urls": f.urls, "emails": f.emails, "domains": f.domains}}),
                confidence: None,
            });
        }
        Ok(out
            .value("urls", json!(f.urls))
            .value("emails", json!(f.emails))
            .value("domains", json!(f.domains)))
    }
}

// ------------------------------------------------------------------------------------------------ text.clean

/// OCR'd text tidied: a word hyphenated over a line break joined, the lines of a paragraph put together (a line
/// that doesn't end a sentence, followed by one starting in lower case), the usual misreadings fixed (`l'm`,
/// `l'll`, `l've`, `l'd`), spaces before punctuation dropped, runs of spaces collapsed; blank lines kept as
/// paragraph breaks.
pub fn clean(text: &str) -> String {
    let fixes = [
        ("l'm", "I'm"),
        ("l'll", "I'll"),
        ("l've", "I've"),
        ("l'd", "I'd"),
        ("\u{fb01}", "fi"),
        ("\u{fb02}", "fl"),
    ];
    let lines: Vec<String> = text
        .lines()
        .map(|l| {
            let mut l: String = l
                .chars()
                .filter(|c| !c.is_control() || *c == '\t')
                .collect();
            for (a, b) in fixes {
                l = l.replace(a, b);
            }
            l.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect();
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if l.is_empty() {
            if !out.ends_with("\n\n") && !out.is_empty() {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str("\n\n");
            }
            continue;
        }
        if out.ends_with('-') && l.chars().next().is_some_and(char::is_lowercase) {
            out.pop(); // "exam-" + "ple"
            out.push_str(l);
        } else if out.is_empty() || out.ends_with('\n') {
            out.push_str(l);
        } else {
            out.push(' ');
            out.push_str(l);
        }
        let next = lines.get(i + 1).map(String::as_str).unwrap_or("");
        let ends_sentence = l.ends_with(['.', '!', '?', ':']);
        let joins = !next.is_empty()
            && (next.chars().next().is_some_and(char::is_lowercase) || l.ends_with('-'))
            && !ends_sentence;
        if !joins && !next.is_empty() {
            out.push('\n');
        }
    }
    let mut tidy = out;
    for p in [" ,", " .", " ;", " :", " !", " ?"] {
        tidy = tidy.replace(p, &p[1..]);
    }
    tidy.trim().to_string()
}

/// `text.clean`: OCR'd text tidied.
pub struct Clean {
    spec: StepSpec,
}

impl Clean {
    pub fn new() -> Clean {
        Clean {
            spec: StepSpec::new("text.clean", 1, Class::Cpu)
                .title("Tidy text")
                .doc(
                    "Tidies text read from pictures and scans: words broken over lines joined, a paragraph's lines \
                     put together, the usual misreadings (l'm for I'm) fixed and stray spaces taken out, so the next \
                     node (key phrases, a model, a dataset) reads clean sentences.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(text_in())
                .output(Port::new("text", PortType::Text).doc("the tidied text"))
                .params(json!({"type": "object", "properties": {}})),
        }
    }
}

impl Default for Clean {
    fn default() -> Clean {
        Clean::new()
    }
}

#[async_trait::async_trait]
impl Step for Clean {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        Ok(StepOutputs::default().value("text", Value::String(clean(&the_text(&ctx, &inputs)?))))
    }
}

// ------------------------------------------------------------------------------------------------ text.sentiment

/// VADER's lexicon (C.J. Hutto, MIT; `assets/VADER-LICENSE.txt`): a word's valence, -4..4.
static LEXICON: LazyLock<HashMap<&'static str, f64>> = LazyLock::new(|| {
    include_str!("../assets/vader_lexicon.tsv")
        .lines()
        .filter_map(|l| {
            let (w, v) = l.split_once('\t')?;
            Some((w, v.trim().parse::<f64>().ok()?))
        })
        .collect()
});

const NEGATIONS: &[&str] = &[
    "not",
    "no",
    "never",
    "none",
    "nobody",
    "nothing",
    "neither",
    "nor",
    "nowhere",
    "cannot",
    "without",
    "isn't",
    "aren't",
    "wasn't",
    "weren't",
    "don't",
    "doesn't",
    "didn't",
    "won't",
    "wouldn't",
    "can't",
    "couldn't",
    "shouldn't",
    "hasn't",
    "haven't",
    "hadn't",
    "ain't",
    "rarely",
    "seldom",
    "despite",
];

const BOOST_UP: &[&str] = &[
    "absolutely",
    "amazingly",
    "awfully",
    "completely",
    "considerably",
    "decidedly",
    "deeply",
    "enormously",
    "entirely",
    "especially",
    "exceptionally",
    "extremely",
    "fully",
    "greatly",
    "highly",
    "hugely",
    "incredibly",
    "intensely",
    "majorly",
    "more",
    "most",
    "particularly",
    "purely",
    "quite",
    "really",
    "remarkably",
    "so",
    "substantially",
    "thoroughly",
    "totally",
    "tremendously",
    "truly",
    "unbelievably",
    "utterly",
    "very",
];

const BOOST_DOWN: &[&str] = &[
    "almost",
    "barely",
    "hardly",
    "kind of",
    "kinda",
    "less",
    "little",
    "marginally",
    "occasionally",
    "partly",
    "scarcely",
    "slightly",
    "somewhat",
    "sort of",
    "sorta",
];

const B_INCR: f64 = 0.293;
const C_INCR: f64 = 0.733;
const N_SCALAR: f64 = -0.74;

/// How positive or negative a text is, VADER's way.
#[derive(Clone, Debug, PartialEq)]
pub struct Feeling {
    /// -1 (most negative) .. 1 (most positive).
    pub compound: f64,
    pub positive: f64,
    pub negative: f64,
    pub neutral: f64,
}

impl Feeling {
    pub fn label(&self) -> &'static str {
        if self.compound >= 0.05 {
            "positive"
        } else if self.compound <= -0.05 {
            "negative"
        } else {
            "neutral"
        }
    }
}

/// VADER (Hutto and Gilbert 2014) over one sentence: each word's valence from the lexicon, raised by capitals in a
/// mixed-case text and by boosters before it, flipped by a negation in the three words before, the part before a
/// "but" halved and after it raised, then exclamation marks; the sum normalised to -1..1.
pub fn sentence_feeling(sentence: &str) -> Feeling {
    let raw: Vec<&str> = sentence
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\''))
        .filter(|w| !w.is_empty())
        .collect();
    let caps_words = raw
        .iter()
        .filter(|w| w.chars().any(char::is_alphabetic) && w.chars().all(|c| !c.is_lowercase()))
        .count();
    let mixed = caps_words > 0 && caps_words < raw.len();
    let lower: Vec<String> = raw.iter().map(|w| w.to_lowercase()).collect();
    let mut vals: Vec<f64> = Vec::with_capacity(lower.len());
    for (i, w) in lower.iter().enumerate() {
        let Some(&base) = LEXICON.get(w.as_str()) else {
            vals.push(0.0);
            continue;
        };
        if BOOST_UP.contains(&w.as_str()) || BOOST_DOWN.contains(&w.as_str()) {
            vals.push(0.0);
            continue;
        }
        let mut v = base;
        if mixed && raw[i].chars().all(|c| !c.is_lowercase()) {
            v += C_INCR * v.signum();
        }
        for back in 1..=3usize {
            let Some(j) = i.checked_sub(back) else { break };
            let prev = lower[j].as_str();
            let scale = match back {
                1 => 1.0,
                2 => 0.95,
                _ => 0.9,
            };
            if BOOST_UP.contains(&prev) {
                v += B_INCR * v.signum() * scale;
            } else if BOOST_DOWN.contains(&prev) {
                v -= B_INCR * v.signum() * scale;
            }
            if NEGATIONS.contains(&prev) || prev.ends_with("n't") {
                v *= N_SCALAR;
            }
        }
        vals.push(v);
    }
    if let Some(b) = lower.iter().position(|w| w == "but") {
        for (i, v) in vals.iter_mut().enumerate() {
            if i < b {
                *v *= 0.5;
            } else if i > b {
                *v *= 1.5;
            }
        }
    }
    let mut sum: f64 = vals.iter().sum();
    let bangs = sentence.matches('!').count().min(4) as f64;
    if sum != 0.0 {
        sum += sum.signum() * bangs * 0.292;
    }
    let compound = sum / (sum * sum + 15.0).sqrt();
    let (mut pos, mut neg, mut neu) = (0.0, 0.0, 0.0);
    for v in &vals {
        if *v > 0.0 {
            pos += v + 1.0;
        } else if *v < 0.0 {
            neg += v.abs() + 1.0;
        } else {
            neu += 1.0;
        }
    }
    let total = (pos + neg + neu).max(1e-9);
    let r = |x: f64| (x * 1000.0).round() / 1000.0;
    Feeling {
        compound: r(compound),
        positive: r(pos / total),
        negative: r(neg / total),
        neutral: r(neu / total),
    }
}

/// A text's sentences (split after `.`, `!`, `?` and at line breaks).
pub fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c == '\n' {
            if !cur.trim().is_empty() {
                out.push(cur.trim().to_string());
            }
            cur.clear();
            continue;
        }
        cur.push(c);
        if matches!(c, '.' | '!' | '?') {
            out.push(cur.trim().to_string());
            cur.clear();
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out.retain(|s| s.chars().any(char::is_alphabetic));
    out
}

/// A whole text's feeling: the mean of its sentences' (each sentence weighed alike), and the sentences'.
pub fn text_feeling(text: &str) -> (Feeling, Vec<(String, Feeling)>) {
    whole(
        sentences(text)
            .into_iter()
            .map(|s| {
                let f = sentence_feeling(&s);
                (s, f)
            })
            .collect(),
    )
}

/// The models `text.sentiment` can read by, beside the word list: the name picked, and the one stored.
const READERS: [(&str, &str); 2] = [
    ("mobilebert", sentiment::MODEL_NAME),
    ("average", sentiment::BY_WORDS),
];

/// The same by one of Google's models, which know only positive and negative.
pub(crate) fn model_feeling(
    text: &str,
    model: &str,
) -> Result<(Feeling, Vec<(String, Feeling)>), StepError> {
    let all = sentences(text);
    let yes = if model == sentiment::BY_WORDS {
        sentiment::by_words(&all)
    } else {
        sentiment::positive(&all)
    }
    .map_err(|e| StepError::transient(e.0).with_kind("model"))?;
    let r = |x: f64| (x * 1000.0).round() / 1000.0;
    let each = all.into_iter().zip(yes).map(|(s, p)| {
        let p = f64::from(p);
        let f = Feeling {
            compound: r(2.0 * p - 1.0),
            positive: r(p),
            negative: r(1.0 - p),
            neutral: 0.0,
        };
        (s, f)
    });
    Ok(whole(each.collect()))
}

fn whole(each: Vec<(String, Feeling)>) -> (Feeling, Vec<(String, Feeling)>) {
    let n = each.len().max(1) as f64;
    let mean = |g: fn(&Feeling) -> f64| {
        (each.iter().map(|(_, f)| g(f)).sum::<f64>() / n * 1000.0).round() / 1000.0
    };
    (
        Feeling {
            compound: mean(|f| f.compound),
            positive: mean(|f| f.positive),
            negative: mean(|f| f.negative),
            neutral: if each.is_empty() {
                1.0
            } else {
                mean(|f| f.neutral)
            },
        },
        each,
    )
}

/// `text.sentiment`: how positive or negative the words are.
pub struct Sentiment {
    spec: StepSpec,
}

impl Sentiment {
    pub fn new() -> Sentiment {
        Sentiment {
            spec: StepSpec::new("text.sentiment", 1, Class::Cpu)
                .title("Tone of the text")
                .doc(
                    "How positive or negative a document, email or web page reads, from its words alone (VADER's \
                     lexicon, English, built in; or one of two small local models): -1 to 1 with positive, negative or \
                     neutral, and the most positive and negative sentences. It never reads a face or a voice.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("sentiment", PortType::Json).doc("{compound, label, positive, negative, neutral}"))
                .output(Port::new("facts", PortType::Facts).doc("sentiment"))
                .accepts(Predicate::Kind { any: vec!["document".into(), "email".into(), "webpage".into()] })
                .params(json!({
                    "type": "object",
                    "properties": {
                        "examples": {"type": "integer", "minimum": 0, "maximum": 20, "default": 3, "title": "Sentences shown each way"},
                        "model": {"type": "string", "enum": ["words", "mobilebert", "average"], "x-names": {"words": "Word list (built in)",
                                  "mobilebert": "MobileBERT (26 MB)", "average": "Average of the words (1 MB)"}, "title": "Read by",
                                  "description": "The word list unless you pick another. MobileBERT, a small English \
                                                  model, reads each sentence as a whole, so it follows turns of phrase. The average of the words is \
                                                  the smallest and quickest, and doesn't see their order"}
                    }
                })),
        }
    }
}

impl Default for Sentiment {
    fn default() -> Sentiment {
        Sentiment::new()
    }
}

#[async_trait::async_trait]
impl Step for Sentiment {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let k = usize::try_from(
            ctx.params
                .get("examples")
                .and_then(Value::as_u64)
                .unwrap_or(3),
        )
        .unwrap_or(3)
        .min(20);
        let text = the_text(&ctx, &inputs)?;
        let picked = ctx.params["model"].as_str().unwrap_or("");
        let by = READERS.iter().find(|(n, _)| *n == picked).map(|r| r.1);
        let (all, mut each) = if let Some(by) = by {
            crate::meta::blocking(&ctx, move || model_feeling(&text, by)).await?
        } else {
            text_feeling(&text)
        };
        each.sort_by(|a, b| b.1.compound.total_cmp(&a.1.compound));
        let cut = |s: &str| s.chars().take(240).collect::<String>();
        let most_pos: Vec<Value> = each
            .iter()
            .filter(|(_, f)| f.compound >= 0.05)
            .take(k)
            .map(|(s, f)| json!({"text": cut(s), "compound": f.compound}))
            .collect();
        let most_neg: Vec<Value> = each
            .iter()
            .rev()
            .filter(|(_, f)| f.compound <= -0.05)
            .take(k)
            .map(|(s, f)| json!({"text": cut(s), "compound": f.compound}))
            .collect();
        let v = json!({"compound": all.compound, "label": all.label(), "positive": all.positive, "negative": all.negative,
                       "neutral": all.neutral, "sentences": each.len(), "most_positive": most_pos, "most_negative": most_neg,
                       "method": by.unwrap_or("vader")});
        let facts = json!({"sentiment": {"compound": all.compound, "label": all.label()}});
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out.value("sentiment", v).value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ text.entities

/// The kinds of thing `text.entities` names.
pub const ENTITY_TYPES: [&str; 7] = [
    "person",
    "place",
    "organisation",
    "date",
    "event",
    "product",
    "other",
];

/// The named things in a text, by the model the node's params pick (Settings › AI's, local by default): each
/// (name, type) once, and what the call cost.
pub(crate) async fn ask_entities(
    ctx: &StepCtx<'_>,
    app: &crate::App,
    text: String,
) -> Result<(Vec<(String, String)>, Option<f64>), StepError> {
    let schema = entities_schema();
    let ask = format!(
        "The text:\n\"\"\"\n{text}\n\"\"\"\nReply with only a JSON value, no other text, that meets this JSON Schema:\n{}",
        serde_json::to_string(&schema).unwrap_or_default()
    );
    let msgs = vec![
        dict([("role", s("system")), ("content", s(ENTITIES_SYSTEM))]),
        dict([("role", s("user")), ("content", s(ask))]),
    ];
    let what = format!("{} (text.entities)", ctx.node);
    let model = Model::for_node(app, ctx.params)?;
    let (v, model) = with_model(ctx, model, move |m| {
            let mut msgs = msgs;
            let answer = m.chat(&msgs, &what)?;
            match json_answer(&answer, &schema) {
                Ok(v) => Ok(v),
                Err(why) => {
                    msgs.push(dict([("role", s("assistant")), ("content", s(answer))]));
                    msgs.push(dict([("role", s("user")), ("content", s(format!(
                        "That reply doesn't work: {why}. Reply again with only the JSON value, nothing else."
                    )))]));
                    let again = m.chat(&msgs, &what)?;
                    json_answer(&again, &schema).map_err(|why| {
                        StepError::transient(format!("the model's answer isn't the JSON asked for: {why}"))
                            .with_kind("bad answer")
                    })
                }
            }
        })
        .await?;
    Ok((parse_entities(&v), model.cost()))
}

fn entities_schema() -> Value {
    json!({"type": "object", "required": ["entities"], "properties": {
        "entities": {"type": "array", "items": {"type": "object", "required": ["name", "type"], "properties": {
            "name": {"type": "string"},
            "type": {"type": "string", "enum": ENTITY_TYPES}
        }}}
    }})
}

const ENTITIES_SYSTEM: &str = "You find the named things in a text: people, places, organisations, dates, events \
and products. Name each as the text names it, once. Never guess anything about a person beyond their name.";

/// The entities from a model's answer: names trimmed, each (name, type) once, unknown types as `other`.
pub fn parse_entities(v: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for e in v
        .get("entities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = e
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        let t = e.get("type").and_then(Value::as_str).unwrap_or("other");
        let t = if ENTITY_TYPES.contains(&t) {
            t
        } else {
            "other"
        };
        if !out
            .iter()
            .any(|(n, k)| n.eq_ignore_ascii_case(name) && k == t)
        {
            out.push((name.to_string(), t.to_string()));
        }
    }
    out
}

/// `text.entities`: the things named, by a model.
pub struct Entities {
    spec: StepSpec,
}

impl Entities {
    pub fn new() -> Entities {
        let mut props = llm::model_params();
        props.insert(
            "max_chars".into(),
            json!({"type": "integer", "minimum": 500, "maximum": 200000, "default": 12000, "title": "Read at most (characters)"}),
        );
        Entities {
            spec: StepSpec::new("text.entities", 1, Class::Remote)
                .title("Names in the text")
                .doc(
                    "The people, places, organisations, dates, events and products a text names, each with its \
                     kind, from the model Settings › AI uses (on this computer by default): kept as words to search \
                     and as the fact entities. It names; it never guesses anything about a person.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("entities", PortType::Entities).doc("[{name, type}]"))
                .remote("llm:main")
                .params(json!({"type": "object", "properties": props})),
        }
    }
}

impl Default for Entities {
    fn default() -> Entities {
        Entities::new()
    }
}

#[async_trait::async_trait]
impl Step for Entities {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn lane(&self, params: &Value) -> String {
        format!("remote:{}", server_of(params))
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        _inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        extra_for(params, resource, true, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(llm::no_app)?;
        let max_chars = usize::try_from(
            ctx.params
                .get("max_chars")
                .and_then(Value::as_u64)
                .unwrap_or(12000),
        )
        .unwrap_or(12000);
        let text: String = the_text(&ctx, &inputs)?.chars().take(max_chars).collect();
        if text.trim().is_empty() {
            return Ok(StepOutputs::default().value("entities", json!([])));
        }
        let (found, cost) = ask_entities(&ctx, app, text).await?;
        let items: Vec<Value> = found
            .iter()
            .map(|(n, t)| json!({"name": n, "type": t}))
            .collect();
        let mut out = StepOutputs::default();
        if !found.is_empty() {
            out.texts.push(NewText {
                kind: "entity".into(),
                text: found
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                ..NewText::default()
            });
            let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (n, t) in &found {
                by.entry(t.clone()).or_default().push(n.clone());
            }
            out.facts.push(NewFacts {
                source: FactSource::Derived,
                data: json!({"entities": by}),
                confidence: None,
            });
        }
        out.cost = cost;
        Ok(out.value("entities", Value::Array(items)))
    }
}
