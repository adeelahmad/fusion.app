//! An answer to an email, drafted from what the archive knows (ADR-221): what's asked, what to look for, and what a
//! model wrote made safe to put in a letter. The model itself is called by the app (`rust/app/src/mail_answer.rs`).
//!
//! Every fact carries the number of the passage it comes from, shown beside the draft and taken out before it's put in
//! the email. What no passage says is written `[to confirm: …]`, and nothing goes while one is left
//! ([`to_confirm`], asked by [`crate::compose::send_it`]). Nothing here sends anything.

use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db;
use pycompat::Py;
use regex::Regex;
use serde_json::{Value, json};

use crate::asks::Question;
use crate::parse::{self, Email};
use crate::{boxes, compose, inbox, settings, threads};

/// How an address that nobody reads begins.
pub(crate) const MACHINES: [&str; 5] = [
    "noreply",
    "no-reply",
    "donotreply",
    "do-not-reply",
    "mailer-daemon",
];
/// The most words one search looks for.
const WORDS: usize = 12;
/// What the example in the prompt leaves to confirm: a small model may copy it, and then it's taken out.
const EXAMPLE: &str = "[to confirm: can I drive?]";
/// The most questions of the email looked for.
const QUESTIONS: usize = 3;

/// The email a draft answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asked {
    /// The person who answers, by the name their account sends with.
    pub me: String,
    pub from: String,
    pub subject: String,
    /// What they wrote, without what it quotes and without a signature.
    pub body: String,
    /// The email as a file of the library: never a source for its own answer.
    pub file: Option<i64>,
    /// Its row in the Inbox.
    pub about: i64,
}

fn bad(m: &str) -> PyError {
    PyError::new("ValueError", m.to_string())
}

/// What draft `id` answers. An error says why there's nothing to draft, before any model is asked.
pub fn asked(st: &Store, home: &Path, id: i64) -> Result<Asked> {
    let d = compose::get(st, id)?;
    let about = d["about"]
        .as_i64()
        .filter(|_| matches!(d["mode"].as_str(), Some("reply" | "all")))
        .ok_or_else(|| bad("This isn't an answer to an email, so there's nothing to answer."))?;
    letter(st, home, about, d["account"].as_str().unwrap_or_default())
}

/// The email `about` of the Inbox, for an answer from `account` (empty: the one it came to).
pub fn letter(st: &Store, home: &Path, about: i64, account: &str) -> Result<Asked> {
    let m = inbox::row(st, about)?;
    let came = match db::at(&m, "account") {
        Py::Str(a) => a.to_string(),
        _ => String::new(),
    };
    let account = if account.is_empty() { &came } else { account };
    let path = match db::at(&m, "path") {
        Py::Str(p) => p.to_string(),
        _ => String::new(),
    };
    let raw = fusion_crypt::door::read(path)
        .map_err(|e| PyError::new("OSError", format!("the message's file can't be read: {e}")))?;
    let e = parse::parse(&raw).map_err(|e| bad(&e.to_string()))?;
    let set = settings::load(home);
    let me = settings::find(&set, account)
        .map(|a| a.from_name.trim().to_string())
        .unwrap_or_default();
    of(&e, &boxes::mine(&set), db::i(db::at(&m, "resource_id")))
        .map(|a| Asked { me, about, ..a })
        .map_err(bad)
}

fn of(
    e: &Email,
    mine: &HashSet<String>,
    file: Option<i64>,
) -> std::result::Result<Asked, &'static str> {
    if e.bulk || e.list_id.is_some() {
        return Err("This email went to many people at once, so there's no answer to draft.");
    }
    let to = if e.reply_to.is_empty() {
        &e.from
    } else {
        &e.reply_to
    };
    if to.iter().any(|w| {
        let a = w.address.to_lowercase();
        MACHINES.iter().any(|m| a.starts_with(m))
    }) {
        return Err(
            "Nobody reads the address this email came from, so there's no answer to draft.",
        );
    }
    if e.from
        .iter()
        .any(|w| mine.contains(&w.address.to_lowercase()))
    {
        return Err("You wrote this email yourself. Open the one you want to answer.");
    }
    Ok(Asked {
        me: String::new(),
        from: e.from.first().map(|w| w.display()).unwrap_or_default(),
        subject: e.subject.clone().unwrap_or_default().trim().to_string(),
        body: without_signature(&threads::without_quotes(&e.body)),
        file,
        about: 0,
    })
}

