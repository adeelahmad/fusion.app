use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Map, Value, json};

use crate::export::{self, About, Format, What};
use crate::github::{self, Answer, Api, Came, Stop, Which};
use crate::{Ask, Filter, Sheet, Source, Test};

/// A folder of a test's own, gone when it's over.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("fusion-tables-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).expect("folder");
        Dir(d)
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sheet(name: &str, columns: &[&str], rows: &[&[&str]]) -> Sheet {
    Sheet {
        name: name.into(),
        columns: columns.iter().map(|c| c.to_string()).collect(),
        rows: rows
            .iter()
            .map(|r| {
                let m: Map<String, Value> = columns
                    .iter()
                    .map(|c| c.to_string())
                    .zip(r.iter().map(|v| json!(v)))
                    .collect();
                Value::Object(m)
            })
            .collect(),
    }
}

fn boats() -> Source {
    Source::sheets(&[sheet(
        "Boats",
        &["name", "length", "harbour", "phone"],
        &[
            &["Kestrel", "7.5", "Whitby", "0113 496"],
            &["Merry Dancer", "12", "Whitby", "0114 497"],
            &["Old Tom", "9", "Oban", "0115 498"],
            &["Sandpiper", "", "Oban", "0116 499"],
            &["Curlew", "10", "", "0117 500"],
        ],
    )])
    .expect("sheets")
}

fn ask(filters: &[(&str, Test, Value)]) -> Ask {
    Ask {
        table: "Boats".into(),
        filters: filters
            .iter()
            .map(|(c, t, v)| Filter {
                column: (*c).into(),
                test: *t,
                value: v.clone(),
            })
            .collect(),
        ..Ask::default()
    }
}

fn first(s: &Source, a: &Ask) -> Vec<String> {
    s.page(a)
        .expect("page")
        .rows
        .iter()
        .map(|r| r[0].as_str().unwrap_or("").to_string())
        .collect()
}

#[test]
fn a_sheet_is_a_table_whose_numbers_are_numbers() {
    let s = boats();
    let t = s.table("Boats").expect("table");
    let kinds: Vec<&str> = t.columns.iter().map(|c| c.kind.as_str()).collect();
    assert_eq!(kinds, ["TEXT", "NUMERIC", "TEXT", "TEXT"]);
    let sorted = Ask {
        sort: Some("length".into()),
        desc: true,
        ..ask(&[])
    };
    assert_eq!(
        first(&s, &sorted)[..4],
        ["Merry Dancer", "Curlew", "Old Tom", "Kestrel"]
    );
}

#[test]
fn every_filter_says_what_it_says() {
    let s = boats();
    for (c, t, v, want) in [
        ("harbour", Test::Is, json!("whitby"), 2),
        ("harbour", Test::Not, json!("Whitby"), 3),
        ("name", Test::Has, json!("ER"), 2),
        ("name", Test::HasNot, json!("er"), 3),
        ("name", Test::Starts, json!("old"), 1),
        ("length", Test::Is, json!("12"), 1),
        ("length", Test::More, json!("9"), 2),
        ("length", Test::AtLeast, json!(9), 3),
        ("length", Test::Less, json!("9"), 1),
        ("length", Test::AtMost, json!("9"), 2),
        ("harbour", Test::Empty, json!(null), 1),
        ("length", Test::Filled, json!(null), 4),
    ] {
        let p = s.page(&ask(&[(c, t, v)])).expect("page");
        assert_eq!(
            (p.rows.len(), p.total),
            (want, Some(want as i64)),
            "{c} {t:?}"
        );
    }
    let words = Ask {
        q: "oban tom".into(),
        ..ask(&[])
    };
    assert_eq!(first(&s, &words), ["Old Tom"]);
    assert!(s.page(&ask(&[("nothing", Test::Is, json!(1))])).is_err());
}

#[test]
fn pages_and_counts() {
    let s = boats();
    let a = Ask {
        limit: 2,
        offset: 2,
        facets: vec!["harbour".into()],
        ..ask(&[])
    };
    let p = s.page(&a).expect("page");
    assert_eq!((p.rows.len(), p.cut, p.total), (2, true, Some(5)));
    assert_eq!(p.facets[0].values[0], (json!("Oban"), 2));
    assert_eq!(p.facets[0].values.len(), 3);
    let one = s.row(&a).expect("row");
    assert_eq!(one[0], ("name".to_string(), json!("Old Tom")));
}

