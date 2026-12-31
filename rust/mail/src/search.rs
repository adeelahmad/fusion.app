//! Finding mail with words and the usual signs: `from:` `to:` `subject:` `in:` `is:` `has:attachment` `filename:`
//! `before:` `after:` `older_than:` `newer_than:` `larger:` `smaller:` `body:`, a `-` before any of them, `"words together"`; anything else is
//! looked for in the whole message. `OR` between two of them takes either, `( )` keeps some together
//! (`from:(ada OR bob) larger:5M`). As in Gmail, `OR` holds tighter than words side by side: `a b OR c` is `a` and
//! either of the others.

use std::collections::VecDeque;

use pycompat::Py;

/// The most of a query that's read, in characters.
const LONGEST: usize = 1000;
/// How deep brackets go; one deeper is read with what's around it.
const DEEPEST: usize = 12;

/// A part of a query's condition: SQL over `mail_inbox i`, and its values.
#[derive(Debug, Clone)]
pub struct Part {
    pub sql: String,
    pub args: Vec<Py>,
}

/// A query read.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub parts: Vec<Part>,
    /// `in:`: the place asked for (`inbox`, `sent`, `spam`…, or a folder's name).
    pub place: Option<String>,
}

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

/// A piece of a query.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// `(`, with a `-` before it, or a sign that's about everything in it (`from:(ada OR bob)`).
    Open(bool, Option<String>),
    Close,
    Or,
    /// A word: whether there's a `-` before it, its sign, and itself.
    Word(bool, Option<String>, String),
}

/// The query cut into its pieces: quotes keep words together, also after a sign (`from:"Ada L"`).
fn pieces(q: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut open = 0usize;
    let mut chars = q.chars().take(LONGEST).peekable();
    while let Some(c) = chars.peek().copied() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == ')' && open > 0 {
            chars.next();
            open -= 1;
            out.push(Token::Close);
            continue;
        }
        let not = c == '-';
        if not {
            chars.next();
        }
        let (mut key, mut word, mut quoted, mut quotes) = (None, String::new(), false, false);
        let mut group = false;
        while let Some(c) =
            chars.next_if(|c| quoted || !(c.is_whitespace() || *c == ')' && open > 0))
        {
            match c {
                '"' => (quoted, quotes) = (!quoted, true),
                '(' if !quoted && !quotes && word.is_empty() => {
                    group = true;
                    break;
                }
                ':' if !quoted
                    && key.is_none()
                    && !word.is_empty()
                    && word.chars().all(|c| c.is_ascii_alphabetic() || c == '_') =>
                {
                    key = Some(word.to_ascii_lowercase());
                    word.clear();
                }
                c => word.push(c),
            }
        }
        if group {
            open += 1;
            out.push(Token::Open(not, key));
        } else if word == "OR" && key.is_none() && !not && !quotes {
            out.push(Token::Or);
        } else if !word.trim().is_empty() {
            out.push(Token::Word(not, key, word.trim().to_string()));
        }
    }
    out
}

/// `5M`, `200k`, `1.5mb` or a number, in bytes.
fn bytes(s: &str) -> Option<f64> {
    let low = s.to_ascii_lowercase();
    let low = low.strip_suffix('b').unwrap_or(&low);
    let (n, times) = match low.chars().last()? {
        'k' => (&low[..low.len() - 1], 1024.0),
        'm' => (&low[..low.len() - 1], 1_048_576.0),
        'g' => (&low[..low.len() - 1], 1_073_741_824.0),
        _ => (low, 1.0),
    };
    n.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map(|n| n * times)
}

/// Seconds since 1970 at the start of `2026-12-05`, `2026/12/5`, `2026-12` or `2026` (UTC, `off` seconds east).
fn day(s: &str, off: i64) -> Option<f64> {
    let mut n = s.split(['-', '/']).map(str::parse::<i64>);
    let y = n.next()?.ok().filter(|y| (1970..=9999).contains(y))?;
    let m = n.next().map_or(Some(1), std::result::Result::ok)?;
    let d = n.next().map_or(Some(1), std::result::Result::ok)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || n.next().is_some() {
        return None;
    }
    // (days from the civil calendar, Howard Hinnant's way)
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + (153 * m2 + 2) / 5 + d - 1;
    Some(((era * 146_097 + doe - 719_468) * 86_400 - off) as f64)
}