/// What other emails say of it, as passages: the ones before it in the conversation, newest first, then those the words
/// find. An email that's in the library too is found there. None is from the bin or spam.
pub fn letters(
    st: &Store,
    a: &Asked,
    looked: &[String],
    most: usize,
    chars: usize,
) -> Result<Vec<Value>> {
    const OF: &str = "SELECT i.id, i.path, i.resource_id FROM mail_inbox i";
    const HERE: &str = "i.id <> ? AND i.gone IS NULL AND i.id NOT IN (SELECT p.inbox_id FROM mail_places p \
         JOIN mail_folders f ON f.account = p.account AND f.name = p.folder \
         WHERE f.role IN ('trash', 'junk', 'drafts') AND p.inbox_id IS NOT NULL)";
    let mut rows = db::all(
        st,
        &format!(
            "{OF} JOIN mail_inbox m ON m.thread = i.thread WHERE m.id = ? AND {HERE} \
             AND COALESCE(i.dated, i.at) <= COALESCE(m.dated, m.at) ORDER BY COALESCE(i.dated, i.at) DESC LIMIT 2"
        ),
        &[Py::Int(a.about.into()), Py::Int(a.about.into())],
    )?;
    for q in looked {
        let any: Vec<String> = q
            .split_whitespace()
            .map(|w| w.replace(['\'', '’', '"'], " "))
            .filter(|w| w.trim().chars().count() > 2)
            .map(|w| format!("\"{}\"", w.trim()))
            .collect();
        if any.is_empty() {
            continue;
        }
        rows.extend(db::all(
            st,
            &format!(
                "{OF} JOIN mail_words w ON w.rowid = i.id WHERE mail_words MATCH ? AND {HERE} \
                 AND i.resource_id IS NULL ORDER BY bm25(mail_words), i.id DESC LIMIT 2"
            ),
            &[Py::Str(any.join(" OR ")), Py::Int(a.about.into())],
        )?);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for r in &rows {
        let id = db::i(db::at(r, "id")).unwrap_or(0);
        if out.len() == most || !seen.insert(id) {
            continue;
        }
        let Some(e) = fusion_crypt::door::read(db::at(r, "path").to_str())
            .ok()
            .and_then(|b| parse::parse(&b).ok())
        else {
            continue;
        };
        let said: String = without_signature(&threads::without_quotes(&e.body))
            .chars()
            .take(chars)
            .collect();
        if said.trim().is_empty() {
            continue;
        }
        let from = e.from.first().map(|w| w.display()).unwrap_or_default();
        let day = e
            .date_text
            .as_deref()
            .and_then(|d| d.get(..10))
            .map_or(String::new(), |d| format!(", {d}"));
        let title = e.subject.clone().unwrap_or_default();
        out.push(json!({
            "ref": format!("mail:{id}"), "type": "email", "title": if title.trim().is_empty() { from.clone() } else { title },
            "href": format!("/inbox?view=anywhere&id={id}"), "snippet": said.chars().take(200).collect::<String>(),
            "text": format!("From {from}{day}:\n{said}"),
        }));
    }
    Ok(out)
}

/// What stands above the line `-- `, and without a phone's "Sent from my …".
fn without_signature(body: &str) -> String {
    let kept: Vec<&str> = body
        .lines()
        .take_while(|l| l.trim_end() != "--")
        .filter(|l| !l.trim_start().starts_with("Sent from my "))
        .collect();
    let kept = kept.join("\n").trim().to_string();
    if kept.is_empty() {
        body.trim().to_string()
    } else {
        kept
    }
}

/// Words to look for: no operator and no punctuation of a search left in them, whoever wrote them, and none of the
/// little words every file has.
fn words(s: &str) -> String {
    let all: Vec<String> = s
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '\'' | '’'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let mut kept = fusion_reads::stopwords::drop_from_query(&all);
    kept.truncate(WORDS);
    kept.join(" ")
}

/// A subject without its "Re:".
fn subject(a: &Asked) -> String {
    static RE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*((re|fwd?|aw|sv|tr)\s*:\s*)+").ok());
    RE.as_ref()
        .map_or_else(|| a.subject.clone(), |r| r.replace(&a.subject, "").into())
}

/// What to look for when each question is answered by itself: what the email is about, and every question, with what the email is about when it hardly says anything itself ("How many metres is it?").
pub fn searches_each(a: &Asked, questions: &[Question]) -> Vec<String> {
    let about = words(&subject(a));
    let mut all = vec![about.clone()];
    for q in questions.iter().filter(|q| !q.theirs) {
        let w = words(&q.text);
        all.push(if w.split(' ').count() < 3 {
            format!("{w} {about}").trim().to_string()
        } else {
            w
        });
    }
    let mut seen = HashSet::new();
    all.retain(|q| !q.is_empty() && seen.insert(q.clone()));
    all
}

/// What to look for: what the person said to say, what the email is about, and each thing it asks.
pub fn searches(a: &Asked, say: &str) -> Vec<String> {
    let mut all = vec![words(say), words(&subject(a))];
    let sentences: Vec<&str> = a
        .body
        .split_inclusive(['.', '!', '?', '؟', '？', '\n'])
        .collect();
    all.extend(
        sentences
            .iter()
            .filter(|s| s.trim_end().ends_with(['?', '؟', '？']))
            .take(QUESTIONS)
            .map(|s| words(s)),
    );
    if all.iter().all(String::is_empty) {
        all.extend(sentences.iter().map(|s| words(s)).find(|s| !s.is_empty()));
    }
    let mut seen = HashSet::new();
    all.retain(|q| !q.is_empty() && seen.insert(q.clone()));
    all
}

/// What the model is told to do. An example says more to a small model than a rule does.
pub fn how(a: &Asked) -> String {
    let me = if a.me.is_empty() {
        "the person"
    } else {
        a.me.as_str()
    };
    format!(
        "You write the answer {me} sends to an email they got from {from}. You are {me}, writing to {from}, never the \
         other way round. Say what {me} wants said and answer what {from} asks, in a few short, friendly sentences. \
         Start with a greeting. Don't sign it: the signature is added later.\n\
         - Take facts (dates, times, amounts, names, places) only from the numbered passages, which are {me}'s own \
         files, and put the passage's number after each fact, like [1].\n\
         - What neither the passages nor {me} says, write as [to confirm: what is missing]. That goes for {me}'s own \
         decisions too: whether they can come, agree or pay is theirs to say.\n\
         An example. Sam asks: \"When does the course start, and can you drive?\" Passage [1] says: \"Course: Monday 4 \
         May, 10:00\". The answer: \"Hi Sam,\n\nIt starts on Monday 4 May at 10:00 [1]. {EXAMPLE}\"\n",
        from = a.from
    )
}

/// The email and the passages, as the model reads them: at most `chars` characters of the email.
pub fn material(a: &Asked, say: &str, passages: &[(String, String)], chars: usize) -> String {
    let body: String = a.body.chars().take(chars).collect();
    let mut out = String::from("THE PASSAGES\n");
    if passages.is_empty() {
        out.push_str("(nothing was found)\n\n");
    }
    for (i, (title, said)) in passages.iter().enumerate() {
        out.push_str(&format!("[{}] {title}\n{}\n\n", i + 1, said.trim()));
    }
    out.push_str(&format!(
        "THE EMAIL FROM {}\nSubject: {}\n\n{body}\n\n",
        a.from, a.subject
    ));
    let me = if a.me.is_empty() { "ME" } else { &a.me };
    match say.trim() {
        "" => out.push_str(&format!("THE ANSWER FROM {me}\n")),
        say => out.push_str(&format!(
            "WHAT {me} SAYS BACK (all of it goes in the answer)\n{say}\n\nTHE ANSWER FROM {me}\n"
        )),
    }
    out
}

/// A draft without the goodbye at its end: every email gets the account's own signature.
fn unsigned(text: &str) -> &str {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r"(?is)\n\s*(((kind|best|warm|warmest|many)\s+)?(regards|wishes)|best|sincerely|yours( sincerely| faithfully| truly)?|cheers|thanks( again)?|thank you|take care)\s*[,.!]?[ \t]*(\n[^\n]{0,60}){0,3}\s*$",
        )
        .ok()
    });
    match RE.as_ref().and_then(|r| r.find(text)) {
        Some(m) if m.start() > 0 => text[..m.start()].trim_end(),
        _ => text,
    }
}