#[test]
fn a_query_fills_its_blanks_and_says_when_one_is_missing() {
    let s = boats();
    let sql = "SELECT name FROM Boats WHERE length > :least ORDER BY name";
    assert_eq!(s.blanks(sql).expect("blanks"), ["least"]);
    let mut m = Map::new();
    assert!(
        s.query(sql, &m, 10)
            .expect_err("missing")
            .0
            .contains("least")
    );
    m.insert("least".into(), json!(9));
    assert_eq!(
        s.query(sql, &m, 10).expect("rows").rows,
        [[json!("Curlew")], [json!("Merry Dancer")]]
    );
    assert!(s.query(sql, &m, 1).expect("rows").cut);
}

#[test]
fn a_query_that_never_ends_is_ended() {
    let s = boats();
    s.set_patience(std::time::Duration::from_millis(200));
    let e = s
        .query(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n",
            &Map::new(),
            1,
        )
        .expect_err("ended");
    assert!(e.0.contains("too long"), "{e}");
    assert!(s.count("Boats").is_ok());
}

#[test]
fn a_file_is_never_changed() {
    let d = Dir::new();
    let f = d.at("shop.db");
    {
        let c = fusion_db::open_plain(&f).expect("make");
        c.execute_batch(
            "CREATE TABLE makers (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE things (id INTEGER PRIMARY KEY, maker INTEGER REFERENCES makers, name TEXT, picture BLOB);
             CREATE VIRTUAL TABLE words USING fts5(name);
             INSERT INTO makers VALUES (1, 'Ash');
             INSERT INTO things VALUES (1, 1, 'Cup', x'010203');",
        )
        .expect("rows");
    }
    let before = std::fs::read(&f).expect("read");
    let s = Source::file(&f).expect("open");
    let names: Vec<String> = s
        .tables()
        .expect("tables")
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["makers", "things", "words"]);
    let t = s.table("things").expect("table");
    assert_eq!(t.columns[1].links, Some(("makers".into(), "id".into())));
    let other = d.at("other.db");
    for sql in [
        "DELETE FROM things".to_string(),
        "INSERT INTO makers VALUES (2, 'Elm')".into(),
        "DROP TABLE things".into(),
        "CREATE TEMP TABLE t (a)".into(),
        "PRAGMA query_only = OFF".into(),
        "PRAGMA table_info(things)".into(),
        "VACUUM".into(),
        "BEGIN".into(),
        format!("ATTACH '{}' AS o", other.display()),
        format!("VACUUM INTO '{}'", other.display()),
        "SELECT load_extension('x')".into(),
        "SELECT 1; DELETE FROM things".into(),
        "WITH a AS (SELECT 1) DELETE FROM things".into(),
        "EXPLAIN SELECT 1".into(),
        "".into(),
    ] {
        assert!(s.query(&sql, &Map::new(), 5).is_err(), "{sql}");
    }
    let p = s
        .query("SELECT * FROM things", &Map::new(), 5)
        .expect("read");
    assert_eq!(p.rows[0][3], json!("[3 bytes]"));
    drop(s);
    assert_eq!(std::fs::read(&f).expect("read"), before);
    assert!(!other.exists());
    std::fs::write(
        &other,
        "not a database, only some words that go on for a while",
    )
    .expect("write");
    assert!(Source::file(&other).is_err());
    // the same file from memory, also one that wrote ahead
    let mut raw = std::fs::read(&f).expect("read");
    raw[18..20].fill(2);
    let s = Source::bytes(raw).expect("in memory");
    assert!(!s.tables().expect("tables").is_empty());
    assert!(Source::bytes(b"not a database".to_vec()).is_err());
}

fn mask(t: &str) -> Option<String> {
    t.contains("4929 1234")
        .then(|| t.replace("4929 1234", "••••"))
}

