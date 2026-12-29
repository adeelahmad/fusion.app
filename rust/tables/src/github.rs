//! GitHub repositories kept in a SQLite file: the repository and its README, issues, pull requests, comments, commits,
//! releases, tags, contributors, workflows, and who starred it; and what a person starred themselves. The tables are named
//! as github-to-sqlite names them, so queries written for its files work here.
//!
//! The file is a copy of what GitHub has, and can be fetched again at any time. [`bring`] asks only for what changed since
//! last time, and goes on from where it was stopped. [`write_files`] puts what people wrote (READMEs, issues with their comments,
//! releases) in Markdown files beside it, so search and Ask read them as they read any document.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::{Value, json};

use crate::source::cell;
use crate::{Error, Result, quoted};

/// The most pages of a hundred that are asked for of one kind at once: the rest comes next time.
const PAGES: usize = 100;
/// The longest a name may be in a file's name.
const NAME: usize = 80;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (
  id INTEGER PRIMARY KEY, login TEXT, name TEXT, type TEXT, html_url TEXT);
CREATE TABLE IF NOT EXISTS repos (
  id INTEGER PRIMARY KEY, full_name TEXT, name TEXT, owner INTEGER REFERENCES users(id), description TEXT,
  private INTEGER, fork INTEGER, archived INTEGER, language TEXT, topics TEXT, license TEXT, homepage TEXT,
  default_branch TEXT, stargazers_count INTEGER, forks_count INTEGER, open_issues_count INTEGER, size INTEGER,
  created_at TEXT, updated_at TEXT, pushed_at TEXT, html_url TEXT, readme TEXT);
CREATE TABLE IF NOT EXISTS issues (
  id INTEGER PRIMARY KEY, repo INTEGER REFERENCES repos(id), number INTEGER, title TEXT, state TEXT,
  user INTEGER REFERENCES users(id), labels TEXT, assignees TEXT, milestone TEXT, comments INTEGER, type TEXT,
  created_at TEXT, updated_at TEXT, closed_at TEXT, html_url TEXT, body TEXT);
CREATE UNIQUE INDEX IF NOT EXISTS issues_number ON issues(repo, number);
CREATE TABLE IF NOT EXISTS pull_requests (
  id INTEGER PRIMARY KEY, repo INTEGER REFERENCES repos(id), number INTEGER, title TEXT, state TEXT, draft INTEGER,
  user INTEGER REFERENCES users(id), base TEXT, head TEXT, created_at TEXT, updated_at TEXT, closed_at TEXT,
  merged_at TEXT, merge_commit_sha TEXT, html_url TEXT, body TEXT);
CREATE TABLE IF NOT EXISTS issue_comments (
  id INTEGER PRIMARY KEY, issue INTEGER REFERENCES issues(id), repo INTEGER REFERENCES repos(id), number INTEGER,
  user INTEGER REFERENCES users(id), created_at TEXT, updated_at TEXT, html_url TEXT, body TEXT);
CREATE INDEX IF NOT EXISTS issue_comments_number ON issue_comments(repo, number);
CREATE TABLE IF NOT EXISTS commits (
  sha TEXT PRIMARY KEY, repo INTEGER REFERENCES repos(id), message TEXT, author_date TEXT, committer_date TEXT,
  author INTEGER REFERENCES users(id), author_name TEXT, html_url TEXT);
CREATE TABLE IF NOT EXISTS releases (
  id INTEGER PRIMARY KEY, repo INTEGER REFERENCES repos(id), tag_name TEXT, name TEXT, draft INTEGER,
  prerelease INTEGER, author INTEGER REFERENCES users(id), created_at TEXT, published_at TEXT, downloads INTEGER,
  html_url TEXT, body TEXT);
CREATE TABLE IF NOT EXISTS tags (
  repo INTEGER REFERENCES repos(id), name TEXT, sha TEXT REFERENCES commits(sha), PRIMARY KEY (repo, name));
CREATE TABLE IF NOT EXISTS contributors (
  repo_id INTEGER REFERENCES repos(id), user_id INTEGER REFERENCES users(id), contributions INTEGER,
  PRIMARY KEY (repo_id, user_id));