/// A draft with what no letter should have: the example's own words, a second letter below it, their own question said back, and the name of either of the two on a line of its
/// own at the end.
pub fn swept(text: &str, a: &Asked) -> String {
    let text = text.replace(EXAMPLE, "");
    // (a small model goes on to write the other's answer too, under the headings it was given)
    let mut text = text
        .lines()
        .take_while(|l| {
            let l = l.trim_start().to_lowercase();
            !l.starts_with("the answer from ") && !l.starts_with("the email from ")
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    // their own question said back to them is one the model couldn't answer
    for q in a.body.lines().flat_map(sentences).map(|(q, _)| q.trim()) {
        if q.ends_with('?') && q.chars().count() > 8 && !text.contains(&format!(": {q}]")) {
            text = text.replace(q, &format!("[to confirm: {}]", q.replace(['[', ']'], "")));
        }
    }
    let first = |n: &str| {
        n.split_whitespace()
            .next()
            .unwrap_or_default()
            .to_lowercase()
    };
    let names: Vec<String> = [&a.me, &a.from]
        .iter()
        .flat_map(|n| [n.to_lowercase(), first(n)])
        .filter(|n| !n.is_empty())
        .collect();
    while let Some((before, last)) = text.rsplit_once('\n') {
        let last = last
            .trim()
            .trim_matches([',', '.', '-', '–', '—', ' '])
            .to_lowercase();
        if last.is_empty() || names.contains(&last) {
            text = before.trim_end().to_string();
        } else {
            break;
        }
    }
    unsigned(&text).to_string()
}

/// With nothing said by the person, a sentence that decides for them ("I can't make it", "We'll pay") is theirs to write:
/// the first becomes something to confirm, with what was asked, and the others go. One with a passage's number stays.
pub fn undecided(text: &str, a: &Asked) -> String {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(i|we)(['’](m|re|ll|d)|\s+(am|are|can|cannot|can['’]t|will|won['’]t|would|agree|accept|shall))\b").ok()
    });
    let Some(re) = RE.as_ref() else {
        return text.to_string();
    };
    let asks = a
        .body
        .split_inclusive(['.', '!', '?', '\n'])
        .map(str::trim)
        .find(|s| s.ends_with('?'))
        .unwrap_or_default();
    let marker = if asks.is_empty() {
        "[to confirm: what do you say?]".to_string()
    } else {
        format!("[to confirm: {}]", asks.replace(['[', ']'], ""))
    };
    let mut put = false;
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        for (one, _) in sentences(line) {
            if re.is_match(one) && !one.contains('[') {
                if !put {
                    let lead: String = one.chars().take_while(|c| c.is_whitespace()).collect();
                    out.push_str(&lead);
                    out.push_str(&marker);
                    put = true;
                }
                out.push_str(if one.ends_with('\n') { "\n" } else { "" });
            } else {
                out.push_str(one);
            }
        }
    }
    out.trim().to_string()
}

/// A line cut into sentences, each with its stop and where its words end. A sentence ends where a space or the line's end
/// follows its stop, so "84.20" stays whole.
fn sentences(line: &str) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    for (i, c) in line.char_indices() {
        let next = i + c.len_utf8();
        if matches!(c, '.' | '!' | '?')
            && line[next..].chars().next().is_none_or(char::is_whitespace)
        {
            out.push((&line[from..next], i - from));
            from = next;
        }
    }
    let rest = &line[from..];
    if !rest.is_empty() {
        out.push((rest, rest.trim_end().len()));
    }
    out
}

