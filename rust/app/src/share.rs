//! Share by label (ADR-172): the person says of a file that it's private, for people they choose, or for anyone, and a
//! package is made of only what its audience may have.
//!
//! The label is the file's own property `privacy` (ADR-066's metadata, seen and changed on its page like any other). A
//! file without one never goes in a package, and the label is read again when the package is made, not from what the
//! page last showed.
//!
//! A package is a zip on this computer: an `index.html` that opens in any browser, the files, and the words read in
//! them. Nothing is sent anywhere: the person takes the zip where they like. Pictures are written again and videos and
//! recordings copied without what's hidden in them (where and when they were taken, on what). Contact details, numbers
//! of cards and accounts, keys and passwords are covered in the words unless the person says not to.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use fusion_catalogue::Store;
use fusion_datasets::mask::{Names, PiiType};
use fusion_flow::MetaChange;
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_steps::finder::files as finder;
use pycompat::Py;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::added;
use crate::ask::{AskState, ok};
use crate::guard::fail;
use crate::original::Original;

pub const ROUTES: [&str; 6] = [
    "GET /api/share",
    "POST /api/share/label",
    "POST /api/share/look",
    "POST /api/share/packages",
    "GET /api/share/packages/{name}",
    "DELETE /api/share/packages/{name}",
];

/// The property the label is kept in.
pub const KEY: &str = "privacy";
/// The labels: the most private first.
const LEVELS: [(&str, &str); 3] = [
    ("private", "Private"),
    ("shareable", "People I choose"),
    ("public", "Anyone"),
];
/// Files one call labels, and one package holds.
const MOST: usize = 5000;

/// A label as it's compared: 0 for private, more for wider. None: it isn't one, so the file goes nowhere.
fn level(word: &str) -> Option<usize> {
    let w = word.trim().to_lowercase();
    LEVELS.iter().position(|(id, _)| *id == w)
}

fn home() -> PathBuf {
    fusion_reads::api::home(&added::api())
}

fn folder(home: &Path) -> PathBuf {
    home.join("shared")
}

/// A labelled file.
#[derive(Clone, Debug)]
struct Item {
    id: i64,
    media: Option<i64>,
    kind: String,
    name: String,
    title: String,
    level: usize,
}

impl Item {
    fn json(&self) -> Value {
        json!({"ref": self.media.map_or_else(|| format!("x{}", self.id), |m| format!("m{m}")),
               "kind": self.kind, "name": self.name, "title": self.title, "level": LEVELS[self.level].0})
    }
}

/// Every labelled file that's still there, newest first.
fn labelled(st: &Store) -> Result<Vec<Item>, String> {
    fusion_resources::schema::ensure(st).map_err(|e| e.message)?;
    let rows = db::all(
        st,
        "SELECT r.id, r.media_id, r.kind, COALESCE(NULLIF(r.name, ''), m.name) AS name, \
         COALESCE(NULLIF(r.title, ''), NULLIF(m.title, ''), NULLIF(r.name, ''), m.name) AS title, \
         json_extract(f.data, '$.privacy') AS level \
         FROM resource_facts f JOIN resources r ON r.id = f.resource_id LEFT JOIN media m ON m.id = r.media_id \
         WHERE f.source = 'user' AND f.producer = 'user' AND json_valid(f.data) \
         AND json_type(f.data, '$.privacy') = 'text' AND r.state = 'ok' \
         ORDER BY COALESCE(r.dated, r.first_seen) DESC, r.id DESC",
        &[],
    )
    .map_err(|e| e.message)?;
    let text = |r: &pycompat::Dict, k: &str| match db::at(r, k) {
        Py::Str(s) => s.to_string(),
        _ => String::new(),
    };
    Ok(rows
        .iter()
        .filter_map(|r| {
            Some(Item {
                id: db::i(db::at(r, "id"))?,
                media: db::i(db::at(r, "media_id")),
                kind: text(r, "kind"),
                name: text(r, "name"),
                title: text(r, "title"),
                level: level(&text(r, "level"))?,
            })
        })
        .collect())
}

