//! Finding mail with words and the usual signs: `from:` `to:` `subject:` `in:` `is:` `has:attachment` `filename:`
//! `before:` `after:` `older_than:` `newer_than:`, a `-` before any of them, `"words together"`; anything else is
//! looked for in the whole message.

use pycompat::Py;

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

/// The query cut into its words: quotes keep words together, also after a sign (`from:"Ada L"`).
fn words(q: &str) -> Vec<(bool, Option<String>, String)> {
    let mut out = Vec::new();
    let mut chars = q.chars().peekable();
    while let Some(c) = chars.peek().copied() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let not = c == '-';
        if not {
            chars.next();
        }
        let (mut key, mut word, mut quoted) = (None, String::new(), false);
        while let Some(c) = chars.next_if(|c| quoted || !c.is_whitespace()) {
            match c {
                '"' => quoted = !quoted,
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
        if !word.trim().is_empty() {
            out.push((not, key, word.trim().to_string()));
        }
    }
    out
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

const WHEN: &str = "COALESCE(i.dated, i.at)";

/// The query read. `off`: the reader's clock, in seconds east of UTC, for days.
pub fn read(q: &str, now: f64, off: i64) -> Query {
    let mut out = Query::default();
    for (not, key, word) in words(q) {
        let low = word.to_lowercase();
        let part = |sql: &str, args: Vec<Py>| {
            Some(Part {
                sql: sql.to_string(),
                args,
            })
        };
        let found = match key.as_deref() {
            Some("from") => part(
                "(COALESCE(i.from_address, '') LIKE ? ESCAPE '\\' OR COALESCE(i.from_name, '') LIKE ? ESCAPE '\\')",
                vec![like(&word), like(&word)],
            ),
            Some("to" | "cc") => part(
                "COALESCE(i.people, '') LIKE ? ESCAPE '\\'",
                vec![like(&word)],
            ),
            Some("subject") => part(
                "COALESCE(i.subject, '') LIKE ? ESCAPE '\\'",
                vec![like(&word)],
            ),
            Some("filename") => part(
                "COALESCE(i.attachments, '') LIKE ? ESCAPE '\\'",
                vec![like(&word)],
            ),
            Some("in" | "label") if !not => {
                out.place = Some(word.clone());
                continue;
            }
            Some("has") if low.starts_with("attach") || low == "file" => {
                part("COALESCE(i.attachments, '[]') <> '[]'", vec![])
            }
            Some("is") => match low.as_str() {
                "unread" => part("i.seen = 0", vec![]),
                "read" => part("COALESCE(i.seen, 1) = 1", vec![]),
                "starred" => part("i.starred = 1", vec![]),
                "important" => part("i.important = 1", vec![]),
                "snoozed" => part("i.snoozed > ?", vec![Py::Float(now)]),
                "mailing" => part("i.bulk = 1", vec![]),
                "saved" => part("i.resource_id IS NOT NULL", vec![]),
                _ => None,
            },
            Some("before") => {
                day(&word, off).and_then(|d| part(&format!("{WHEN} < ?"), vec![Py::Float(d)]))
            }
            Some("after" | "since") => {
                day(&word, off).and_then(|d| part(&format!("{WHEN} >= ?"), vec![Py::Float(d)]))
            }
            Some("newer_than") => {
                span(&low).and_then(|s| part(&format!("{WHEN} >= ?"), vec![Py::Float(now - s)]))
            }
            Some("older_than") => {
                span(&low).and_then(|s| part(&format!("{WHEN} < ?"), vec![Py::Float(now - s)]))
            }
            _ => None,
        };
        // (a sign that isn't one, `re:` or a time, is looked for as it's written)
        let found = found.or_else(|| {
            let whole = match &key {
                Some(k) => format!("{k} {word}"),
                None => word.clone(),
            };
            let m = matching(&whole)?;
            Some(Part {
                sql: "(i.id IN (SELECT rowid FROM mail_words WHERE mail_words MATCH ?) OR (i.indexed IS NULL \
                      AND (COALESCE(i.subject, '') LIKE ? ESCAPE '\\' OR COALESCE(i.from_address, '') LIKE ? ESCAPE '\\' \
                      OR COALESCE(i.from_name, '') LIKE ? ESCAPE '\\')))"
                    .into(),
                args: vec![text(&m), like(&whole), like(&whole), like(&whole)],
            })
        });
        if let Some(mut p) = found {
            if not {
                p.sql = format!("NOT ({})", p.sql);
            }
            out.parts.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_cut_into_its_signs_and_words() {
        assert_eq!(
            words("from:\"Ada L\" -is:unread lunch \"see you\" 10:30 re:"),
            [
                (false, Some("from".into()), "Ada L".into()),
                (true, Some("is".into()), "unread".into()),
                (false, None, "lunch".into()),
                (false, None, "see you".into()),
                (false, None, "10:30".into()),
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
        assert!(words("\"").is_empty() && words("-").is_empty());
    }
}