/// Every number in a draft checked against what it was written from: one a passage says gets that passage's number when
/// the model left it out, and one that nobody says (`known`: the email and the person's words) is marked to confirm.
pub fn sourced(text: &str, known: &str, passages: &[(String, String)]) -> String {
    static RE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\d+(?:[.,:/]\d+)*").ok());
    let Some(re) = RE.as_ref() else {
        return text.to_string();
    };
    let number = |hay: &str, n: &str| {
        re.find_iter(hay)
            .any(|m| m.as_str() == n || m.as_str().trim_matches(['[', ']']) == n)
    };
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        for (at, (whole, end)) in sentences(line).into_iter().enumerate() {
            let sentence = &whole[..end];
            let has = re.find_iter(sentence).any(|m| {
                m.as_str()
                    .strip_prefix('[')
                    .and_then(|x| x.strip_suffix(']'))
                    .is_some_and(|x| x.parse::<usize>().is_ok())
            });
            let mut source = None;
            let mut last = 0;
            let mut said = String::new();
            for m in re.find_iter(sentence) {
                let n = m.as_str();
                said.push_str(&sentence[last..m.start()]);
                last = m.end();
                // "1." at the start of a line only counts
                let counts = at == 0 && sentence[..m.start()].trim().is_empty() && m.end() == end;
                if n.starts_with('[') || counts || number(known, n) {
                    said.push_str(n);
                } else if let Some(i) = passages
                    .iter()
                    .position(|(t, p)| number(p, n) || number(t, n))
                {
                    source = source.or(Some(i + 1));
                    said.push_str(n);
                } else {
                    said.push_str(&format!("[to confirm: {n}]"));
                }
            }
            said.push_str(&sentence[last..]);
            out.push_str(&said);
            if let Some(i) = source.filter(|_| !has) {
                out.push_str(&format!(" [{i}]"));
            }
            out.push_str(&whole[end..]);
        }
    }
    out
}