/// A catalogue with the least that some of the tables need, and things nobody may read.
fn catalogue(d: &Dir) -> PathBuf {
    let f = d.at("catalogue.db");
    let c = fusion_db::open_plain(&f).expect("make");
    c.execute_batch(
        "CREATE TABLE todos (id INTEGER PRIMARY KEY, text TEXT, home_id INTEGER, due TEXT, done REAL, created REAL, deleted REAL);
         CREATE TABLE homes (id INTEGER PRIMARY KEY, kind TEXT, name TEXT, parent_id INTEGER, status TEXT, archived INTEGER);
         CREATE TABLE paper_fields (id INTEGER PRIMARY KEY, name TEXT, value TEXT, hidden INTEGER);
         INSERT INTO todos VALUES (1, 'Renew passport 4929 1234', 1, '2026-12-31', NULL, 1798500000, NULL),
                                  (2, 'A deleted secret', NULL, NULL, NULL, 1798500000, 1798500001);
         INSERT INTO homes VALUES (1, 'project', 'Boat', NULL, 'active', 0);
         INSERT INTO paper_fields VALUES (1, 'number', '4929 1234', 1);",
    )
    .expect("rows");
    f
}

#[test]
fn the_library_shows_its_tables_and_nothing_else() {
    let d = Dir::new();
    let s = Source::library(&catalogue(&d), mask).expect("open");
    let names: Vec<String> = s
        .tables()
        .expect("tables")
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["projects", "todos"]);
    let q = |sql: &str| s.query(sql, &Map::new(), 50);
    let p = q("SELECT t.text, p.name FROM todos t JOIN projects p ON p.id = t.project_id")
        .expect("join");
    assert_eq!(p.rows, [[json!("Renew passport ••••"), json!("Boat")]]);
    // (counting, ordering and grouping read through the same door)
    assert_eq!(
        q("SELECT count(*) FROM todos").expect("count").rows[0][0],
        json!(1)
    );
    assert_eq!(
        q("SELECT count(*) FROM todos t JOIN projects p ON p.id = t.project_id")
            .expect("count")
            .rows[0][0],
        json!(1)
    );
    assert!(q("SELECT name, count(*) FROM projects GROUP BY name ORDER BY 2").is_ok());
    assert!(
        q("WITH open AS (SELECT * FROM todos WHERE done IS NULL) SELECT text FROM open").is_ok()
    );
    assert!(q("SELECT value FROM json_each('[1, 2]')").is_ok());
    for sql in [
        "SELECT * FROM paper_fields",
        "SELECT * FROM main.paper_fields",
        "SELECT * FROM main.todos",
        "SELECT text FROM main.todos WHERE deleted IS NOT NULL",
        "SELECT * FROM homes",
        "SELECT * FROM sqlite_master",
        "SELECT * FROM temp.sqlite_master",
        "SELECT * FROM sqlite_temp_master",
        "SELECT name FROM pragma_table_info('paper_fields')",
        "SELECT * FROM pragma_table_list",
        "SELECT * FROM dbstat",
        // a part of the query, called what a table here is called
        "WITH todos AS (SELECT * FROM paper_fields) SELECT * FROM todos",
        "WITH projects AS (SELECT value FROM paper_fields) SELECT * FROM projects",
        "WITH todos AS (SELECT * FROM main.todos) SELECT * FROM todos",
        "SELECT * FROM (SELECT * FROM paper_fields) todos",
        "SELECT (SELECT value FROM paper_fields) FROM todos",
        "SELECT * FROM todos WHERE EXISTS (SELECT 1 FROM paper_fields WHERE value LIKE '4%')",
        "SELECT * FROM todos UNION ALL SELECT id, value, 1, 1, 1, 1 FROM paper_fields",
        "SELECT * FROM todos ORDER BY (SELECT value FROM paper_fields)",
        "SELECT count(*) FROM paper_fields",
        "SELECT count(*) FROM main.todos WHERE text LIKE '%secret%'",
        "SELECT rowid FROM main.todos",
        "DELETE FROM todos",
    ] {
        let r = q(sql);
        assert!(r.is_err(), "{sql}: {r:?}");
    }
    // the door's own name isn't told
    let e = q("SELECT nothing FROM todos").expect_err("no column");
    assert!(!e.0.contains("todos_"), "{e}");
}