/// What a package is made of.
#[derive(Clone, Debug, Deserialize)]
struct Wish {
    /// `shareable` or `public`.
    level: String,
    #[serde(default)]
    title: String,
    /// The files themselves.
    #[serde(default = "yes")]
    files: bool,
    /// The words read or heard in them.
    #[serde(default = "yes")]
    words: bool,
    /// Contact details and numbers covered in the words.
    #[serde(default = "yes")]
    cover: bool,
    /// The names of people in the archive covered too.
    #[serde(default)]
    names: bool,
    /// Files that would go in and that the person took out, by `ref`.
    #[serde(default)]
    without: Vec<String>,
}

fn yes() -> bool {
    true
}

fn chosen(st: &Store, w: &Wish) -> Result<Vec<Item>, String> {
    let least = level(&w.level)
        .filter(|n| *n > 0)
        .ok_or("Say who it's for: people you choose (shareable) or anyone (public).")?;
    let mut items = labelled(st)?;
    items.retain(|i| i.level >= least && !w.without.iter().any(|r| i.json()["ref"] == *r));
    if items.len() > MOST {
        return Err(format!("A package holds at most {MOST} files."));
    }
    Ok(items)
}

/// Who is in a file, as far as Fusion knows: heard, seen, tagged, or said to be what it's about.
fn people_in(
    st: &Store,
    tables: &HashSet<String>,
    items: &[Item],
) -> Result<BTreeMap<String, usize>, String> {
    let seen = finder::people_sql(tables);
    let heard = "SELECT r.id AS rid, s.voice_id AS vid FROM speakers s JOIN resources r ON r.media_id = s.media_id";
    let sql = format!(
        "SELECT DISTINCT p.rid AS rid, v.name AS name FROM ({heard}{}{seen}) p JOIN voices v ON v.id = p.vid \
         WHERE v.name IS NOT NULL AND v.name != ''",
        if seen.is_empty() { "" } else { " UNION " }
    );
    let wanted: HashSet<i64> = items.iter().map(|i| i.id).collect();
    let mut out = BTreeMap::new();
    for r in db::all(st, &sql, &[]).map_err(|e| e.message)? {
        if db::i(db::at(&r, "rid")).is_some_and(|id| wanted.contains(&id)) {
            *out.entry(db::at(&r, "name").to_str().to_string())
                .or_insert(0) += 1;
        }
    }
    Ok(out)
}

/// The names of everyone in the archive, for covering them in words.
fn all_names(st: &Store) -> Result<Names, String> {
    let mut names = Names::new();
    for r in db::all(
        st,
        "SELECT name FROM voices WHERE name IS NOT NULL AND name != ''",
        &[],
    )
    .map_err(|e| e.message)?
    {
        let name = db::at(&r, "name").to_str().to_string();
        names.add(&name, PiiType::Person, &name, "people");
        if let Some(first) = name.split_whitespace().next() {
            names.add(first, PiiType::Person, &name, "people");
        }
    }
    Ok(names)
}

/// What a kind of detail is called: one, and several.
fn called(kind: &PiiType) -> (&'static str, &'static str) {
    match kind {
        PiiType::Email => ("email address", "email addresses"),
        PiiType::Phone => ("phone number", "phone numbers"),
        PiiType::Card => ("card number", "card numbers"),
        PiiType::Iban => ("bank account", "bank accounts"),
        PiiType::Tfn | PiiType::Abn => ("tax number", "tax numbers"),
        PiiType::Secret => ("password or key", "passwords or keys"),
        PiiType::Address => ("street address", "street addresses"),
        PiiType::Person => ("name", "names"),
        _ => ("detail", "details"),
    }
}

/// The words with what was found covered, and how many of each kind there were.
pub(crate) fn covered(text: &str, names: &Names) -> (String, BTreeMap<&'static str, usize>) {
    let mut out = String::with_capacity(text.len());
    let mut counts = BTreeMap::new();
    let mut at = 0;
    for f in fusion_datasets::mask::find(text, names, &[]) {
        if f.is_carried() || f.start < at {
            continue;
        }
        let word = called(&f.kind).0;
        *counts.entry(word).or_insert(0) += 1;
        out.push_str(&text[at..f.start]);
        out.push_str(&format!("[{word}]"));
        at = f.end;
    }
    out.push_str(&text[at..]);
    (out, counts)
}