/// A model's draft without what doesn't belong in a letter: a subject line, a goodbye, and any web or email address that is in
/// neither the email, the passages nor the person's own words (`known`). A made-up address becomes something to confirm.
pub fn tidy(text: &str, known: &str) -> String {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r"(?i)https?://[^\s<>\[\])]+|\bwww\.[^\s<>\[\])]+|[\w.+-]+@[\w-]+(\.[\w-]+)+|\b([a-z0-9-]+\.)+(com|org|net|edu|gov|info|biz|io|app|dev|ai|co|me|ly|link|site|online|shop|xyz|uk|au|nz|ca|us|de|fr|in|pk|eu)\b(/[^\s<>\[\])]*)?",
        )
        .ok()
    });
    let mut text = text.trim();
    if text.to_lowercase().starts_with("subject:") {
        text = text.split_once('\n').map_or("", |(_, rest)| rest).trim();
    }
    text = unsigned(text);
    let known = known.to_lowercase();
    let Some(re) = RE.as_ref() else {
        return text.to_string();
    };
    re.replace_all(text, |c: &regex::Captures<'_>| {
        let whole = &c[0];
        let one = whole.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if one_of(&known, &one.to_lowercase()) {
            whole.to_string()
        } else {
            let what = if one.contains('@') && !one.contains('/') {
                "the email address"
            } else {
                "the web address"
            };
            format!("[to confirm: {what}]{}", &whole[one.len()..])
        }
    })
    .into_owned()
}