CREATE TABLE IF NOT EXISTS workflows (
  repo INTEGER REFERENCES repos(id), filename TEXT, contents TEXT, PRIMARY KEY (repo, filename));
CREATE TABLE IF NOT EXISTS stars (
  user INTEGER REFERENCES users(id), repo INTEGER REFERENCES repos(id), starred_at TEXT, PRIMARY KEY (user, repo));
CREATE TABLE IF NOT EXISTS _synced (
  what TEXT PRIMARY KEY, until TEXT);
"#;

/// One answer from GitHub.
#[derive(Debug, Clone, Default)]
pub struct Answer {
    pub status: u16,
    pub body: Value,
    /// Where the next page is.
    pub next: Option<String>,
    /// When GitHub will answer again, once it has said no more for now (seconds since 1970).
    pub again: Option<i64>,
}

/// GitHub's API: `path` is `/repos/…`, or a next page's whole address.
pub trait Api {
    fn get(&self, path: &str, accept: &str) -> std::result::Result<Answer, String>;
}

/// What's brought in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Which {
    /// One repository.
    Repo(String, String),
    /// Every repository of a person or an organisation.
    Owner(String),
    /// What a person starred.
    Stars(String),
}

fn good(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !matches!(name, "." | "..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl Which {
    /// Reads `owner/repo`, `owner`, `stars of owner`, or an address on github.com.
    pub fn of(text: &str) -> Result<Which> {
        let no = || {
            Error(
                "Give a repository as owner/name, a person's or an organisation's name for all of theirs, or an address on github.com."
                    .into(),
            )
        };
        let t = text.trim();
        let stars = t
            .strip_prefix("stars of ")
            .or_else(|| t.strip_prefix("stars:"))
            .map(str::trim);
        let t = stars.unwrap_or(t).trim_start_matches('@');
        let site = t.split_once("github.com").map(|(before, rest)| {
            (
                matches!(
                    before,
                    "" | "https://" | "http://" | "https://www." | "www." | "git@" | "ssh://git@"
                ),
                rest,
            )
        });
        let (starred, t) = match site {
            Some((false, _)) => return Err(no()),
            Some((true, rest)) => {
                let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
                (
                    query.split('&').any(|q| q == "tab=stars"),
                    path.trim_start_matches(['/', ':']),
                )
            }
            None => (false, t),
        };
        let mut parts = t.trim_end_matches('/').split('/');
        let owner = parts.next().unwrap_or_default().to_string();
        let repo = parts.next().map(|r| r.strip_suffix(".git").unwrap_or(r));
        if !good(&owner) || (site.is_none() && parts.next().is_some()) {
            return Err(no());
        }
        match repo {
            _ if stars.is_some() || starred => Ok(Which::Stars(owner)),
            None => Ok(Which::Owner(owner)),
            Some(r) if good(r) => Ok(Which::Repo(owner, r.to_string())),
            Some(_) => Err(no()),
        }
    }

    pub fn words(&self) -> String {
        match self {
            Which::Repo(o, r) => format!("{o}/{r}"),
            Which::Owner(o) => o.clone(),
            Which::Stars(o) => format!("stars of {o}"),
        }
    }
}

/// What came.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Came {
    pub repos: usize,
    pub issues: usize,
    pub pull_requests: usize,
    pub comments: usize,
    pub commits: usize,
    pub releases: usize,
    /// There's more than one look takes: the next goes on from here.
    pub more: bool,
}

/// Why it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// GitHub answers no more until then (seconds since 1970).
    Wait(i64),
    /// The person said so.
    Asked,
    Failed(String),
}

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Failed(e.0)
    }
}

impl From<rusqlite::Error> for Stop {
    fn from(e: rusqlite::Error) -> Stop {
        Stop::Failed(Error::from(e).0)
    }
}

/// Opens (or makes) the file.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let c = fusion_db::open(path)?;
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    // (what a row points at may come after it)
    c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = OFF;")?;
    c.execute_batch(SCHEMA)?;
    Ok(c)
}

type Row<'a> = [(&'a str, Value)];