/// `2 phone numbers and 1 email address`.
pub(crate) fn counted(counts: &BTreeMap<&'static str, usize>) -> Vec<String> {
    counts
        .iter()
        .map(|(one, n)| {
            let many = [
                PiiType::Email,
                PiiType::Phone,
                PiiType::Card,
                PiiType::Iban,
                PiiType::Tfn,
                PiiType::Secret,
                PiiType::Address,
                PiiType::Person,
            ]
            .iter()
            .map(called)
            .find(|c| c.0 == *one)
            .map_or("details", |c| c.1);
            format!("{n} {}", if *n == 1 { one } else { many })
        })
        .collect()
}

/// The words written or said in a file: its transcript, or its own text and what was read off it. Not what a model
/// calls it (a picture's labels). The numbers the person keeps hidden are never in them (ADR-148).
fn words_in(app: &fusion_steps::App, i: &Item) -> Result<String, String> {
    let found =
        fusion_steps::llm::text_of_ids(app, i.media, Some(i.id)).map_err(|e| e.message.clone())?;
    let text = if found.transcript {
        found.text()
    } else {
        let st = app.api.store().map_err(|e| e.message)?;
        db::all(
            &st,
            "SELECT text FROM resource_text WHERE resource_id = ? AND kind IN ('page', 'body', 'subject', 'cell', 'ocr') \
             ORDER BY COALESCE(page, 0), COALESCE(t0, 0), id",
            &[Py::Int(i.id.into())],
        )
        .map_err(|e| e.message)?
        .iter()
        .map(|r| db::at(r, "text").to_str().to_string())
        .collect::<Vec<_>>()
        .join("\n")
    };
    Ok(fusion_config::screen::text(&text).unwrap_or(text))
}

/// Whether a kind's own file goes in: an email holds everyone's addresses, so only its words do.
fn has_file(kind: &str) -> bool {
    !matches!(kind, "email" | "mailbox")
}

/// What the person should know of a document's file, which goes in as it is.
fn as_it_is(kind: &str) -> bool {
    !matches!(kind, "image" | "video" | "audio" | "email" | "mailbox")
}

/// A name safe on every computer, from a title.
fn plain(title: &str) -> String {
    let mut out: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '(' | ')') {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(60)
        .collect();
    if out.trim().is_empty() {
        out = "file".into();
    }
    out.trim().to_string()
}

/// A file ready to share, written in `work`: its bytes without what's hidden in it. None: the file itself, as it is.
fn cleaned(path: &Path, kind: &str, work: &Path) -> Result<Option<PathBuf>, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match kind {
        // a drawing's or an animation's own bytes: neither says where it was made
        "image" if ext == "gif" => Ok(None),
        "image" => {
            let ff = fusion_reads::tools::find("ffmpeg", "");
            let img = fusion_images::decode::first(path, ff.as_deref().map(Path::new))
                .map_err(|e| e.to_string())?;
            let to = work.join("picture");
            let mime =
                fusion_images::decode::save_viewable(&img, &to).map_err(|e| e.to_string())?;
            let named = to.with_extension(if mime == "image/png" { "png" } else { "jpg" });
            std::fs::rename(&to, &named).map_err(|e| e.to_string())?;
            Ok(Some(named))
        }
        "video" | "audio" => {
            let ff = fusion_reads::tools::find("ffmpeg", "")
                .ok_or("ffmpeg isn't on this computer, so where and when it was recorded can't be taken out")?;
            let to = work.join(format!("sound-or-video.{ext}"));
            let mut args: Vec<String> = ["-y", "-v", "error", "-i"].map(String::from).to_vec();
            args.push(path.to_string_lossy().into_owned());
            if kind == "video" {
                args.extend(["-map", "0:V?"].map(String::from));
            }
            args.extend(
                [
                    "-map",
                    "0:a?",
                    "-c",
                    "copy",
                    "-map_metadata",
                    "-1",
                    "-map_metadata:s",
                    "-1",
                    "-map_chapters",
                    "-1",
                ]
                .map(String::from),
            );
            args.push(to.to_string_lossy().into_owned());
            fusion_steps::clips::run_ffmpeg(
                &ff,
                &args,
                &tokio_util::sync::CancellationToken::new(),
            )
            .map_err(|e| e.message.clone())?;
            Ok(Some(to))
        }
        _ => Ok(None),
    }
}