/// Whether `known` holds the address `one` whole, not as the beginning or the end of another.
fn one_of(known: &str, one: &str) -> bool {
    let part =
        |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '@' | '/' | '%' | '=' | '&');
    known.match_indices(one).any(|(i, _)| {
        let after = &known[i + one.len()..];
        let mut next = after.chars();
        let ends = match next.next() {
            None => true,
            // (a full stop ends a sentence, or goes on: example.com.evil.net)
            Some('.' | '?' | ':') => !next.next().is_some_and(part),
            Some(c) => !part(c),
        };
        let before = known[..i].chars().next_back();
        // (`example.com` is known from `https://example.com` and from `www.example.com`)
        let begins = before.is_none_or(|c| !part(c) && c != '.')
            || known[..i].ends_with("://")
            || known[..i].ends_with("www.");
        ends && begins
    })
}

/// The draft as it goes in the email: without the passages' numbers.
pub fn plain(text: &str) -> String {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[ \t]*\[\d+\]").ok());
    RE.as_ref()
        .map_or_else(|| text.to_string(), |r| r.replace_all(text, "").into())
}

/// What a letter still leaves to confirm: the first of them, without its brackets.
pub fn to_confirm(text: &str) -> Option<String> {
    let low = text.to_ascii_lowercase();
    let i = low.find("[to confirm")?;
    let rest = &text[i + "[to confirm".len()..];
    let what = rest.split(']').next().unwrap_or_default();
    Some(
        what.trim_start_matches(':')
            .trim()
            .chars()
            .take(80)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn email(head: &str, body: &str) -> Email {
        parse::parse(
            format!("From: Bar Miller <bar@example.com>\r\nTo: me@example.org\r\nSubject: Re: The lease\r\n{head}\r\n{body}")
                .as_bytes(),
        )
        .unwrap()
    }

    fn mine() -> HashSet<String> {
        HashSet::from(["me@example.org".to_string()])
    }

    #[test]
    fn what_is_asked_is_read_without_quotes_and_signature() {
        let e = email(
            "",
            "Hello,\r\nWhen does the lease end? And who holds the deposit?\r\n\r\n-- \r\nBar\r\nMiller & Co\r\n",
        );
        let a = of(&e, &mine(), Some(7)).unwrap();
        assert_eq!(
            a.body,
            "Hello,\nWhen does the lease end? And who holds the deposit?"
        );
        assert_eq!(a.file, Some(7));
        assert_eq!(
            searches(&a, "it ends in June, from:x -y"),
            ["ends june x y", "lease", "lease end", "holds deposit"]
        );
    }

    #[test]
    fn lists_machines_and_own_mail_have_no_answer() {
        let list = email("List-Unsubscribe: <https://x.example>\r\n", "Hi");
        assert!(
            of(&list, &mine(), None)
                .unwrap_err()
                .contains("many people")
        );
        let machine = email("Reply-To: no-reply@example.com\r\n", "Hi");
        assert!(of(&machine, &mine(), None).unwrap_err().contains("Nobody"));
        let own = HashSet::from(["bar@example.com".to_string()]);
        assert!(
            of(&email("", "Hi"), &own, None)
                .unwrap_err()
                .contains("yourself")
        );
    }

    #[test]
    fn a_made_up_address_is_something_to_confirm() {
        let known =
            "Pay at https://pay.example.com/a?b=1, or write to bar@example.com. See council.org.";
        let t = |s: &str| tidy(s, known);
        assert_eq!(
            t("Subject: Hi\n\nPay at https://pay.example.com/a?b=1."),
            "Pay at https://pay.example.com/a?b=1."
        );
        assert_eq!(t("See council.org."), "See council.org.");
        assert_eq!(
            t("Go to https://evil.com/x."),
            "Go to [to confirm: the web address]."
        );
        assert_eq!(
            t("See evil.council.org"),
            "See [to confirm: the web address]"
        );
        assert_eq!(
            t("Pay at https://pay.example.com/a?b=1&to=me"),
            "Pay at [to confirm: the web address]"
        );
        assert_eq!(
            t("Write to foo@example.com"),
            "Write to [to confirm: the email address]"
        );
        assert_eq!(
            t("At 3.30, version 2.5 of file.pdf"),
            "At 3.30, version 2.5 of file.pdf"
        );
        // an address that only begins one that's known isn't that one
        assert!(!one_of(
            "https://example.com.evil.net",
            "https://example.com"
        ));
    }

    #[test]
    fn every_number_has_a_source_or_is_to_confirm() {
        let files = [
            (
                "Bill December.pdf".to_string(),
                "Total 84.20, due 14 January".to_string(),
            ),
            ("Lease".to_string(), "Rent 1,250 a month".to_string()),
        ];
        let t = |s: &str| sourced(s, "Saturday at 19:00?", &files);
        assert_eq!(
            t("Hi Foo,\n\nIt was 84.20. It's due on 14 January! See you at 19:00."),
            "Hi Foo,\n\nIt was 84.20 [1]. It's due on 14 January [1]! See you at 19:00."
        );
        assert_eq!(t("The rent is 1,250 [2]."), "The rent is 1,250 [2].");
        assert_eq!(t("The rent is 1,300"), "The rent is [to confirm: 1,300]");
        assert_eq!(t("1. Bread\n2. Salt\n"), "1. Bread\n2. Salt\n");
        assert_eq!(
            t("[to confirm: the 3rd?] Fine."),
            "[to confirm: the 3rd?] Fine."
        );
    }

    #[test]
    fn what_the_person_must_decide_is_left_to_them() {
        let a = Asked {
            me: "John Doe".into(),
            from: "Foo Baker".into(),
            subject: "Dinner".into(),
            body: "Hi. Are you free on Saturday?".into(),
            file: None,
            about: 1,
        };
        let t = undecided(
            "Hi Foo,\n\nI'm afraid I can't make it. We'll come later.\nIt starts at 19:00.",
            &a,
        );
        assert_eq!(
            t,
            "Hi Foo,\n\n[to confirm: Are you free on Saturday?]\nIt starts at 19:00."
        );
        assert_eq!(
            undecided("I am due on 14 January [1].", &a),
            "I am due on 14 January [1]."
        );
        assert_eq!(
            swept("Hi Foo,\n\nYes. [to confirm: can I drive?]\n\nJohn", &a),
            "Hi Foo,\n\nYes."
        );
    }

    #[test]
    fn a_second_letter_and_their_question_said_back_are_not_answers() {
        let a = Asked {
            from: "Foo Baker".into(),
            body: "Hi. Are you free on Saturday?".into(),
            ..Asked::default()
        };
        let t = "Hi Foo,\n\nIt's late. Are you free on Saturday?\n\nThe answer from Foo Baker:\nHi John";
        let t = swept(t, &a);
        assert_eq!(
            t,
            "Hi Foo,\n\nIt's late. [to confirm: Are you free on Saturday?]"
        );
        assert_eq!(swept(&t, &a), t);
    }

    #[test]
    fn a_goodbye_is_left_to_the_signature() {
        assert_eq!(
            unsigned("Hi,\n\nYes.\n\nBest regards,\nFoo Baker"),
            "Hi,\n\nYes."
        );
        assert_eq!(unsigned("Hi,\n\nYes.\n\nThanks!"), "Hi,\n\nYes.");
        assert_eq!(
            unsigned("Hi,\n\nBest to come at noon, I think."),
            "Hi,\n\nBest to come at noon, I think."
        );
        assert_eq!(
            unsigned("Hi,\nThanks for the bread, it was good."),
            "Hi,\nThanks for the bread, it was good."
        );
    }

    #[test]
    fn numbers_come_out_and_what_is_left_to_confirm_is_found() {
        let t = "It ends on 30 June [1][2]. The deposit is with [To confirm: who holds it].";
        assert_eq!(
            plain(t),
            "It ends on 30 June. The deposit is with [To confirm: who holds it]."
        );
        assert_eq!(to_confirm(t).as_deref(), Some("who holds it"));
        assert_eq!(to_confirm("All is well [1]."), None);
        assert_eq!(to_confirm("İİ [to confirm").as_deref(), Some(""));
    }
}