/// `3d`, `2w`, `6m`, `1y` in seconds.
fn span(s: &str) -> Option<f64> {
    let (n, unit) = s.split_at_checked(s.len().checked_sub(1)?)?;
    let n: f64 = n.parse::<u32>().ok()?.into();
    Some(
        n * 86_400.0
            * match unit {
                "d" => 1.0,
                "w" => 7.0,
                "m" => 30.0,
                "y" => 365.0,
                _ => return None,
            },
    )
}

fn like(s: &str) -> Py {
    text(&format!(
        "%{}%",
        s.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    ))
}

/// Words as the word index takes them: each a word's beginning, or, with spaces in, words together.
fn matching(word: &str) -> Option<String> {
    let kept: String = word
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let kept = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    (!kept.is_empty()).then(|| format!("\"{kept}\"*"))
}

const SENT: &str = "SELECT p.inbox_id FROM mail_places p JOIN mail_folders f ON f.account = p.account \
     AND f.name = p.folder WHERE f.role = 'sent' AND p.inbox_id IS NOT NULL";

const WHEN: &str = "COALESCE(i.dated, i.at)";

/// The query read. `off`: the reader's clock, in seconds east of UTC, for days.
pub fn read(q: &str, now: f64, off: i64) -> Query {
    let mut r = Reader {
        left: pieces(q).into(),
        now,
        off,
        place: None,
    };
    let parts = r.together(None, 0);
    Query {
        parts,
        place: r.place,
    }
}

struct Reader {
    left: VecDeque<Token>,
    now: f64,
    off: i64,
    place: Option<String>,
}

impl Reader {
    /// What's side by side, to the end of these brackets: each has to be so.
    fn together(&mut self, key: Option<&str>, deep: usize) -> Vec<Part> {
        let mut out = Vec::new();
        loop {
            match self.left.front() {
                None => return out,
                Some(Token::Close) => {
                    self.left.pop_front();
                    return out;
                }
                // (one with nothing before it says nothing)
                Some(Token::Or) => {
                    self.left.pop_front();
                }
                Some(Token::Word(false, Some(k), w))
                    if deep == 0
                        && matches!(k.as_str(), "in" | "label")
                        && self.left.get(1) != Some(&Token::Or) =>
                {
                    self.place = Some(w.clone());
                    self.left.pop_front();
                }
                Some(_) => {
                    let mut any: Vec<Part> = self.one(key, deep).into_iter().collect();
                    while self.left.front() == Some(&Token::Or) {
                        while self.left.front() == Some(&Token::Or) {
                            self.left.pop_front();
                        }
                        if !matches!(self.left.front(), None | Some(Token::Close)) {
                            any.extend(self.one(key, deep));
                        }
                    }
                    out.extend(joined(any, " OR "));
                }
            }
        }
    }

    /// A word, or what's in brackets.
    fn one(&mut self, key: Option<&str>, deep: usize) -> Option<Part> {
        let (not, p) = match self.left.pop_front()? {
            Token::Open(not, own) => {
                let key = own.as_deref().or(key);
                if deep + 1 >= DEEPEST {
                    return None;
                }
                (not, joined(self.together(key, deep + 1), " AND "))
            }
            Token::Word(not, own, w) => (not, self.word(own.as_deref().or(key), &w)),
            Token::Or | Token::Close => return None,
        };
        let mut p = p?;
        if not {
            p.sql = format!("NOT ({})", p.sql);
        }
        Some(p)
    }