/// Puts a page away, and says whether to ask for the next.
type Put<'a> = dyn FnMut(&Connection, &[Value], &mut Came) -> Result<bool> + 'a;

fn put(c: &Connection, table: &str, row: &Row<'_>) -> Result<()> {
    let names: Vec<String> = row.iter().map(|(n, _)| quoted(n)).collect();
    c.prepare_cached(&format!(
        "INSERT OR REPLACE INTO {} ({}) VALUES ({})",
        quoted(table),
        names.join(", "),
        vec!["?"; row.len()].join(", ")
    ))?
    .execute(params_from_iter(row.iter().map(|(_, v)| cell(v))))?;
    Ok(())
}

fn user(c: &Connection, u: &Value) -> Result<Value> {
    if !u["id"].is_i64() {
        return Ok(Value::Null);
    }
    c.prepare_cached(
        "INSERT INTO users (id, login, name, type, html_url) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(id) DO UPDATE SET login = ?2, name = coalesce(?3, name), type = ?4, html_url = ?5",
    )?
    .execute(params_from_iter(
        ["id", "login", "name", "type", "html_url"].map(|k| cell(&u[k])),
    ))?;
    Ok(u["id"].clone())
}

fn names(v: &Value, key: &str) -> Value {
    let all: Vec<&str> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x[key].as_str().or_else(|| x.as_str()))
        .collect();
    if all.is_empty() {
        Value::Null
    } else {
        json!(all.join(", "))
    }
}

fn repo(c: &Connection, r: &Value) -> Result<i64> {
    let id = r["id"]
        .as_i64()
        .ok_or_else(|| Error("GitHub's answer wasn't a repository.".into()))?;
    let owner = user(c, &r["owner"])?;
    let readme: Option<String> = c
        .query_row("SELECT readme FROM repos WHERE id = ?", [id], |r| r.get(0))
        .optional()?
        .flatten();
    let mut row: Vec<(&str, Value)> = vec![
        ("owner", owner),
        ("topics", names(&r["topics"], "name")),
        ("license", r["license"]["spdx_id"].clone()),
        ("readme", json!(readme)),
    ];
    for k in [
        "id",
        "full_name",
        "name",
        "description",
        "private",
        "fork",
        "archived",
        "language",
        "homepage",
        "default_branch",
        "stargazers_count",
        "forks_count",
        "open_issues_count",
        "size",
        "created_at",
        "updated_at",
        "pushed_at",
        "html_url",
    ] {
        row.push((k, r[k].clone()));
    }
    put(c, "repos", &row)?;
    Ok(id)
}

/// The number at the end of an address.
fn number_of(url: &Value) -> Option<i64> {
    url.as_str()?.rsplit('/').next()?.parse().ok()
}

/// One look at GitHub, with what it needs.
struct Look<'a> {
    c: &'a mut Connection,
    api: &'a dyn Api,
    /// What it's doing now, in words; false: stop.
    tell: &'a mut dyn FnMut(&str) -> bool,
    came: Came,
}

const JSON: &str = "application/vnd.github+json";