#[test]
fn what_is_taken_away_is_what_was_asked() {
    let d = Dir::new();
    let s = Source::sheets(&[sheet(
        "Sums",
        &["what", "n"],
        &[
            &["=HYPERLINK(\"x\")", "-5"],
            &["a, \"b\"\nc", "2"],
            &["</script><b>&", "3"],
        ],
    )])
    .expect("sheets");
    let a = Ask {
        table: "Sums".into(),
        sort: Some("n".into()),
        ..Ask::default()
    };
    let about = About {
        title: "Sums & <more>".into(),
        source: "Invented".into(),
        ..About::default()
    };
    let out = |f: Format| {
        let to = d.at(&format!("out.{}", f.ending()));
        assert_eq!(
            export::write(&s, &What::Table(&a), f, &about, &to).expect("write"),
            3
        );
        std::fs::read(to).expect("read")
    };
    let text = |f| String::from_utf8(out(f)).expect("text");
    assert_eq!(
        text(Format::Csv),
        "what,n\n\"'=HYPERLINK(\"\"x\"\")\",-5\n\"a, \"\"b\"\"\nc\",2\n</script><b>&,3\n"
    );
    let j: Value = serde_json::from_str(&text(Format::Json)).expect("json");
    assert_eq!(j[1], json!({"what": "a, \"b\"\nc", "n": 2}));
    assert_eq!(text(Format::Lines).lines().count(), 3);
    let page = text(Format::Page);
    assert!(page.contains("Sums &amp; &lt;more&gt;") && page.contains("Source: Invented"));
    assert!(!page.contains("</script><b>") && !page.contains("{{"));
    out(Format::Sqlite);
    let back = Source::file(&d.at("out.db")).expect("open");
    assert_eq!(back.count("Sums").expect("count"), 3);
    // nothing in it: still a file with its columns
    let none = What::Query("SELECT what FROM Sums WHERE n > 10", &Map::new());
    for f in [Format::Csv, Format::Json, Format::Sqlite, Format::Page] {
        let to = d.at(&format!("none.{}", f.ending()));
        assert_eq!(export::write(&s, &none, f, &about, &to).expect("write"), 0);
    }
    assert_eq!(
        std::fs::read_to_string(d.at("none.csv")).expect("read"),
        "what\n"
    );
}

#[test]
fn names_of_what_to_bring_from_github() {
    let repo = |o: &str, r: &str| Ok(Which::Repo(o.into(), r.into()));
    for (t, want) in [
        ("harbour/tides", repo("harbour", "tides")),
        ("https://github.com/harbour/tides", repo("harbour", "tides")),
        (
            "https://github.com/harbour/tides/issues/4?x=1",
            repo("harbour", "tides"),
        ),
        ("git@github.com:harbour/tides.git", repo("harbour", "tides")),
        ("@harbour", Ok(Which::Owner("harbour".into()))),
        ("stars of harbour", Ok(Which::Stars("harbour".into()))),
        (
            "https://github.com/harbour?tab=stars",
            Ok(Which::Stars("harbour".into())),
        ),
    ] {
        assert_eq!(Which::of(t), want, "{t}");
        let w = want.expect("one");
        assert_eq!(Which::of(&w.words()), Ok(w));
    }
    for t in [
        "",
        "a b",
        "a/..",
        "../x",
        "a/b/c",
        "https://evil.example/github.com/a/b",
    ] {
        assert!(Which::of(t).is_err(), "{t}");
    }
}

/// GitHub, as far as a test needs it.
#[derive(Default)]
struct Fake {
    at: HashMap<String, Answer>,
    asked: RefCell<Vec<String>>,
}

impl Fake {
    fn has(&mut self, path: &str, body: Value) -> &mut Answer {
        let a = self.at.entry(path.into()).or_default();
        a.status = 200;
        a.body = body;
        a
    }
}

impl Api for Fake {
    fn get(&self, path: &str, _: &str) -> Result<Answer, String> {
        self.asked.borrow_mut().push(path.into());
        Ok(self.at.get(path).cloned().unwrap_or(Answer {
            status: 404,
            ..Answer::default()
        }))
    }
}

fn who(id: i64, login: &str) -> Value {
    json!({"id": id, "login": login, "type": "User", "html_url": format!("https://github.com/{login}")})
}