    fn word(&self, key: Option<&str>, word: &str) -> Option<Part> {
        let low = word.to_lowercase();
        let part = |sql: &str, args: Vec<Py>| {
            Some(Part {
                sql: sql.to_string(),
                args,
            })
        };
        let found = match key {
            // (what the person sent is in a folder of sent mail, whichever of their addresses it's from)
            Some("from") if low == "me" => part(&format!("i.id IN ({SENT})"), vec![]),
            Some("to" | "cc") if low == "me" => part(
                &format!(
                    "(i.id NOT IN ({SENT}) AND EXISTS (SELECT 1 FROM (SELECT DISTINCT from_address AS a FROM mail_inbox \
                     WHERE id IN ({SENT}) AND from_address LIKE '%@%') m WHERE i.people LIKE '%' || m.a || '%'))"
                ),
                vec![],
            ),
            // (a whole address is that address: `ada@example.com` isn't `nada@example.com`)
            Some("from") if whole_address(word) => part(
                "COALESCE(i.from_address, '') = ? COLLATE NOCASE",
                vec![text(word)],
            ),
            Some("from") => part(
                "(COALESCE(i.from_address, '') LIKE ? ESCAPE '\\' OR COALESCE(i.from_name, '') LIKE ? ESCAPE '\\')",
                vec![like(word), like(word)],
            ),
            Some("to" | "cc") => part(
                "COALESCE(i.people, '') LIKE ? ESCAPE '\\'",
                vec![like(word)],
            ),
            Some("subject") => part(
                "COALESCE(i.subject, '') LIKE ? ESCAPE '\\'",
                vec![like(word)],
            ),
            Some("body") => matching(word).and_then(|m| {
                part(
                    "i.id IN (SELECT rowid FROM mail_words WHERE mail_words MATCH ?)",
                    vec![text(&format!("body : {m}"))],
                )
            }),
            Some("filename") => part(
                "COALESCE(i.attachments, '') LIKE ? ESCAPE '\\'",
                vec![like(word)],
            ),
            Some("in" | "label") => within(&low, word),
            Some("has") if low.starts_with("attach") || low == "file" => {
                part("COALESCE(i.attachments, '[]') <> '[]'", vec![])
            }
            Some("is") => match low.as_str() {
                "unread" => part("(i.seen = 0 AND i.seen IS NOT NULL)", vec![]),
                "read" => part("COALESCE(i.seen, 1) = 1", vec![]),
                "starred" => part("i.starred = 1", vec![]),
                "important" => part("COALESCE(i.important, 0) = 1", vec![]),
                "snoozed" => part("COALESCE(i.snoozed, 0) > ?", vec![Py::Float(self.now)]),
                "muted" => part("COALESCE(i.muted, 0) = 1", vec![]),
                "mailing" => part("i.bulk = 1", vec![]),
                "saved" => part("i.resource_id IS NOT NULL", vec![]),
                _ => None,
            },
            Some("larger") => {
                bytes(word).and_then(|b| part("COALESCE(i.size, 0) > ?", vec![Py::Float(b)]))
            }
            Some("smaller") => {
                bytes(word).and_then(|b| part("COALESCE(i.size, 0) < ?", vec![Py::Float(b)]))
            }
            Some("before") => {
                day(word, self.off).and_then(|d| part(&format!("{WHEN} < ?"), vec![Py::Float(d)]))
            }
            Some("after" | "since") => {
                day(word, self.off).and_then(|d| part(&format!("{WHEN} >= ?"), vec![Py::Float(d)]))
            }
            Some("newer_than") => span(&low)
                .and_then(|s| part(&format!("{WHEN} >= ?"), vec![Py::Float(self.now - s)])),
            Some("older_than") => {
                span(&low).and_then(|s| part(&format!("{WHEN} < ?"), vec![Py::Float(self.now - s)]))
            }
            _ => None,
        };
        // (a sign that isn't one, `re:` or a time, is looked for as it's written)
        found.or_else(|| {
            let whole = match key {
                Some(k) => format!("{k} {word}"),
                None => word.to_string(),
            };
            let m = matching(&whole)?;
            Some(Part {
                sql: "(i.id IN (SELECT rowid FROM mail_words WHERE mail_words MATCH ?) OR (i.indexed IS NULL \
                      AND (COALESCE(i.subject, '') LIKE ? ESCAPE '\\' OR COALESCE(i.from_address, '') LIKE ? ESCAPE '\\' \
                      OR COALESCE(i.from_name, '') LIKE ? ESCAPE '\\')))"
                    .into(),
                args: vec![text(&m), like(&whole), like(&whole), like(&whole)],
            })
        })
    }
}

/// These as one, in brackets.
fn joined(mut parts: Vec<Part>, by: &str) -> Option<Part> {
    if parts.len() < 2 {
        return parts.pop();
    }
    let sql: Vec<&str> = parts.iter().map(|p| p.sql.as_str()).collect();
    Some(Part {
        sql: format!("({})", sql.join(by)),
        args: parts.iter().flat_map(|p| p.args.clone()).collect(),
    })
}

fn whole_address(s: &str) -> bool {
    s.split_once('@').is_some_and(|(n, d)| {
        !n.is_empty() && !s.contains(char::is_whitespace) && d.contains('.') && !d.ends_with('.')
    })
}

