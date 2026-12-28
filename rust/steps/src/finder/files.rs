//! A search's rule over the files that aren't recordings (ADR-141): the search box's words and operators, compiled to
//! SQL over `resources r`. Recordings have their own compiler (`fusion_reads::rules`); a condition only a recording can
//! have (who speaks, its transcript's words) holds for no file.

use std::collections::HashSet;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::catalog::like_pattern;
use fusion_reads::py::{get, get_or_none, has, number, s};
use fusion_reads::rules::{self as rl, RuleError};
use fusion_reads::{db, lang};
use fusion_resources::schema;
use pycompat::Py;

type R<T> = std::result::Result<T, RuleError>;

/// The files a rule is asked of: not recordings (they have their own compiler), and still there.
pub const FROM: &str = "FROM resources r WHERE r.media_id IS NULL AND r.state = 'ok'";

/// Whose files a person's are: their face, a tag in the picture, or a file the owner said is about them. One `?`: the
/// person's name. Empty before any of those tables is made.
pub fn people_sql(tables: &HashSet<String>) -> String {
    ["face_prints", "tagged_people", "resource_people"]
        .iter()
        .filter(|t| tables.contains(**t))
        .map(|t| format!("SELECT p.resource_id AS rid, p.voice_id AS vid FROM {t} p"))
        .collect::<Vec<_>>()
        .join(" UNION ")
}

/// The tables the catalogue has now (some are made when their feature is first used).
pub fn tables(st: &Store) -> Result<HashSet<String>> {
    Ok(db::rows(
        st,
        "SELECT name FROM sqlite_master WHERE type = 'table'",
        &[],
    )?
    .into_iter()
    .filter_map(|r| r.into_iter().next())
    .map(|v| v.to_str())
    .collect())
}

/// A file with one of the owner's tags. One `?`: the tag, in lower case.
pub const TAGGED: &str = "SELECT f.resource_id FROM resource_facts f, json_each(CASE WHEN json_valid(f.data) THEN f.data \
                          ELSE '{}' END, '$.tags') x WHERE f.source = 'user' AND f.producer = 'user' AND x.type = 'text' \
                          AND lower(x.value) = ?";

/// Turns a rule into SQL about `r`, a row of `resources`.
pub struct Files {
    fts: bool,
    now: f64,
    people: String,
    pub args: Vec<Py>,
}

impl Files {
    pub fn new(st: &Store) -> Result<Files> {
        Ok(Files {
            fts: schema::here(st)?.fts,
            now: fusion_catalogue::clock::time(),
            people: people_sql(&tables(st)?),
            args: Vec::new(),
        })
    }

    pub fn node(&mut self, n: &Py) -> R<String> {
        for (key, joint, empty) in [("all", " AND ", "1"), ("any", " OR ", "0")] {
            if has(n, key) {
                let Py::List(kids) = get_or_none(n, key) else {
                    return Ok(empty.into());
                };
                let parts = kids.iter().map(|k| self.node(k)).collect::<R<Vec<_>>>()?;
                return Ok(if parts.is_empty() {
                    empty.into()
                } else {
                    format!("({})", parts.join(joint))
                });
            }
        }
        if let Some(inner) = get(n, "not") {
            return Ok(format!("(NOT COALESCE({}, 0))", self.node(inner)?));
        }
        if !has(n, "field") {
            // a condition on a recording's lines; an empty rule holds for everything
            return Ok(if has(n, "line") { "0" } else { "1" }.into());
        }
        self.cond(n)
    }