impl Look<'_> {
    /// An answer; None when there's nothing there (no README, issues turned off, an empty repository).
    fn get(&mut self, path: &str, accept: &str) -> std::result::Result<Option<Answer>, Stop> {
        let a = self.api.get(path, accept).map_err(Stop::Failed)?;
        match a.status {
            200..=299 => Ok(Some(a)),
            _ if a.again.is_some() => Err(Stop::Wait(a.again.unwrap_or(0))),
            404 | 409 | 410 | 451 => Ok(None),
            401 => Err(Stop::Failed(
                "GitHub doesn't take this token any more. Make a new one and save it here.".into(),
            )),
            n => Err(Stop::Failed(format!(
                "GitHub answered {n}: {}",
                a.body["message"].as_str().unwrap_or("no reason given")
            ))),
        }
    }

    fn until(&self, what: &str) -> Result<Option<String>> {
        Ok(self
            .c
            .query_row("SELECT until FROM _synced WHERE what = ?", [what], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Goes through a list a page at a time. `each` puts a page away and says whether to go on; what it wrote and how
    /// far it is (`upto` of the page) are kept together, so being stopped loses nothing.
    fn list(
        &mut self,
        path: &str,
        accept: &str,
        what: Option<&str>,
        each: &mut Put<'_>,
        upto: &dyn Fn(&[Value]) -> Option<String>,
    ) -> std::result::Result<bool, Stop> {
        let mut at = path.to_string();
        for _ in 0..PAGES {
            let Some(a) = self.get(&at, accept)? else {
                return Ok(true);
            };
            let rows = a.body.as_array().cloned().unwrap_or_default();
            let tx = self.c.transaction()?;
            let on = each(&tx, &rows, &mut self.came)?;
            if let (Some(w), Some(t)) = (what, upto(&rows)) {
                tx.execute(
                    "INSERT OR REPLACE INTO _synced VALUES (?, ?)",
                    params![w, t],
                )?;
            }
            tx.commit()?;
            match a.next {
                Some(n) if on => at = n,
                _ => return Ok(true),
            }
        }
        self.came.more = true;
        Ok(false)
    }

    fn say(&mut self, what: &str) -> std::result::Result<(), Stop> {
        if (self.tell)(what) {
            Ok(())
        } else {
            Err(Stop::Asked)
        }
    }

    /// Everything of one repository. The numbers of the issues that changed are put in `changed`.
    fn repo(&mut self, full: &str, changed: &mut BTreeSet<i64>) -> std::result::Result<i64, Stop> {
        self.say(full)?;
        let Some(a) = self.get(&format!("/repos/{full}"), JSON)? else {
            return Err(Stop::Failed(format!(
                "{full} isn't on GitHub, or it's private. For a private repository, save a token that can read it."
            )));
        };
        let id = repo(self.c, &a.body)?;
        // (renamed: its new name)
        let full = a.body["full_name"].as_str().unwrap_or(full).to_string();
        let base = format!("/repos/{full}");
        self.came.repos += 1;
        let readme = self
            .get(&format!("{base}/readme"), "application/vnd.github.raw+json")?
            .and_then(|a| a.body.as_str().map(str::to_string));
        self.c.execute(
            "UPDATE repos SET readme = ? WHERE id = ?",
            params![readme, id],
        )?;

        self.say(&format!("{full}: issues"))?;
        let what = format!("{id} issues");
        let since = self
            .until(&what)?
            .map(|t| format!("&since={t}"))
            .unwrap_or_default();
        let last = |k: &'static str| {
            move |rows: &[Value]| rows.last().and_then(|r| r[k].as_str()).map(str::to_string)
        };
        self.list(
            &format!("{base}/issues?state=all&sort=updated&direction=asc&per_page=100{since}"),
            JSON,
            Some(&what),
            &mut |c, rows, came| {
                for i in rows {
                    let pull = i["pull_request"].is_object();
                    let mut row: Vec<(&str, Value)> = vec![
                        ("repo", json!(id)),
                        ("user", user(c, &i["user"])?),
                        ("labels", names(&i["labels"], "name")),
                        ("assignees", names(&i["assignees"], "login")),
                        ("milestone", i["milestone"]["title"].clone()),
                        ("type", json!(if pull { "pull" } else { "issue" })),
                    ];
                    for k in [
                        "id",
                        "number",
                        "title",
                        "state",
                        "comments",
                        "created_at",
                        "updated_at",
                        "closed_at",
                        "html_url",
                        "body",
                    ] {
                        row.push((k, i[k].clone()));
                    }
                    put(c, "issues", &row)?;
                    changed.extend(i["number"].as_i64());
                    came.issues += usize::from(!pull);
                }
                Ok(true)
            },
            &last("updated_at"),
        )?;

        self.say(&format!("{full}: comments"))?;
        let what = format!("{id} comments");
        let since = self
            .until(&what)?
            .map(|t| format!("&since={t}"))
            .unwrap_or_default();
        self.list(
            &format!("{base}/issues/comments?sort=updated&direction=asc&per_page=100{since}"),
            JSON,
            Some(&what),
            &mut |c, rows, came| {
                for m in rows {
                    let n = number_of(&m["issue_url"]);
                    let issue: Option<i64> = c
                        .query_row(
                            "SELECT id FROM issues WHERE repo = ? AND number = ?",
                            params![id, n],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let mut row: Vec<(&str, Value)> = vec![
                        ("repo", json!(id)),
                        ("issue", json!(issue)),
                        ("number", json!(n)),
                        ("user", user(c, &m["user"])?),
                    ];
                    for k in ["id", "created_at", "updated_at", "html_url", "body"] {
                        row.push((k, m[k].clone()));
                    }
                    put(c, "issue_comments", &row)?;
                    changed.extend(n);
                    came.comments += 1;
                }
                Ok(true)
            },
            &last("updated_at"),
        )?;

        self.say(&format!("{full}: pull requests"))?;
        // (this list has no `since`: newest first, up to what's here)
        let done: Option<String> = self.until(&format!("{id} pulls"))?;
        let mut newest: Option<String> = None;
        self.list(
            &format!("{base}/pulls?state=all&sort=updated&direction=desc&per_page=100"),
            JSON,
            None,
            &mut |c, rows, came| {
                for p in rows {
                    let at = p["updated_at"].as_str().map(str::to_string);
                    if newest.is_none() {
                        newest = at.clone();
                    }
                    if done.is_some() && at <= done {
                        return Ok(false);
                    }
                    let mut row: Vec<(&str, Value)> = vec![
                        ("repo", json!(id)),
                        ("user", user(c, &p["user"])?),
                        ("base", p["base"]["ref"].clone()),
                        ("head", p["head"]["label"].clone()),
                    ];
                    for k in [
                        "id",
                        "number",
                        "title",
                        "state",
                        "draft",
                        "created_at",
                        "updated_at",
                        "closed_at",
                        "merged_at",
                        "merge_commit_sha",
                        "html_url",
                        "body",
                    ] {
                        row.push((k, p[k].clone()));
                    }
                    put(c, "pull_requests", &row)?;
                    came.pull_requests += 1;
                }
                Ok(true)
            },
            &|_| None,
        )?;
        if let Some(t) = newest {
            self.c.execute(
                "INSERT OR REPLACE INTO _synced VALUES (?, ?)",
                params![format!("{id} pulls"), t],
            )?;
        }

        self.say(&format!("{full}: commits"))?;
        // (newest first, and the date says nothing of what's in between: pages until one that's all here)
        self.list(
            &format!("{base}/commits?per_page=100"),
            JSON,
            None,
            &mut |c, rows, came| {
                let mut new = 0;
                for k in rows {
                    let sha = k["sha"].as_str().unwrap_or_default();
                    let here: i64 =
                        c.query_row("SELECT count(*) FROM commits WHERE sha = ?", [sha], |r| {
                            r.get(0)
                        })?;
                    if here > 0 {
                        continue;
                    }
                    new += 1;
                    let i = &k["commit"];
                    put(
                        c,
                        "commits",
                        &[
                            ("sha", k["sha"].clone()),
                            ("repo", json!(id)),
                            ("message", i["message"].clone()),
                            ("author_date", i["author"]["date"].clone()),
                            ("committer_date", i["committer"]["date"].clone()),
                            ("author", user(c, &k["author"])?),
                            ("author_name", i["author"]["name"].clone()),
                            ("html_url", k["html_url"].clone()),
                        ],
                    )?;
                }
                came.commits += new;
                Ok(new > 0)
            },
            &|_| None,
        )?;

        self.say(&format!("{full}: releases"))?;
        self.list(
            &format!("{base}/releases?per_page=100"),
            JSON,
            None,
            &mut |c, rows, came| {
                for r in rows {
                    let got: i64 = r["assets"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a["download_count"].as_i64())
                        .sum();
                    let mut row: Vec<(&str, Value)> = vec![
                        ("repo", json!(id)),
                        ("author", user(c, &r["author"])?),
                        ("downloads", json!(got)),
                    ];
                    for k in [
                        "id",
                        "tag_name",
                        "name",
                        "draft",
                        "prerelease",
                        "created_at",
                        "published_at",
                        "html_url",
                        "body",
                    ] {
                        row.push((k, r[k].clone()));
                    }
                    put(c, "releases", &row)?;
                    came.releases += 1;
                }
                Ok(true)
            },
            &|_| None,
        )?;
        self.list(
            &format!("{base}/tags?per_page=100"),
            JSON,
            None,
            &mut |c, rows, _| {
                for t in rows {
                    let sha = t["commit"]["sha"].clone();
                    put(
                        c,
                        "tags",
                        &[
                            ("repo", json!(id)),
                            ("name", t["name"].clone()),
                            ("sha", sha),
                        ],
                    )?;
                }
                Ok(true)
            },
            &|_| None,
        )?;
        self.say(&format!("{full}: people"))?;
        self.list(
            &format!("{base}/contributors?per_page=100"),
            JSON,
            None,
            &mut |c, rows, _| {
                for u in rows {
                    let who = user(c, u)?;
                    if !who.is_null() {
                        let n = u["contributions"].clone();
                        put(
                            c,
                            "contributors",
                            &[
                                ("repo_id", json!(id)),
                                ("user_id", who),
                                ("contributions", n),
                            ],
                        )?;
                    }
                }
                Ok(true)
            },
            &|_| None,
        )?;
        self.list(
            &format!("{base}/stargazers?per_page=100"),
            "application/vnd.github.star+json",
            None,
            &mut |c, rows, _| {
                for s in rows {
                    let who = user(c, &s["user"])?;
                    if !who.is_null() {
                        put(
                            c,
                            "stars",
                            &[
                                ("user", who),
                                ("repo", json!(id)),
                                ("starred_at", s["starred_at"].clone()),
                            ],
                        )?;
                    }
                }
                Ok(true)
            },
            &|_| None,
        )?;
        let files = self.get(&format!("{base}/contents/.github/workflows"), JSON)?;
        self.c
            .execute("DELETE FROM workflows WHERE repo = ?", [id])?;
        for f in files.iter().filter_map(|a| a.body.as_array()).flatten() {
            let Some(n) = f["name"]
                .as_str()
                .filter(|n| n.ends_with(".yml") || n.ends_with(".yaml"))
            else {
                continue;
            };
            let text = self.get(
                &format!("{base}/contents/.github/workflows/{}", address(n)),
                "application/vnd.github.raw+json",
            )?;
            let text = text.map(|a| a.body).unwrap_or_default();
            put(
                self.c,
                "workflows",
                &[
                    ("repo", json!(id)),
                    ("filename", json!(n)),
                    ("contents", text),
                ],
            )?;
        }
        Ok(id)
    }
}

/// A name as an address has it.
fn address(n: &str) -> String {
    n.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// Brings in what's new of `which`, telling `tell` what it's at (false: stop). `files`: the folder its Markdown goes in.
pub fn bring(
    c: &mut Connection,
    api: &dyn Api,
    which: &Which,
    files: Option<Files<'_>>,
    tell: &mut dyn FnMut(&str) -> bool,
) -> (Came, Option<Stop>) {
    let mut l = Look {
        c,
        api,
        tell,
        came: Came::default(),
    };
    let end = go(&mut l, which, files).err();
    (l.came, end)
}

fn go(l: &mut Look<'_>, which: &Which, files: Option<Files<'_>>) -> std::result::Result<(), Stop> {
    let one = |l: &mut Look<'_>, full: &str| {
        let mut changed = BTreeSet::new();
        let id = l.repo(full, &mut changed);
        // (what came before it was stopped is written too: its issues wouldn't count as changed next time)
        if let Some(to) = files {
            let known: Option<i64> =
                l.c.query_row(
                    "SELECT id FROM repos WHERE full_name = ? COLLATE NOCASE",
                    [full],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = id.as_ref().ok().copied().or(known) {
                write_files(l.c, id, &changed, to)?;
            }
        }
        id.map(|_| ())
    };
    match which {
        Which::Repo(o, r) => one(l, &format!("{o}/{r}")),
        Which::Owner(o) => {
            let mut all: Vec<String> = Vec::new();
            l.say(o)?;
            let mut path = format!("/users/{o}/repos?per_page=100&sort=pushed");
            // (a token sees its own person's private ones only where it asks for its own)
            if let Some(me) = l.get("/user", JSON).ok().flatten()
                && me.body["login"]
                    .as_str()
                    .is_some_and(|m| m.eq_ignore_ascii_case(o))
            {
                path = "/user/repos?per_page=100&sort=pushed&affiliation=owner".into();
            }
            if l.get(&format!("/users/{o}"), JSON)?.is_none() {
                return Err(Stop::Failed(format!(
                    "There's nobody called {o} on GitHub."
                )));
            }
            l.list(
                &path,
                JSON,
                None,
                &mut |c, rows, _| {
                    for r in rows {
                        repo(c, r)?;
                        all.extend(r["full_name"].as_str().map(str::to_string));
                    }
                    Ok(true)
                },
                &|_| None,
            )?;
            for full in all {
                one(l, &full)?;
            }
            Ok(())
        }
        Which::Stars(o) => {
            l.say(&which.words())?;
            let Some(who) = l.get(&format!("/users/{o}"), JSON)? else {
                return Err(Stop::Failed(format!(
                    "There's nobody called {o} on GitHub."
                )));
            };
            let me = user(l.c, &who.body)?;
            l.list(
                &format!("/users/{o}/starred?per_page=100"),
                "application/vnd.github.star+json",
                None,
                &mut |c, rows, came| {
                    let mut new = 0;
                    for s in rows {
                        let id = repo(c, &s["repo"])?;
                        let here: i64 = c.query_row(
                            "SELECT count(*) FROM stars WHERE user = ? AND repo = ?",
                            params![me.as_i64(), id],
                            |r| r.get(0),
                        )?;
                        new += usize::from(here == 0);
                        put(
                            c,
                            "stars",
                            &[
                                ("user", me.clone()),
                                ("repo", json!(id)),
                                ("starred_at", s["starred_at"].clone()),
                            ],
                        )?;
                    }
                    came.repos += new;
                    Ok(true)
                },
                &|_| None,
            )?;
            Ok(())
        }
    }
}

/// A title as a file's name: `12 The door sticks.md`.
fn file_name(n: &str, title: &str) -> String {
    let t: String = title
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|#[]"#.contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let t: String = t
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(NAME)
        .collect();
    format!("{} {}", n, t)
        .trim()
        .trim_end_matches('.')
        .to_string()
        + ".md"
}

/// Where the files go, and the latest date one may have: a watched folder leaves what was written a moment ago for later.
#[derive(Debug, Clone, Copy)]
pub struct Files<'a> {
    pub to: &'a Path,
    pub settled: SystemTime,
}

/// `at`: when it was last changed on GitHub, in seconds.
fn keep(path: &Path, text: &str, at: Option<i64>, settled: SystemTime) -> Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|t| t == text) {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let part = path.with_extension("part");
    std::fs::write(&part, text)?;
    let when = at
        .and_then(|t| UNIX_EPOCH.checked_add(Duration::from_secs(u64::try_from(t).ok()?)))
        .map_or(settled, |t| t.min(settled));
    if let Ok(f) = std::fs::File::options().write(true).open(&part) {
        // (a file system without dates keeps the file all the same)
        let _ = f.set_times(std::fs::FileTimes::new().set_modified(when));
    }
    std::fs::rename(&part, path)?;
    Ok(())
}

/// Writes a repository's README, the issues and pull requests in `changed` with their comments, and its releases under
/// `<to>/<owner>/<name>`. A file that's as it should be isn't touched.
pub fn write_files(
    c: &Connection,
    id: i64,
    changed: &BTreeSet<i64>,
    files: Files<'_>,
) -> Result<()> {
    let Files { to, settled } = files;
    let (full, readme, pushed): (String, Option<String>, Option<i64>) = c.query_row(
        "SELECT full_name, readme, unixepoch(pushed_at) FROM repos WHERE id = ?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let Some((o, n)) = full.split_once('/').filter(|(o, n)| good(o) && good(n)) else {
        return Err(Error(format!(
            "{full} isn't a name Fusion can use for a folder."
        )));
    };
    let dir: PathBuf = to.join(o).join(n);
    if let Some(t) = readme.filter(|t| !t.trim().is_empty()) {
        keep(&dir.join("README.md"), &t, pushed, settled)?;
    }
    let mut issue = c.prepare(
        "SELECT i.id, i.title, i.type, i.state, u.login, i.created_at, i.labels, i.html_url, i.body, \
         unixepoch(i.updated_at) FROM issues i \
         LEFT JOIN users u ON u.id = i.user WHERE i.repo = ? AND i.number = ?",
    )?;
    let mut said = c.prepare(
        "SELECT u.login, m.created_at, m.body FROM issue_comments m LEFT JOIN users u ON u.id = m.user \
         WHERE m.repo = ? AND m.number = ? ORDER BY m.created_at, m.id",
    )?;
    let day = |t: &str| t.get(..10).unwrap_or(t).to_string();
    for n in changed {
        type Told = (
            i64,
            String,
            String,
            String,
            Option<String>,
            String,
            Option<String>,
            String,
            Option<String>,
            Option<i64>,
        );
        let Some((_, title, kind, state, who, at, labels, url, body, changed)): Option<Told> =
            issue
                .query_row(params![id, n], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                    ))
                })
                .optional()?
        else {
            continue;
        };
        let what = if kind == "pull" {
            "Pull request"
        } else {
            "Issue"
        };
        let mut t = format!(
            "# {title}\n\n{what} {n} in {full}, {state}. {} wrote it on {}.{}\n{url}\n\n{}\n",
            who.as_deref().unwrap_or("Someone"),
            day(&at),
            labels.map(|l| format!(" Labels: {l}.")).unwrap_or_default(),
            body.unwrap_or_default().trim()
        );
        let mut rows = said.query(params![id, n])?;
        while let Some(r) = rows.next()? {
            let (who, at, body): (Option<String>, String, Option<String>) =
                (r.get(0)?, r.get(1)?, r.get(2)?);
            t.push_str(&format!(
                "\n## {}, {}\n\n{}\n",
                who.as_deref().unwrap_or("Someone"),
                day(&at),
                body.unwrap_or_default().trim()
            ));
        }
        let folder = dir.join(if kind == "pull" {
            "pull requests"
        } else {
            "issues"
        });
        // (a new title is a new name: the file with the old one goes)
        let name = file_name(&n.to_string(), &title);
        for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let f = e.file_name().to_string_lossy().into_owned();
            if f != name && f.starts_with(&format!("{n} ")) && f.ends_with(".md") {
                std::fs::remove_file(e.path())?;
            }
        }
        keep(&folder.join(name), &t, changed, settled)?;
    }
    let mut st = c.prepare(
        "SELECT coalesce(nullif(name, ''), tag_name), tag_name, coalesce(published_at, created_at), html_url, body, \
         unixepoch(coalesce(published_at, created_at)) FROM releases WHERE repo = ? AND coalesce(draft, 0) = 0",
    )?;
    let mut rows = st.query([id])?;
    while let Some(r) = rows.next()? {
        let (name, tag, at, url, body): (String, String, Option<String>, String, Option<String>) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
        let Some(body) = body.filter(|b| !b.trim().is_empty()) else {
            continue;
        };
        let t = format!(
            "# {name}\n\nRelease {tag} of {full}, {}.\n{url}\n\n{}\n",
            day(at.as_deref().unwrap_or("not published")),
            body.trim()
        );
        keep(
            &dir.join("releases").join(file_name(&tag, "")),
            &t,
            r.get(5)?,
            settled,
        )?;
    }
    Ok(())
}

/// How much is in the file: a kind, and how many.
pub fn counts(c: &Connection) -> Result<Vec<(String, i64)>> {
    [
        "repos",
        "issues",
        "pull_requests",
        "issue_comments",
        "commits",
        "releases",
        "stars",
    ]
    .iter()
    .map(|t| {
        let n = c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))?;
        Ok(((*t).to_string(), n))
    })
    .collect()
}

#[cfg(test)]
pub(crate) fn cells(c: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut st = c.prepare(sql).expect("sql");
    let n = st.column_count();
    st.query_map([], |r| (0..n).map(|i| r.get(i)).collect())
        .expect("rows")
        .collect::<std::result::Result<_, _>>()
        .expect("cells")
}