/// In a folder, as a condition: `-in:sent`, `in:inbox OR in:garden`.
fn within(low: &str, word: &str) -> Option<Part> {
    let role = match low {
        "inbox" | "sent" | "drafts" | "trash" | "archive" => low,
        "spam" | "junk" => "junk",
        "bin" | "deleted" => "trash",
        "draft" => "drafts",
        _ => "",
    };
    let (sql, args) = if role.is_empty() {
        (
            "f.shown = ? COLLATE NOCASE OR f.name = ? COLLATE NOCASE",
            vec![text(word), text(word)],
        )
    } else {
        ("f.role = ?", vec![text(role)])
    };
    Some(Part {
        sql: format!(
            "i.id IN (SELECT p.inbox_id FROM mail_places p JOIN mail_folders f ON f.account = p.account \
             AND f.name = p.folder WHERE ({sql}) AND p.inbox_id IS NOT NULL)"
        ),
        args,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_cut_into_its_signs_and_words() {
        let word = |not, key: Option<&str>, w: &str| {
            Token::Word(not, key.map(str::to_string), w.to_string())
        };
        assert_eq!(
            pieces("from:\"Ada L\" -is:unread lunch \"see you\" 10:30 re:"),
            [
                word(false, Some("from"), "Ada L"),
                word(true, Some("is"), "unread"),
                word(false, None, "lunch"),
                word(false, None, "see you"),
                word(false, None, "10:30"),
            ]
        );
        assert_eq!(
            pieces("from:(ada OR bob) -(a \"OR\") f(x) )"),
            [
                Token::Open(false, Some("from".into())),
                word(false, None, "ada"),
                Token::Or,
                word(false, None, "bob"),
                Token::Close,
                Token::Open(true, None),
                word(false, None, "a"),
                word(false, None, "OR"),
                Token::Close,
                word(false, None, "f(x)"),
                word(false, None, ")"),
            ]
        );
        let q = read(
            "in:sent before:2026-02-01 newer_than:2d has:attachment x",
            1e9,
            0,
        );
        assert_eq!(q.place.as_deref(), Some("sent"));
        assert_eq!(q.parts.len(), 4);
        assert!(matches!(q.parts[0].args[0], Py::Float(d) if d == 1_769_904_000.0));
        assert!(matches!(q.parts[1].args[0], Py::Float(d) if d == 1e9 - 172_800.0));
    }

    #[test]
    fn days_and_words_that_are_not() {
        assert_eq!(day("1970-01-02", 0), Some(86_400.0));
        assert_eq!(day("1970-01-02", 36_000), Some(50_400.0));
        assert_eq!(day("2026-13-02", 0), None);
        assert_eq!(matching("it's \"OR\" x"), Some("\"it s OR x\"*".into()));
        assert_eq!(matching("***"), None);
        // a date that isn't one is looked for as words
        assert!(
            read("before:lunch", 0.0, 0).parts[0]
                .sql
                .contains("mail_words")
        );
        assert!(pieces("\"").is_empty() && pieces("-").is_empty());
        assert_eq!(bytes("5M"), Some(5_242_880.0));
        assert_eq!(bytes("1.5kb"), Some(1536.0));
        assert_eq!(bytes("big"), None);
    }

    #[test]
    fn either_and_brackets() {
        let shape = |q: &str| {
            let r = read(q, 1e9, 0);
            let parts: Vec<String> = r
                .parts
                .iter()
                .map(|p| {
                    assert_eq!(p.sql.matches('?').count(), p.args.len(), "{}", p.sql);
                    p.sql
                        .replace("i.starred = 1", "star")
                        .replace("(i.seen = 0 AND i.seen IS NOT NULL)", "unread")
                        .replace("i.bulk = 1", "bulk")
                })
                .collect();
            (parts, r.place)
        };
        let is = |q: &str, want: &[&str]| assert_eq!(shape(q).0, want, "{q}");
        is(
            "is:starred is:unread OR is:mailing",
            &["star", "(unread OR bulk)"],
        );
        is(
            "(is:starred is:unread) OR is:mailing",
            &["((star AND unread) OR bulk)"],
        );
        is("is:(starred OR unread)", &["(star OR unread)"]);
        is("-(is:starred OR is:unread)", &["NOT ((star OR unread))"]);
        is("OR is:starred OR", &["star"]);
        is("(is:starred", &["star"]);
        is("() is:starred", &["star"]);
        // a place in brackets or beside an OR is a condition; alone it's where to look
        assert_eq!(shape("in:sent is:starred").1.as_deref(), Some("sent"));
        assert_eq!(shape("in:sent OR is:starred").1, None);
        assert_eq!(shape("-in:sent").0.len(), 1);
        assert_eq!(
            shape("from:ada@example.com").0[0].matches("LIKE").count(),
            0
        );
        // however deep, it's read
        let deep = format!("{}is:starred{}", "(".repeat(300), ")".repeat(300));
        shape(&deep);
    }
}