    fn cond(&mut self, c: &Py) -> R<String> {
        let field = get_or_none(c, "field").to_str();
        let op = get_or_none(c, "op").to_str();
        let value = get_or_none(c, "value");
        let text = value.to_str();
        let text = text.trim();
        Ok(match field.as_str() {
            "search" => self.words(value, op == "has any", true)?,
            "transcript" => self.words(value, op == "has any", false)?,
            "around" => {
                let within = number(get_or_none(c, "within")).unwrap_or(0.0) as i64;
                if self.fts {
                    let q = rl::near_fts(value, within)?;
                    self.found(q)
                } else {
                    self.words(value, false, false)?
                }
            }
            "title" => {
                if op == "is set" {
                    "(COALESCE(r.title, '') != '')".into()
                } else {
                    self.like(&["r.title", "r.name"], text)
                }
            }
            "description" if op == "is set" => "(COALESCE(r.description, '') != '')".into(),
            "description" => self.like(&["r.description"], text),
            "name" => self.like(&["r.name"], text),
            "path" => self.like(&["r.path", "r.url"], text),
            "folder" => {
                // the folder's part of the path, not the file's own name
                self.args.push(s(like_pattern(text)));
                "(COALESCE(substr(r.path, 1, length(r.path) - length(COALESCE(r.name, ''))), '') LIKE ? ESCAPE '\\')"
                    .into()
            }
            "format" => self.format(text),
            "language" => {
                let tag = lang::tag(text).unwrap_or_else(|| text.to_string());
                self.args.push(s(tag.clone()));
                self.args
                    .push(s(format!("{}-%", tag.replace(['%', '_'], ""))));
                "(r.language = ? COLLATE NOCASE OR r.language LIKE ?)".into()
            }
            "collection" => {
                self.args.push(s(text));
                "(r.id IN (SELECT cr.resource_id FROM collection_resources cr JOIN collections c ON c.id = \
                 cr.collection_id WHERE cr.how != 'excluded' AND c.name = ? COLLATE NOCASE))"
                    .into()
            }
            "date" => self.date("r.dated", &op, value)?,
            "added" => self.date("r.first_seen", &op, value)?,
            "modified" => self.date("(r.mtime_ns / 1e9)", &op, value)?,
            "duration" => {
                let v = rl::seconds(value, "minutes").map_err(|e| said("duration", &e))?;
                self.number("r.duration", &op, v)
            }
            "size" => {
                let v = rl::bytes(value).map_err(|e| said("size", &e))?;
                self.number("r.size", &op, v)
            }
            f if f == rl::TYPE => match rl::file_type(text) {
                Some("recording") => "(r.kind = 'audio')".into(),
                Some("video") => "(r.kind = 'video')".into(),
                Some("picture") => "(r.kind IN ('image', 'sequence'))".into(),
                Some("document") => "(r.kind IN ('document', 'archive', 'other'))".into(),
                Some("page") => "(r.kind = 'webpage')".into(),
                Some("email") => "(r.kind IN ('email', 'mailbox'))".into(),
                _ => "0".into(),
            },
            f if f == rl::SITE => self.site(text),
            f if f == rl::TAG => {
                self.args.push(s(text.to_lowercase()));
                format!("(r.id IN ({TAGGED}))")
            }
            f if f == rl::PERSON => {
                if self.people.is_empty() {
                    "0".into()
                } else {
                    self.args.push(s(text));
                    format!(
                        "(r.id IN (SELECT w.rid FROM ({}) w JOIN voices v ON v.id = w.vid WHERE v.name = ? COLLATE \
                         NOCASE))",
                        self.people
                    )
                }
            }
            f if f == rl::SENDER => {
                let facts = self.email(&["from"], text);
                format!(
                    "({facts} OR (r.kind = 'email' AND {}))",
                    self.like(&["r.author"], text)
                )
            }
            f if f == rl::RECIPIENT => self.email(&["to", "cc"], text),
            f if f == rl::SUBJECT => {
                let facts = self.email(&["subject"], text);
                format!(
                    "({facts} OR (r.kind = 'email' AND {}))",
                    self.like(&["r.title"], text)
                )
            }
            f if f.to_lowercase().starts_with("field.") => {
                self.property(f.split_once('.').map_or("", |(_, k)| k), &op, text)
            }
            // what only a recording has: who speaks, its status, its length in words
            _ => "0".into(),
        })
    }

    /// The files whose text the full-text index finds.
    fn found(&mut self, q: String) -> String {
        self.args.push(s(q));
        "(r.id IN (SELECT t.resource_id FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid WHERE \
         resource_fts MATCH ?))"
            .into()
    }

    /// Every word (or any) in the file's text, and with `about`, in its name, title, description or author.
    fn words(&mut self, value: &Py, any: bool, about: bool) -> R<String> {
        let mut parts = Vec::new();
        for (t, phrase) in rl::terms(value)? {
            let text = if self.fts {
                self.found(rl::fts_term(&t, phrase, None))
            } else {
                self.args.push(s(like_pattern(&t)));
                "(r.id IN (SELECT t.resource_id FROM resource_text t WHERE t.text LIKE ? ESCAPE '\\'))".into()
            };
            parts.push(if about {
                let named = self.like(&["r.name", "r.title", "r.description", "r.author"], &t);
                format!("({text} OR {named})")
            } else {
                text
            });
        }
        Ok(if parts.is_empty() {
            "1".into()
        } else {
            format!("({})", parts.join(if any { " OR " } else { " AND " }))
        })
    }

    fn like(&mut self, columns: &[&str], text: &str) -> String {
        let parts: Vec<String> = columns
            .iter()
            .map(|c| {
                self.args.push(s(like_pattern(text)));
                format!("COALESCE({c}, '') LIKE ? ESCAPE '\\'")
            })
            .collect();
        format!("({})", parts.join(" OR "))
    }