fn harbour() -> Fake {
    let mut f = Fake::default();
    let base = "/repos/harbour/tides";
    f.has(
        base,
        json!({"id": 7, "full_name": "harbour/tides", "name": "tides", "owner": who(1, "harbour"),
               "topics": ["sea", "clock"], "license": {"spdx_id": "MIT"}, "private": false,
               "html_url": "https://github.com/harbour/tides"}),
    );
    f.has(
        &format!("{base}/readme"),
        json!("# Tides\n\nWhen the water comes."),
    );
    let issue = |n: i64, title: &str, at: &str, pull: bool| {
        let mut i = json!({"id": 100 + n, "number": n, "title": title, "state": "open", "user": who(2, "wren"),
            "labels": [{"name": "bug"}], "assignees": [], "comments": 1, "created_at": "2026-05-01T08:00:00Z",
            "updated_at": at, "html_url": format!("https://github.com/harbour/tides/issues/{n}"), "body": "It is late."});
        if pull {
            i["pull_request"] = json!({});
        }
        i
    };
    let list = format!("{base}/issues?state=all&sort=updated&direction=asc&per_page=100");
    f.has(
        &list,
        json!([issue(1, "Low tide: wrong?", "2026-05-02T08:00:00Z", false)]),
    )
    .next = Some("page 2".into());
    f.has(
        "page 2",
        json!([issue(2, "Fix the clock", "2026-05-03T08:00:00Z", true)]),
    );
    f.has(
        &format!("{base}/issues/comments?sort=updated&direction=asc&per_page=100"),
        json!([{"id": 900, "issue_url": "https://api.github.com/repos/harbour/tides/issues/1", "user": who(3, "finch"),
                "created_at": "2026-05-02T09:00:00Z", "updated_at": "2026-05-02T09:00:00Z", "body": "Here too."}]),
    );
    f.has(
        &format!("{base}/pulls?state=all&sort=updated&direction=desc&per_page=100"),
        json!([{"id": 500, "number": 2, "title": "Fix the clock", "state": "open", "draft": false, "user": who(2, "wren"),
                "base": {"ref": "main"}, "head": {"label": "wren:clock"}, "updated_at": "2026-05-03T08:00:00Z"}]),
    );
    f.has(
        &format!("{base}/commits?per_page=100"),
        json!([{"sha": "abc", "commit": {"message": "Start", "author": {"name": "Wren", "date": "2026-05-01T07:00:00Z"},
                "committer": {"date": "2026-05-01T07:00:00Z"}}, "author": null}]),
    );
    f.has(
        &format!("{base}/releases?per_page=100"),
        json!([{"id": 40, "tag_name": "v1/a", "name": "First", "draft": false, "author": who(1, "harbour"),
                "created_at": "2026-05-04T08:00:00Z", "published_at": "2026-05-04T08:00:00Z",
                "assets": [{"download_count": 3}, {"download_count": 4}], "html_url": "x", "body": "It works."}]),
    );
    f.has(
        &format!("{base}/stargazers?per_page=100"),
        json!([{"starred_at": "2026-05-05T08:00:00Z", "user": who(3, "finch")}]),
    );
    f
}

fn look(c: &mut rusqlite::Connection, api: &Fake, to: &Path) -> (Came, Option<Stop>) {
    let w = Which::Repo("harbour".into(), "tides".into());
    github::bring(
        c,
        api,
        &w,
        Some(github::Files {
            to,
            settled: std::time::SystemTime::now(),
        }),
        &mut |_| true,
    )
}