fn html(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            c => c.to_string(),
        })
        .collect()
}

/// A path in the package as an address in its page.
fn link(p: &str) -> String {
    p.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' => {
                char::from(b).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// One entry of the package's page.
struct Entry {
    title: String,
    kind: String,
    file: Option<String>,
    words: Option<String>,
}

fn page(title: &str, entries: &[Entry]) -> String {
    let mut out = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width, initial-scale=1\"><title>{0}</title><style>\
         :root{{color-scheme:light dark}}body{{font:16px/1.5 system-ui,sans-serif;max-width:46rem;margin:2rem auto;\
         padding:0 1rem}}article{{border-top:1px solid #8886;padding:1rem 0}}img,video{{max-width:100%;\
         border-radius:8px}}audio{{width:100%}}h2{{font-size:1.1rem;margin:0 0 .5rem}}</style></head>\
         <body><h1>{0}</h1>\n",
        html(title)
    );
    for e in entries {
        out.push_str(&format!("<article><h2>{}</h2>", html(&e.title)));
        if let Some(f) = &e.file {
            let at = link(f);
            out.push_str(&match e.kind.as_str() {
                "image" => format!(
                    "<img src=\"{at}\" alt=\"{}\" loading=\"lazy\">",
                    html(&e.title)
                ),
                "video" => format!("<video src=\"{at}\" controls preload=\"metadata\"></video>"),
                "audio" => format!("<audio src=\"{at}\" controls preload=\"none\"></audio>"),
                _ => format!("<p><a href=\"{at}\">Open the file</a></p>"),
            });
        }
        if let Some(w) = &e.words {
            out.push_str(&format!(
                "<p><a href=\"{}\">Read the words</a></p>",
                link(w)
            ));
        }
        out.push_str("</article>\n");
    }
    out.push_str("</body></html>\n");
    out
}

fn app() -> Result<(fusion_steps::App, Arc<Store>), String> {
    let api: Arc<Api> = added::api();
    let st = api.store().map_err(|e| e.message)?;
    Ok((fusion_steps::App::bare(api), st))
}

/// What a package would hold, and what's worth knowing before it leaves the computer.
fn look(w: &Wish) -> Result<Value, String> {
    let (app, st) = app()?;
    let items = chosen(&st, w)?;
    let tables = finder::tables(&st).map_err(|e| e.message)?;
    let people = people_in(&st, &tables, &items)?;
    let none = Names::new();
    let mut rows = Vec::new();
    for i in &items {
        let words = words_in(&app, i)?;
        let found = counted(&covered(&words, &none).1);
        let mut row = i.json();
        row["file"] = json!(
            w.files && has_file(&i.kind) && fusion_steps::pictures::is_here(&app.api, &st, i.id)
        );
        row["words"] = json!(w.words && !words.trim().is_empty());
        row["found"] = json!(found);
        // the words can be covered; a document's own file can't
        row["shows"] = json!(!found.is_empty() && row["file"] == true && as_it_is(&i.kind));
        rows.push(row);
    }
    Ok(json!({"items": rows,
              "people": people.iter().map(|(n, c)| json!({"name": n, "files": c})).collect::<Vec<_>>()}))
}