    fn format(&mut self, text: &str) -> String {
        let ext = text.trim_start_matches('.').to_lowercase();
        let same: &[&str] = match ext.as_str() {
            "jpg" | "jpeg" => &["jpg", "jpeg"],
            "tif" | "tiff" => &["tif", "tiff"],
            "htm" | "html" => &["htm", "html"],
            "md" | "markdown" => &["md", "markdown"],
            _ => &[],
        };
        let all: Vec<&str> = if same.is_empty() {
            vec![ext.as_str()]
        } else {
            same.to_vec()
        };
        self.args.extend(all.iter().map(|e| s(*e)));
        format!(
            "(lower(ltrim(COALESCE(r.ext, ''), '.')) IN ({}))",
            db::marks(all.len())
        )
    }

    /// A web page from this site (or a site under it), or an email from an address there.
    fn site(&mut self, text: &str) -> String {
        let host = text
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("www.")
            .trim_end_matches('/')
            .to_lowercase();
        let mut parts = Vec::new();
        for lead in ["//", "."] {
            // `//example.com/…`, `//example.com` at the end, `//example.com:8080`
            for tail in ["/", "?", ":"] {
                self.args
                    .push(s(like_pattern(&format!("{lead}{host}{tail}"))));
                parts.push("(COALESCE(r.url, '') || '/') LIKE ? ESCAPE '\\'");
            }
        }
        let web = parts.join(" OR ");
        let mail = self.email(&["from"], &format!("@{host}"));
        format!("({web} OR {mail})")
    }

    /// A property the owner gave the file (their own facts): `client:Acme` when its text holds it, `budget>1000` for
    /// numbers, `due<2027-01-01` for dates (kept as year-month-day).
    fn property(&mut self, key: &str, op: &str, text: &str) -> String {
        self.args.push(s(key.trim().to_lowercase()));
        let test = match (op, text.replace(',', "").parse::<f64>()) {
            ("=" | ">" | ">=" | "<" | "<=", Ok(n)) if n.is_finite() => {
                self.args.push(Py::Float(n));
                format!("p.type IN ('integer', 'real') AND p.value {op} ?")
            }
            ("=" | ">" | ">=" | "<" | "<=", _) => {
                self.args.push(s(text));
                format!("p.type = 'text' AND p.value {op} ? COLLATE NOCASE")
            }
            _ => {
                self.args.push(s(like_pattern(text)));
                "CASE p.type WHEN 'true' THEN 'yes true' WHEN 'false' THEN 'no false' ELSE p.value END LIKE ? ESCAPE '\\'"
                    .into()
            }
        };
        format!(
            "(r.id IN (SELECT f.resource_id FROM resource_facts f, json_each(CASE WHEN json_valid(f.data) THEN f.data \
             ELSE '{{}}' END) p WHERE f.source = 'user' AND f.producer = 'user' AND lower(p.key) = ? AND {test}))"
        )
    }

    /// Words in an email's own headers, as `email.parse` kept them.
    fn email(&mut self, keys: &[&str], text: &str) -> String {
        let parts: Vec<String> = keys
            .iter()
            .map(|k| {
                self.args.push(s(like_pattern(text)));
                format!("json_extract(f.data, '$.email.{k}') LIKE ? ESCAPE '\\'")
            })
            .collect();
        format!(
            "(r.kind = 'email' AND EXISTS (SELECT 1 FROM resource_facts f WHERE f.resource_id = r.id AND json_valid(f.data) \
             AND ({})))",
            parts.join(" OR ")
        )
    }

    fn date(&mut self, column: &str, op: &str, value: &Py) -> R<String> {
        if op == "within" || op == "not within" {
            self.args.push(Py::Float(self.now - rl::age(value)?));
            let sign = if op == "within" { ">=" } else { "<" };
            return Ok(format!("({column} {sign} ?)"));
        }
        let (start, end) = rl::span(value)?;
        Ok(match op {
            "after" => {
                self.args.push(Py::Float(start));
                format!("({column} >= ?)")
            }
            "before" => {
                self.args.push(Py::Float(start));
                format!("({column} < ?)")
            }
            "until" => {
                self.args.push(Py::Float(end));
                format!("({column} < ?)")
            }
            _ => {
                self.args.push(Py::Float(start));
                self.args.push(Py::Float(end));
                format!("({column} >= ? AND {column} < ?)")
            }
        })
    }

    fn number(&mut self, column: &str, op: &str, v: f64) -> String {
        self.args.push(Py::Float(v));
        match op {
            ">" | ">=" | "<" | "<=" => format!("({column} {op} ?)"),
            // a length or a size is never exact: within 1 %
            _ => {
                self.args.push(Py::Float((v.abs() * 0.01).max(1.0)));
                format!("(abs({column} - ?) <= ?)")
            }
        }
    }
}

fn said(field: &str, e: &RuleError) -> RuleError {
    RuleError::new(format!("{field}: {}", e.message))
}