#[test]
fn a_repository_comes_with_its_words() {
    let d = Dir::new();
    let mut c = github::open(&d.at("github.db")).expect("open");
    let mut api = harbour();
    let (came, end) = look(&mut c, &api, &d.at("files"));
    assert_eq!(end, None);
    assert_eq!(
        (
            came.repos,
            came.issues,
            came.pull_requests,
            came.comments,
            came.commits,
            came.releases
        ),
        (1, 1, 1, 1, 1, 1)
    );
    let n = |sql: &str| format!("{:?}", github::cells(&c, sql));
    assert!(n("SELECT downloads FROM releases").contains("Integer(7)"));
    assert!(n("SELECT u.login FROM issue_comments m JOIN users u ON u.id = m.user JOIN issues i ON i.id = m.issue").contains("finch"));
    assert!(n("SELECT topics, license, readme FROM repos").contains("sea, clock"));
    let at = d.at("files/harbour/tides");
    let t = std::fs::read_to_string(at.join("issues/1 Low tide wrong.md")).expect("issue");
    assert!(
        t.contains("wren wrote it on 2026-05-01")
            && t.contains("## finch, 2026-05-02")
            && t.contains("Here too."),
        "{t}"
    );
    // (dated as on GitHub: 2026-05-02 08:00)
    assert_eq!(
        std::fs::metadata(at.join("issues/1 Low tide wrong.md"))
            .and_then(|m| m.modified())
            .expect("date"),
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_777_708_800)
    );
    assert!(at.join("pull requests/2 Fix the clock.md").exists());
    assert!(at.join("README.md").exists());
    assert_eq!(
        std::fs::read_dir(at.join("releases"))
            .expect("folder")
            .count(),
        1
    );

    // the next look asks only for what's new, and a new title is a new name
    let base = "/repos/harbour/tides";
    let mut i = json!({"id": 101, "number": 1, "title": "High tide", "state": "closed", "user": who(2, "wren"),
        "created_at": "2026-05-01T08:00:00Z", "updated_at": "2026-06-01T08:00:00Z", "html_url": "x", "body": null});
    i["labels"] = json!([]);
    api.has(
        &format!("{base}/issues?state=all&sort=updated&direction=asc&per_page=100&since=2026-05-03T08:00:00Z"),
        json!([i]),
    );
    api.asked.borrow_mut().clear();
    let (came, end) = look(&mut c, &api, &d.at("files"));
    assert_eq!(
        (
            end,
            came.issues,
            came.pull_requests,
            came.commits,
            came.comments
        ),
        (None, 1, 0, 0, 0)
    );
    assert!(!api.asked.borrow().iter().any(|p| p == "page 2"));
    let names: BTreeSet<String> = std::fs::read_dir(at.join("issues"))
        .expect("folder")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, BTreeSet::from(["1 High tide.md".to_string()]));
    let t = std::fs::read_to_string(at.join("issues/1 High tide.md")).expect("issue");
    assert!(t.contains("Here too."), "its comments are still there: {t}");
}

#[test]
fn told_to_wait_it_keeps_what_came() {
    let d = Dir::new();
    let mut c = github::open(&d.at("github.db")).expect("open");
    let mut api = harbour();
    api.at.insert(
        "page 2".into(),
        Answer {
            status: 403,
            again: Some(1_800_000_000),
            ..Answer::default()
        },
    );
    let (came, end) = look(&mut c, &api, &d.at("files"));
    assert_eq!((came.issues, end), (1, Some(Stop::Wait(1_800_000_000))));
    assert!(
        d.at("files/harbour/tides/issues/1 Low tide wrong.md")
            .exists()
    );
    let kept = github::cells(&c, "SELECT until FROM _synced");
    assert!(format!("{kept:?}").contains("2026-05-02T08:00:00Z"));
}

#[test]
fn stars_and_people_who_are_not_there() {
    let d = Dir::new();
    let mut c = github::open(&d.at("github.db")).expect("open");
    let mut api = harbour();
    let repo = api.at["/repos/harbour/tides"].body.clone();
    api.has("/users/finch", who(3, "finch"));
    api.has(
        "/users/finch/starred?per_page=100",
        json!([{"starred_at": "2026-05-05T08:00:00Z", "repo": repo}]),
    );
    let mut go = |w: &str| {
        github::bring(&mut c, &api, &Which::of(w).expect("one"), None, &mut |_| {
            true
        })
    };
    let (came, end) = go("stars of finch");
    assert_eq!((came.repos, end), (1, None));
    assert_eq!(go("stars of finch").0.repos, 0);
    assert!(matches!(go("nobody").1, Some(Stop::Failed(t)) if t.contains("nobody")));
    assert!(matches!(go("harbour/gone").1, Some(Stop::Failed(t)) if t.contains("private")));
}