/// Where a new package of this name goes: its `.part` is made already, so two at once never write the same file.
pub(crate) fn place(title: &str) -> Result<PathBuf, String> {
    let dir = folder(&home());
    std::fs::create_dir_all(&dir).map_err(|e| format!("Fusion's folder can't be written: {e}"))?;
    let mut n = 1;
    loop {
        let end = if n == 1 {
            String::new()
        } else {
            format!(" {n}")
        };
        let p = dir.join(format!("{}{end}.zip", plain(title)));
        // made by whoever gets there first, so two at once never write the same file
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(p.with_extension("part"))
        {
            Ok(_) if !p.exists() => return Ok(p),
            Ok(_) => {
                let _ = std::fs::remove_file(p.with_extension("part"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("Fusion's folder can't be written: {e}")),
        }
        n += 1;
    }
}

/// The package made: `{name, size, files, left_out}`.
fn make(w: &Wish) -> Result<Value, String> {
    if !w.files && !w.words {
        return Err("Pick the files, their words, or both.".into());
    }
    let (app, st) = app()?;
    let items = chosen(&st, w)?;
    if items.is_empty() {
        return Err("No file has that label yet. Label some first.".into());
    }
    let title = match w.title.trim() {
        "" => "Shared with you".to_string(),
        t => t.chars().take(120).collect(),
    };
    let to = place(&title)?;
    let part = to.with_extension("part");
    let work = to.with_extension("work");
    let made = std::fs::create_dir_all(&work)
        .map_err(|e| e.to_string())
        .and_then(|()| written(&app, &st, w, &title, &items, &part, &work));
    let _ = std::fs::remove_dir_all(&work);
    let done = made.and_then(|r| {
        // (written as it is, since a zip's writer goes back in it, and locked before it has its name)
        fusion_crypt::door::keep(&part)
            .and_then(|()| std::fs::rename(&part, &to))
            .map(|()| r)
            .map_err(|e| format!("The package couldn't be kept: {e}"))
    });
    let (count, left_out) = match done {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    let size = fusion_crypt::door::open(&to)
        .and_then(|f| f.len())
        .unwrap_or(0);
    let name = to
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(json!({"name": name, "size": size, "files": count, "left_out": left_out}))
}

fn written(
    app: &fusion_steps::App,
    st: &Arc<Store>,
    w: &Wish,
    title: &str,
    items: &[Item],
    part: &Path,
    work: &Path,
) -> Result<(usize, Vec<Value>), String> {
    let io = |e: std::io::Error| format!("The package couldn't be written: {e}");
    let zipped = |e: zip::result::ZipError| format!("The package couldn't be written: {e}");
    let names = if w.names {
        all_names(st)?
    } else {
        Names::new()
    };
    let mut z = zip::ZipWriter::new(std::fs::File::create(part).map_err(io)?);
    let packed = zip::write::SimpleFileOptions::default().large_file(true);
    // pictures, sound and video are packed already
    let stored = packed.compression_method(zip::CompressionMethod::Stored);
    let mut entries = Vec::new();
    let mut left_out = Vec::new();
    let digits = items.len().to_string().len().max(2);
    for (n, i) in items.iter().enumerate() {
        // a name in a title is covered with the rest
        let shown = if w.names {
            covered(&i.title, &names).0
        } else {
            i.title.clone()
        };
        let stem = format!("{:0digits$} {}", n + 1, plain(&shown));
        let mut e = Entry {
            title: shown,
            kind: i.kind.clone(),
            file: None,
            words: None,
        };
        let mut why = None;
        if w.files && has_file(&i.kind) {
            match fusion_steps::pictures::file_of(&app.api, st, i.id) {
                None => why = Some("its file isn't on this computer now".to_string()),
                Some(own) => match cleaned(own.path(), &i.kind, work) {
                    Err(m) => why = Some(m),
                    Ok(clean) => {
                        let from = clean.as_deref().unwrap_or(own.path());
                        let ext = from
                            .extension()
                            .map(|x| x.to_string_lossy().to_lowercase())
                            .filter(|x| x.chars().all(|c| c.is_ascii_alphanumeric()));
                        let at = match ext {
                            Some(x) => format!("files/{stem}.{x}"),
                            None => format!("files/{stem}"),
                        };
                        let mut f = std::fs::File::open(from).map_err(io)?;
                        z.start_file(at.as_str(), if clean.is_some() { stored } else { packed })
                            .map_err(zipped)?;
                        std::io::copy(&mut f, &mut z).map_err(io)?;
                        if let Some(c) = &clean {
                            let _ = std::fs::remove_file(c);
                        }
                        e.file = Some(at);
                    }
                },
            }
        }
        if w.words {
            let text = words_in(app, i)?;
            if !text.trim().is_empty() {
                let text = if w.cover || w.names {
                    let mut t = text;
                    if w.cover {
                        t = covered(&t, &names).0;
                    } else {
                        t = only_names(&t, &names);
                    }
                    t
                } else {
                    text
                };
                let at = format!("words/{stem}.txt");
                z.start_file(at.as_str(), packed).map_err(zipped)?;
                z.write_all(text.as_bytes()).map_err(io)?;
                e.words = Some(at);
            }
        }
        if e.file.is_none() && e.words.is_none() {
            let mut row = i.json();
            row["why"] = json!(why.unwrap_or_else(|| "there's nothing in it to share".into()));
            left_out.push(row);
        } else {
            if let Some(why) = why {
                let mut row = i.json();
                row["why"] = json!(format!("only its words went in: {why}"));
                left_out.push(row);
            }
            entries.push(e);
        }
    }
    if entries.is_empty() {
        return Err("Nothing could go in: none of these files is on this computer now.".into());
    }
    z.start_file("index.html", packed).map_err(zipped)?;
    z.write_all(page(title, &entries).as_bytes()).map_err(io)?;
    z.finish().map_err(zipped)?.sync_all().map_err(io)?;
    Ok((entries.len(), left_out))
}

/// The words with only people's names covered.
fn only_names(text: &str, names: &Names) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for f in fusion_datasets::mask::find(text, names, &[]) {
        if f.kind != PiiType::Person || f.is_carried() || f.start < at {
            continue;
        }
        out.push_str(&text[at..f.start]);
        out.push_str("[name]");
        at = f.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The packages made, newest first.
fn packages(home: &Path) -> Vec<Value> {
    let mut all: Vec<(f64, Value)> = std::fs::read_dir(folder(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "zip"))
        .filter_map(|e| {
            let m = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
            let at = m
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs_f64();
            Some((
                at,
                json!({"name": e.file_name().to_string_lossy(), "made": at,
                       "size": fusion_crypt::door::open(&e.path()).and_then(|f| f.len()).unwrap_or(m.len()),
                       "locked": fusion_crypt::door::looks_locked(&e.path()),
                       "path": e.path().to_string_lossy()}),
            ))
        })
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    all.into_iter().map(|(_, v)| v).collect()
}

/// A package by its name: one of those listed, so a name can't reach outside the folder.
fn package(name: &str) -> Result<PathBuf, String> {
    let home = home();
    packages(&home)
        .iter()
        .find(|p| p["name"] == name)
        .map(|_| folder(&home).join(name))
        .ok_or_else(|| "That package isn't here any more.".into())
}

/// Files labelled, or their label taken off: which changed.
fn label(body: &Value) -> Result<Value, String> {
    let word = body["level"].as_str().unwrap_or_default().trim();
    let mut change = MetaChange::default();
    if word.is_empty() || word == "none" {
        change.remove.push(KEY.into());
    } else {
        let n = level(word).ok_or("The labels are private, shareable and public.")?;
        change.set.insert(KEY.into(), json!(LEVELS[n].0));
    }
    let files: Vec<&str> = body["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if files.is_empty() || files.len() > MOST {
        return Err(format!("Pick between 1 and {MOST} files."));
    }
    let api = added::api();
    let st = api.store().map_err(|e| e.message)?;
    let (mut done, mut gone) = (Vec::new(), Vec::new());
    for f in files {
        match fusion_steps::metadata::resource_of(&st, f) {
            Ok(rid) => {
                fusion_steps::metadata::change_by_user(&api, &st, rid, &change)
                    .map_err(|e| e.message)?;
                done.push(f);
            }
            Err(e) if e.kind == "KeyError" => gone.push(f),
            Err(e) => return Err(e.message),
        }
    }
    Ok(json!({"changed": done, "gone": gone}))
}

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/share", get(shown))
        .route("/api/share/label", post(label_files))
        .route("/api/share/look", post(look_first))
        .route("/api/share/packages", post(make_one))
        .route(
            "/api/share/packages/{name}",
            get(open).merge(delete(remove)),
        )
        .with_state(state)
}

/// Work with the catalogue and the disk, off the server's own threads.
async fn aside(f: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// `GET /api/share`: `{levels, files, packages}`.
async fn shown(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(|| {
        let api = added::api();
        let st = api.store().map_err(|e| e.message)?;
        let files: Vec<Value> = labelled(&st)?.iter().map(Item::json).collect();
        let levels: Vec<Value> = LEVELS
            .iter()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect();
        Ok(json!({"levels": levels, "files": files, "packages": packages(&home())}))
    })
    .await
}

/// `POST /api/share/label` `{files: ["x12", "m5"], level}`: `none` takes the label off.
async fn label_files(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || label(&body)).await
}

/// `POST /api/share/look`: what a package would hold.
async fn look_first(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(w): axum::Json<Wish>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || look(&w)).await
}

/// `POST /api/share/packages`: the package made.
async fn make_one(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(w): axum::Json<Wish>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || make(&w)).await
}

/// `GET /api/share/packages/{name}`: the zip.
async fn open(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(name): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let path = match package(&name) {
        Ok(p) => p,
        Err(e) => return fail(StatusCode::NOT_FOUND, &e),
    };
    // (one here may be locked: whoever it's saved for gets its contents)
    let opened = tokio::task::spawn_blocking(move || {
        let f = fusion_crypt::door::open(&path)?;
        let size = f.len()?;
        Ok::<_, std::io::Error>((f, size))
    })
    .await
    .map_err(std::io::Error::other)
    .flatten();
    let (file, size) = match opened {
        Ok(f) => f,
        Err(e) => {
            return fail(
                StatusCode::NOT_FOUND,
                &format!("The package can't be opened: {e}"),
            );
        }
    };
    let body = futures_util::stream::try_unfold(file, |mut f| async move {
        tokio::task::spawn_blocking(move || {
            let mut b = vec![0u8; 256 * 1024];
            let n = f.read(&mut b)?;
            b.truncate(n);
            Ok::<_, std::io::Error>((n > 0).then(|| (axum::body::Bytes::from(b), f)))
        })
        .await
        .map_err(std::io::Error::other)?
    });
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CONTENT_DISPOSITION, "attachment".to_string()),
        ],
        Body::from_stream(body),
    )
        .into_response()
}

/// `DELETE /api/share/packages/{name}`: the zip removed. The files in the library aren't touched.
async fn remove(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(name): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        std::fs::remove_file(package(&name)?)
            .map_err(|e| format!("It couldn't be removed: {e}"))?;
        Ok(json!({"ok": true}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_three_labels_count() {
        assert_eq!(level("Private"), Some(0));
        assert_eq!(level(" public "), Some(2));
        assert_eq!(level("mine"), None);
        assert_eq!(level(""), None);
    }

    #[test]
    fn details_are_covered_and_counted() {
        let mut names = Names::new();
        names.add("Ana Costa", PiiType::Person, "a", "people");
        let (t, n) = covered(
            "Ana Costa: write to ana@example.com or ana2@example.com.",
            &names,
        );
        assert_eq!(t, "[name]: write to [email address] or [email address].");
        assert_eq!(counted(&n), vec!["2 email addresses", "1 name"]);
        assert_eq!(
            only_names("Ana Costa: ana@example.com", &names),
            "[name]: ana@example.com"
        );
    }

    #[test]
    fn names_and_the_page_are_safe() {
        assert_eq!(plain("../a: b?/c"), "a b c");
        assert_eq!(plain("///"), "file");
        let p = page(
            "<b>",
            &[Entry {
                title: "a \"b\"".into(),
                kind: "image".into(),
                file: Some("files/01 a.jpg".into()),
                words: None,
            }],
        );
        assert!(p.contains("&lt;b&gt;"), "{p}");
        assert!(
            p.contains("src=\"files/01%20a.jpg\" alt=\"a &quot;b&quot;\""),
            "{p}"
        );
    }
}
