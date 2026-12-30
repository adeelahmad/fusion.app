//! A note's file: made, written again from its page a moment after the writing stops, read when another program changed
//! it, renamed with the note, and put in the trash and back.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use fusion_catalogue::{Store, clock};
use fusion_config::{PyError, Result};
use fusion_files::roots::Roots;
use fusion_files::trash;
use fusion_notes::{md, when};
use fusion_reads::db::{self, at, i};
use fusion_reads::py::{int, s};
use fusion_resources::model::{self, Kind, NewResource, Origin, Source, py_of_json};
use pycompat::Py;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::save::{self, num, text_of};
use crate::tree::{self, Note, UNTITLED};
use crate::ydoc;

/// Who says what a note is called.
const PRODUCER: &str = "notes.page@1";
/// Where notes are, under `<home>/added` (as the import's).
const NOTES: &str = "Notes";
const OWN: &str = "My notes";
/// Where a note's pictures and files go, beside it.
const FILES: &str = "Attachments";
/// The largest file read as a note.
const LONG: u64 = 8 * 1024 * 1024;
/// A page is written to its file once nobody has written in it for this long, or at least this often.
const QUIET: f64 = 20.0;
const OFTEN: f64 = 300.0;

fn cannot(what: &str, e: &std::io::Error) -> PyError {
    db::value_error(format!("{what}: {e}"))
}

/// The folder all notes are in, the way the catalogue writes it.
pub fn root(home: &Path) -> PathBuf {
    let p = home.join("added").join(NOTES);
    fusion_config::homeplace::real(&p).unwrap_or(p)
}

fn own(home: &Path) -> Result<PathBuf> {
    let p = home.join("added").join(NOTES).join(OWN);
    std::fs::create_dir_all(&p).map_err(|e| cannot("The folder for notes can't be made", &e))?;
    Ok(fusion_config::homeplace::real(&p).unwrap_or(p))
}

/// A title as a file's name, without its ending: nothing any system refuses, not hidden, not too long.
pub fn safe(title: &str) -> String {
    let t: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*/\\".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for c in t.trim_start_matches('.').chars() {
        if out.len() + c.len_utf8() > 150 {
            break;
        }
        out.push(c);
    }
    let out = out.trim_end_matches(['.', ' ']).to_string();
    let stem = out.split('.').next().unwrap_or_default().to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    match out.as_str() {
        "" => UNTITLED.into(),
        _ if device => format!("{out} note"),
        _ => out,
    }
}

/// A name nobody has in this folder: `Trip.md`, `Trip (2).md`. `mine`: the note's own file now, which it may keep.
fn free(dir: &Path, stem: &str, ext: &str, mine: Option<&Path>) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 {
            format!("{stem}{ext}")
        } else {
            format!("{stem} ({n}){ext}")
        };
        let p = dir.join(name);
        // (on a Mac `trip.md` and `Trip.md` are one file: a change of capitals keeps the name it can have)
        let same = mine.is_some_and(|m| {
            m.to_string_lossy().to_lowercase() == p.to_string_lossy().to_lowercase()
        });
        if same || std::fs::symlink_metadata(&p).is_err() {
            return p;
        }
        n += 1;
    }
}

fn write(to: &Path, bytes: &[u8]) -> Result<()> {
    let dir = to.parent().unwrap_or(Path::new("."));
    let part = dir.join(format!(".{}.part", save::new_id()));
    let done = (|| {
        let mut f = std::fs::File::create(&part)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&part, to)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map_err(|e| cannot("The note's file can't be written", &e))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

fn stamp(p: &Path) -> String {
    std::fs::metadata(p)
        .map(|m| {
            let t = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}:{t}", m.len())
        })
        .unwrap_or_default()
}

fn text(p: &Path) -> Result<Vec<u8>> {
    let size = std::fs::metadata(p)
        .map_err(|e| cannot("The note's file can't be read", &e))?
        .len();
    if size > LONG {
        return Err(db::value_error(
            "This note's file is too big to edit here (over 8 MB). Open it from your files instead.",
        ));
    }
    std::fs::read(p).map_err(|e| cannot("The note's file can't be read", &e))
}

// ------------------------------------------------------------------------------------------------ the file's own words

fn yaml(t: &str) -> String {
    if t.contains('"') && !t.contains('\'') {
        format!("'{t}'")
    } else {
        format!(
            "\"{}\"",
            t.replace('"', "\u{201d}").replace('\\', "\u{2216}")
        )
    }
}

/// The lines between the `---`s at a file's head, and what's after them.
fn split(t: &str) -> (Vec<&str>, &str) {
    let t = t.trim_start_matches('\u{feff}');
    let Some(rest) = t
        .strip_prefix("---\n")
        .or_else(|| t.strip_prefix("---\r\n"))
    else {
        return (Vec::new(), t);
    };
    let mut at = 0;
    for l in rest.split_inclusive('\n') {
        if matches!(l.trim_end(), "---" | "...") {
            return (rest[..at].lines().collect(), &rest[at + l.len()..]);
        }
        at += l.len();
    }
    (Vec::new(), t)
}

/// A note's file: what was in its head stays there, but for its title and dates.
fn compose(head: &[&str], title: &str, created: Option<f64>, body: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut t = format!("---\ntitle: {}\n", yaml(&title));
    let has = |k: &str| head.iter().any(|l| l.starts_with(k));
    if !has("created:")
        && let Some(c) = created
    {
        t.push_str(&format!("created: {}\n", when::iso(c as i64)));
    }
    for l in head
        .iter()
        .filter(|l| !l.starts_with("title:") && !l.starts_with("updated:"))
    {
        t.push_str(l);
        t.push('\n');
    }
    t.push_str(&format!(
        "updated: {}\n---\n\n",
        when::iso(clock::time() as i64)
    ));
    if title != UNTITLED {
        t.push_str(&format!("# {}\n\n", md::escape(&title)));
    }
    t.push_str(body.trim_start_matches('\n'));
    t
}

/// The body to edit: without the head, the title said again on top, and the import's list of columns under it (they
/// show as properties). A column that links somewhere stays.
fn body_of(t: &str, title: &str) -> String {
    let (head, body) = split(t);
    let mut body = body.trim_start();
    if let Some(l) = body.lines().next().and_then(|l| l.strip_prefix("# "))
        && (l.trim() == title || l.trim() == md::escape(title))
    {
        body = body[body.find('\n').map_or(body.len(), |n| n + 1)..].trim_start();
    }
    if !head.iter().any(|l| l.starts_with("fields:")) {
        return body.to_string();
    }
    let mut keep = String::new();
    let mut rest = body;
    while let Some(l) = rest.split_inclusive('\n').next() {
        let known = l.strip_prefix("- **").and_then(|x| x.split_once(":** "));
        let Some((k, _)) = known else { break };
        let k = s(k.replace('\\', ""));
        let quoted = pycompat::to_json(&k).to_string();
        if !head
            .iter()
            .any(|h| h.trim_start().starts_with(&format!("{quoted}:")))
            || l.contains("](")
        {
            keep.push_str(l);
        }
        rest = &rest[l.len()..];
    }
    let rest = rest.trim_start_matches(['\r', '\n']);
    format!("{keep}{}{rest}", if keep.is_empty() { "" } else { "\n" })
}

// ------------------------------------------------------------------------------------------------ links

/// The file something in a page is: `x12` out of `/notes/x12#ref=x12` or a whole address of this Fusion.
pub fn ref_of(href: &str) -> Option<String> {
    let (path, hash) = href.split_once('#').unwrap_or((href, ""));
    let good = |r: &str| {
        let mut c = r.chars();
        c.next().is_some_and(|k| "mcvexhd".contains(k))
            && c.as_str().parse::<i64>().is_ok_and(|n| n > 0)
    };
    if let Some(r) = hash.strip_prefix("ref=").filter(|r| good(r)) {
        return Some(r.to_string());
    }
    let path = path.split('?').next().unwrap_or(path);
    for (before, kind) in [
        ("/notes/", ""),
        ("/resource/", ""),
        ("/file/", "m"),
        ("/collections/", "c"),
    ] {
        if let Some(n) = path.strip_prefix(before) {
            let r = format!("{kind}{n}");
            return good(&r).then_some(r);
        }
    }
    None
}

/// An address of this Fusion without its beginning, which is another one on every device.
fn short(href: &str) -> String {
    if href.contains("#ref=")
        && let Some((scheme, rest)) = href.split_once("://")
        && scheme.starts_with("http")
        && let Some(n) = rest.find('/')
    {
        return rest[n..].to_string();
    }
    href.to_string()
}

fn relative(dir: &Path, to: &Path) -> Option<String> {
    let parts = |p: &Path| {
        p.components()
            .filter_map(|c| match c {
                Component::Normal(x) => Some(x.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (a, b) = (parts(dir), parts(to));
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = vec!["..".to_string(); a.len() - same];
    out.extend_from_slice(&b[same..]);
    (!out.is_empty()).then(|| out.join("/"))
}

/// Links as a note's file has them: to another note or a file beside it by its place, to anything else of Fusion's by
/// its address there.
struct Beside<'a> {
    st: &'a Store,
    /// The folder everything reachable is under.
    root: PathBuf,
    dir: PathBuf,
    /// Attachments go here, and are written when `keep`.
    files: PathBuf,
    /// Where notes going out together went, instead of where they are.
    went: Option<Went<'a>>,
    out: Vec<(PathBuf, Vec<u8>)>,
}

impl Beside<'_> {
    fn place(&self, r: &str) -> Option<(String, String)> {
        if let Some(went) = self.went {
            let (p, picture) = went(r)?;
            let kind = if picture { "image" } else { "" };
            return Some((relative(&self.dir, &p)?, kind.into()));
        }
        let id: i64 = r.strip_prefix('x')?.parse().ok()?;
        let row = db::one(
            self.st,
            "SELECT path, kind FROM resources WHERE id = ? AND state = 'ok'",
            &[int(id)],
        )
        .ok()??;
        let path = PathBuf::from(text_of(&row, "path"));
        path.strip_prefix(&self.root).ok()?;
        Some((relative(&self.dir, &path)?, text_of(&row, "kind")))
    }
}

impl ydoc::Places for Beside<'_> {
    fn link(&mut self, href: &str) -> String {
        match ref_of(href).and_then(|r| self.place(&r)) {
            Some((p, _)) => md::encode(&p),
            None => md::dest(&short(href)),
        }
    }

    fn shown(&mut self, href: &str, title: &str) -> Option<String> {
        let (p, kind) = ref_of(href).and_then(|r| self.place(&r))?;
        let bang = if kind == "image" { "!" } else { "" };
        Some(format!("{bang}[{}]({})", md::escape(title), md::encode(&p)))
    }

    fn blob(&mut self, key: &str, name: &str) -> Option<String> {
        let b = fusion_reads::pages::get_blob(self.st, key).ok()??;
        let Py::Bytes(data) = at(&b, "data") else {
            return None;
        };
        let mime = text_of(&b, "mime");
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_lowercase())
            .filter(|e| (1..=8).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .or_else(|| {
                let e = mime.split(['/', ';']).nth(1)?;
                let e = match e {
                    "jpeg" => "jpg",
                    "svg+xml" => "svg",
                    "plain" => "txt",
                    e => e,
                };
                e.chars()
                    .all(|c| c.is_ascii_alphanumeric())
                    .then(|| e.to_string())
            })
            .unwrap_or_else(|| "bin".into());
        let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
        let stem = if stem.trim().is_empty() {
            "Picture".into()
        } else {
            safe(stem)
        };
        let to = self.files.join(format!("{stem} {}.{ext}", &sha(data)[..8]));
        if !self.out.iter().any(|(p, _)| *p == to) {
            self.out.push((to.clone(), data.clone()));
        }
        relative(&self.dir, &to).map(|p| md::encode(&p))
    }
}

/// What a link from a note in `dir` to something beside it is in Fusion (`m3`, `x12`), and whether that's a note.
fn beside(st: &Store, root: &Path, dir: &Path, link: &str) -> Option<(String, bool)> {
    if link.contains("://") || link.starts_with(['/', '#']) || link.starts_with("mailto:") {
        return None;
    }
    let p = link.split_once('#').map_or(link, |(p, _)| p);
    let mut to = dir.to_path_buf();
    for c in Path::new(&md::decode(p)).components() {
        match c {
            Component::Normal(x) => to.push(x),
            Component::ParentDir => {
                to.pop();
            }
            _ => {}
        }
    }
    to.strip_prefix(root).ok()?;
    let find = |sql: &str| {
        db::one(st, sql, &[s(to.to_string_lossy().into_owned())])
            .ok()
            .flatten()
            .and_then(|r| i(at(&r, "id")))
    };
    if let Some(m) = find("SELECT id FROM media WHERE path = ?") {
        return Some((format!("m{m}"), false));
    }
    let x = format!("x{}", find("SELECT id FROM resources WHERE path = ?")?);
    let note = tree::find(st, &x).ok().flatten().is_some();
    Some((x, note))
}

/// The note's words for the editor: links to files beside it become links to them in Fusion.
fn for_editor(st: &Store, home: &Path, path: &Path, body: &str) -> String {
    let root = root(home);
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    md::markdown(body, &mut |link, _| {
        let (r, note) = beside(st, &root, &dir, link)?;
        Some(match r.strip_prefix('m') {
            Some(m) => format!("/file/{m}#ref={r}"),
            None if note => format!("/notes/{r}#ref={r}"),
            None => format!("/resource/{r}#ref={r}"),
        })
    })
}

// ------------------------------------------------------------------------------------------------ making

pub struct New<'a> {
    pub title: &'a str,
    /// Markdown.
    pub text: &'a str,
    pub parent: Option<i64>,
    pub icon: &'a str,
    pub day: Option<&'a str>,
}

/// A new note, with its file.
pub fn create(st: &Arc<Store>, home: &Path, n: &New) -> Result<Note> {
    let title = n.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = title.chars().take(300).collect();
    let shown = if title.is_empty() { UNTITLED } else { &title };
    tree::ensure(st)?;
    let dir = own(home)?;
    let path = free(&dir, &safe(shown), ".md", None);
    let now = clock::time();
    let file = compose(&[], shown, Some(now), n.text);
    write(&path, file.as_bytes())?;
    let mut r = NewResource::new(Kind::Document, Origin::Imported);
    r.path = Some(path.to_string_lossy().into_owned());
    r.name = path.file_name().map(|x| x.to_string_lossy().into_owned());
    r.ext = Some("md".into());
    r.mime = Some("text/markdown".into());
    // (its size and date are left out: the folder's watcher takes it for new, and its workflows run)
    let id = match model::add(st, &r) {
        Ok((id, _)) => id,
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
    };
    tell(st, id, shown, Some(now))?;
    let row = tree::place(st, id, None, n.parent, n.icon, n.day)?;
    tree::by_id(st, row)?.ok_or_else(|| db::lookup_error("The note wasn't made. Try again."))
}

/// What a note is called, and when it was begun, as facts of its file.
pub fn tell(st: &Store, id: i64, title: &str, created: Option<f64>) -> Result<()> {
    let mut f = json!({"title": title});
    if let Some(c) = created {
        f["dated"] = json!(c);
    }
    model::write_facts(st, id, Source::User, PRODUCER, &py_of_json(&f), None)
}

/// Its page: what the editor opens. `None` when its page is what's kept already; else the words to begin from and the
/// file they're of (`sha`). A file another program has changed since takes the page's place, which is kept as a version.
pub fn to_open(st: &Arc<Store>, home: &Path, n: &Note) -> Result<Option<(String, String)>> {
    let Some(id) = n.resource else {
        return Ok(None);
    };
    let path = Path::new(&n.path);
    if !n.sha.is_empty() {
        let is = stamp(path);
        // (gone or away for now: the page has the words)
        if is.is_empty() || is == n.stamp {
            return Ok(None);
        }
        let b = text(path)?;
        if sha(&b) == n.sha {
            tree::set(st, n.id, "stamp", s(is))?;
            return Ok(None);
        }
        let target = format!("x{id}");
        let page = save::now(st, &target)?;
        if page
            .as_ref()
            .is_some_and(|p| n.written.is_none_or(|w| p.updated > w))
        {
            // both changed: the page goes on, and what the other program wrote becomes a note file of its own
            write_out(st, home, n)?;
            return Ok(None);
        }
        if let Some(p) = page {
            save::keep(st, &target, &p, true)?;
            let words = String::from_utf8_lossy(&b);
            let (_, body) = split(&words);
            save::become_(st, &target, &[], "", body)?;
        }
        tree::set(st, n.id, "sha", Py::None)?;
    }
    let b = text(path)?;
    let words = String::from_utf8_lossy(&b);
    Ok(Some((
        for_editor(st, home, path, &body_of(&words, &n.title)),
        sha(&b),
    )))
}

/// The page holds the file's words now (the editor said which file it began from).
pub fn taken(st: &Store, n: &Note, of: &str) -> Result<()> {
    if !n.sha.is_empty() || of.len() != 64 {
        return Ok(());
    }
    // (the page is newer than its file from here on: `written` stays empty until the file is written)
    db::exec(
        st,
        "UPDATE note_tree SET sha = ?, stamp = '', written = NULL WHERE id = ?",
        &[s(of), int(n.id)],
    )?;
    db::commit(st)
}

/// Every note whose page is newer than its file, written; `now`: without waiting for the writing to stop.
pub fn write_all(st: &Arc<Store>, home: &Path, at_once: bool) -> Result<Vec<String>> {
    if !tree::present(st)? {
        return Ok(Vec::new());
    }
    let now = clock::time();
    let mut out = Vec::new();
    for r in db::all(
        st,
        "SELECT n.id, n.written, p.updated FROM note_tree n JOIN pages p ON p.target = 'x' || n.resource_id \
         WHERE n.sha IS NOT NULL AND n.trashed IS NULL AND p.state IS NOT NULL AND p.updated > COALESCE(n.written, 0)",
        &[],
    )? {
        let (updated, written) = (num(&r, "updated").unwrap_or(0.0), num(&r, "written"));
        let ready = at_once || now - updated > QUIET || written.is_some_and(|w| now - w > OFTEN);
        if !ready {
            continue;
        }
        let Some(n) = i(at(&r, "id"))
            .map(|id| tree::by_id(st, id))
            .transpose()?
            .flatten()
        else {
            continue;
        };
        match write_out(st, home, &n) {
            Ok(()) => out.push(n.name()),
            // (one that can't be written doesn't hold up the others; it's tried again)
            Err(e) => eprintln!(
                "fusion: the note {:?} isn't in its file yet: {}",
                n.title, e.message
            ),
        }
    }
    Ok(out)
}

/// A note's page as Markdown, with what was added to it from outside its editor.
fn words(p: &save::Now, places: &mut dyn ydoc::Places) -> Result<String> {
    let mut body = ydoc::markdown(&p.state, places)?;
    for more in p.text.split('\u{1e}').skip(1) {
        body.push_str(&format!("\n{}\n", md::escape(more)));
    }
    Ok(body)
}

pub fn write_out(st: &Arc<Store>, home: &Path, n: &Note) -> Result<()> {
    let Some(id) = n.resource else {
        return Ok(());
    };
    let Some(p) = save::now(st, &format!("x{id}"))? else {
        return Ok(());
    };
    let old = PathBuf::from(&n.path);
    let dir = old.parent().map(Path::to_path_buf).unwrap_or_default();
    std::fs::create_dir_all(&dir).map_err(|e| cannot("The folder for notes can't be made", &e))?;
    let had = if old.exists() {
        text(&old)?
    } else {
        Vec::new()
    };
    if !had.is_empty() && sha(&had) != n.sha {
        // both were changed: what the other program wrote is a file of its own
        let stem = old.file_stem().unwrap_or_default().to_string_lossy();
        write(
            &free(
                &dir,
                &format!("{stem} (changed outside Fusion)"),
                ".md",
                None,
            ),
            &had,
        )?;
    }
    // a note brought from another app keeps its file's name, by which the next import knows it
    let new = if n.app().is_empty() {
        free(&dir, &safe(&n.title), ".md", Some(&old))
    } else {
        old.clone()
    };
    let root = root(home);
    let files = old
        .strip_prefix(&root)
        .ok()
        .and_then(|r| r.components().next())
        .map_or(dir.clone(), |app| root.join(app))
        .join(FILES);
    let mut places = Beside {
        st,
        root,
        dir,
        files,
        went: None,
        out: Vec::new(),
    };
    let body = words(&p, &mut places)?;
    for (to, data) in &places.out {
        if !to.exists() {
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d)
                    .map_err(|e| cannot("The folder for a note's files can't be made", &e))?;
            }
            write(to, data)?;
        }
    }
    let had = String::from_utf8_lossy(&had);
    let (head, _) = split(&had);
    let file = compose(&head, &n.title, n.created, &body);
    write(&new, file.as_bytes())?;
    // the catalogue knows the new name before the old file goes, so its watcher finds one note and not two
    db::exec(
        st,
        "UPDATE resources SET path = ?, name = ? WHERE id = ?",
        &[
            s(new.to_string_lossy().into_owned()),
            s(new
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()),
            int(id),
        ],
    )?;
    db::exec(
        st,
        "UPDATE note_tree SET sha = ?, stamp = ?, written = ? WHERE id = ?",
        &[
            s(sha(file.as_bytes())),
            s(stamp(&new)),
            Py::Float(p.updated),
            int(n.id),
        ],
    )?;
    db::commit(st)?;
    if new != old && std::fs::metadata(&old).is_ok() && !same_file(&new, &old) {
        let _ = std::fs::remove_file(&old);
    }
    Ok(())
}

/// Whether two names are one file (`trip.md` and `Trip.md` on a Mac).
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The note as Markdown now: its page's words, or its file's.
pub fn markdown(st: &Store, home: &Path, n: &Note) -> Result<String> {
    struct Fusion;
    impl ydoc::Places for Fusion {
        fn link(&mut self, href: &str) -> String {
            md::dest(&short(href))
        }
        fn shown(&mut self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn blob(&mut self, key: &str, _: &str) -> Option<String> {
            Some(format!("/api/page-blobs/{}", db::quote(key)))
        }
    }
    let Some(id) = n.resource else {
        return Ok(String::new());
    };
    match save::now(st, &format!("x{id}"))? {
        Some(p) if !n.sha.is_empty() => words(&p, &mut Fusion),
        p => {
            let path = Path::new(&n.path);
            let b = text(path)?;
            let mut t = for_editor(
                st,
                home,
                path,
                &body_of(&String::from_utf8_lossy(&b), &n.title),
            );
            for more in p.iter().flat_map(|p| p.text.split('\u{1e}').skip(1)) {
                t.push_str(&format!("\n{more}\n"));
            }
            Ok(t)
        }
    }
}

// ------------------------------------------------------------------------------------------------ out of Fusion

/// Where notes leaving together go, by their file's number: `Trip.md`, and what's under it in `Trip/`. `all`: a parent
/// before what's under it.
pub fn go_to(all: &[Note]) -> HashMap<i64, PathBuf> {
    let mut dirs: HashMap<i64, PathBuf> = HashMap::new();
    let mut went: HashMap<i64, PathBuf> = HashMap::new();
    let mut names = std::collections::HashSet::new();
    for x in all {
        let dir = x
            .parent
            .and_then(|p| dirs.get(&p))
            .cloned()
            .unwrap_or_default();
        let mut k = 1;
        let stem = loop {
            let t = if k == 1 {
                safe(&x.title)
            } else {
                format!("{} ({k})", safe(&x.title))
            };
            if names.insert(dir.join(&t).to_string_lossy().to_lowercase()) {
                break t;
            }
            k += 1;
        };
        if let Some(r) = x.resource {
            went.insert(r, dir.join(format!("{stem}.md")));
        }
        dirs.insert(x.id, dir.join(stem));
    }
    went
}

/// Where something of Fusion's (`x12`, `m3`) goes when it leaves with the notes, and whether it's a picture.
pub type Went<'a> = &'a dyn Fn(&str) -> Option<(PathBuf, bool)>;

/// A note as the files it leaves as: itself, at `to`, and the pictures and files kept in its page, in `files`.
pub fn leaving(
    st: &Store,
    home: &Path,
    x: &Note,
    to: &Path,
    files: &Path,
    went: Went,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let dir = to.parent().map(Path::to_path_buf).unwrap_or_default();
    let page = match x.resource {
        Some(r) => save::now(st, &format!("x{r}"))?.filter(|_| !x.sha.is_empty()),
        None => None,
    };
    let had = text(Path::new(&x.path));
    let Some(p) = page else {
        // (only its file has the words: its links to what's beside it follow that to where it goes)
        let had = had?;
        let words = String::from_utf8_lossy(&had);
        let (root, from) = (root(home), Path::new(&x.path).parent());
        let moved = md::markdown(&words, &mut |link, _| {
            let r = ref_of(link).or_else(|| Some(beside(st, &root, from?, link)?.0))?;
            Some(md::encode(&relative(&dir, &went(&r)?.0)?))
        });
        return Ok(vec![(to.to_path_buf(), moved.into_bytes())]);
    };
    let mut places = Beside {
        st,
        root: root(home),
        dir,
        files: files.to_path_buf(),
        went: Some(went),
        out: Vec::new(),
    };
    let body = words(&p, &mut places)?;
    let had = had.unwrap_or_default();
    let had = String::from_utf8_lossy(&had);
    let mut out = places.out;
    out.push((
        to.to_path_buf(),
        compose(&split(&had).0, &x.title, x.created, &body).into_bytes(),
    ));
    Ok(out)
}

/// Another thing's page (a person's, a recording's), at `to`: its words and what's kept in it.
pub fn page_leaving(
    st: &Store,
    home: &Path,
    target: &str,
    title: &str,
    to: &Path,
    files: &Path,
    went: Went,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let Some(p) = save::now(st, target)? else {
        return Ok(Vec::new());
    };
    let mut places = Beside {
        st,
        root: root(home),
        dir: to.parent().map(Path::to_path_buf).unwrap_or_default(),
        files: files.to_path_buf(),
        went: Some(went),
        out: Vec::new(),
    };
    let body = words(&p, &mut places)?;
    let mut out = places.out;
    if !body.trim().is_empty() {
        out.push((
            to.to_path_buf(),
            compose(&[], title, None, &body).into_bytes(),
        ));
    }
    Ok(out)
}

/// Notes as files to take away: one as Markdown, with its attachments or what's under it as a zip of folders.
pub fn export(
    st: &Store,
    home: &Path,
    n: &Note,
    with_under: bool,
) -> Result<(String, &'static str, Vec<u8>)> {
    let all = if with_under {
        tree::whole(st, n.id, None)?
    } else {
        vec![n.clone()]
    };
    let went = go_to(&all);
    let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for x in &all {
        let Some(to) = x.resource.and_then(|r| went.get(&r)) else {
            continue;
        };
        for f in leaving(st, home, x, to, Path::new(FILES), &|r| {
            let id: i64 = r.strip_prefix('x')?.parse().ok()?;
            Some((went.get(&id)?.clone(), false))
        })? {
            if !files.iter().any(|(p, _)| *p == f.0) {
                files.push(f);
            }
        }
    }
    let name = safe(&n.title);
    if let [(_, one)] = files.as_slice() {
        return Ok((
            format!("{name}.md"),
            "text/markdown; charset=utf-8",
            one.clone(),
        ));
    }
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let how = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let bad = |e: String| db::value_error(format!("The notes can't be put in a zip: {e}"));
    for (p, data) in &files {
        let p = p
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        z.start_file(p, how).map_err(|e| bad(e.to_string()))?;
        z.write_all(data).map_err(|e| bad(e.to_string()))?;
    }
    let out = z.finish().map_err(|e| bad(e.to_string()))?.into_inner();
    Ok((format!("{name}.zip"), "application/zip", out))
}

// ------------------------------------------------------------------------------------------------ the trash

/// A note and what's under it, in the trash (Files' own, ADR-194): their files out of the library, whole, until
/// they're put back.
pub fn put_away(st: &Arc<Store>, roots: &Roots, home: &Path, n: &Note) -> Result<usize> {
    let now = clock::time();
    let all = tree::whole(st, n.id, None)?;
    for x in &all {
        if let Some(r) = x.resource {
            // (its last words are in its file before it goes)
            if !x.sha.is_empty() {
                write_out(st, home, x)?;
            }
            let x = tree::by_id(st, x.id)?.unwrap_or_else(|| x.clone());
            if Path::new(&x.path).exists() {
                trash::put(st, roots, &x.path)?;
                stamped(st, x.id)?;
            } else {
                // (only its page is left)
                state(st, r, "trashed")?;
            }
        }
        tree::set(st, x.id, "trashed", Py::Float(now))?;
    }
    Ok(all.len())
}

fn state(st: &Store, r: i64, is: &str) -> Result<()> {
    db::exec(
        st,
        "UPDATE resources SET state = ?, updated = ? WHERE id = ?",
        &[s(is), Py::Float(clock::time()), int(r)],
    )?;
    db::commit(st)
}

/// Its file is where the library now says, and is the one the note knows.
fn stamped(st: &Store, id: i64) -> Result<()> {
    match tree::by_id(st, id)? {
        Some(x) => tree::set(st, id, "stamp", s(stamp(Path::new(&x.path)))),
        None => Ok(()),
    }
}

/// Out of the trash, with what went with it.
pub fn put_back(st: &Arc<Store>, n: &Note) -> Result<usize> {
    let Some(when) = n.trashed else {
        return Ok(0);
    };
    let all = tree::whole(st, n.id, Some(when))?;
    for x in &all {
        if let Some(r) = x.resource {
            match trash::entry_of(st, &format!("x{r}"))? {
                Some(e) => {
                    trash::restore(st, &e)?;
                    stamped(st, x.id)?;
                }
                None => state(st, r, "ok")?,
            }
        }
        tree::set(st, x.id, "trashed", Py::None)?;
    }
    // what it was under may have gone meanwhile
    if let Some(p) = n.parent
        && tree::by_id(st, p)?.is_none_or(|u| u.trashed.is_some())
    {
        tree::set(st, n.id, "parent", Py::None)?;
    }
    Ok(all.len())
}

/// Gone for good, with what's under it: files, pages, versions and what Fusion knew of them.
pub fn delete(st: &Arc<Store>, n: &Note) -> Result<usize> {
    let all = tree::whole(st, n.id, n.trashed)?;
    for x in all.iter().rev() {
        if let Some(r) = x.resource {
            let target = format!("x{r}");
            if let Some(e) = trash::entry_of(st, &target)? {
                trash::delete(st, &e)?;
            } else if let Err(e) = std::fs::remove_file(&x.path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(cannot("The note's file can't be deleted", &e));
            }
            for (sql, arg) in [
                ("DELETE FROM pages WHERE target = ?", s(target.clone())),
                ("DELETE FROM page_links WHERE target = ?", s(target.clone())),
                (
                    "DELETE FROM page_versions WHERE target = ?",
                    s(target.clone()),
                ),
                // (what hangs from it goes with it)
                ("DELETE FROM resources WHERE id = ?", int(r)),
            ] {
                db::exec(st, sql, &[arg])?;
            }
        }
        db::exec(st, "DELETE FROM note_tree WHERE id = ?", &[int(x.id)])?;
        db::commit(st)?;
    }
    Ok(all.len())
}

/// The page has the words, and is written to the file next (a copy of another page).
pub fn hold(st: &Store, n: &Note) -> Result<()> {
    let b = text(Path::new(&n.path))?;
    db::exec(
        st,
        "UPDATE note_tree SET sha = ?, stamp = ?, written = NULL WHERE id = ?",
        &[s(sha(&b)), s(stamp(Path::new(&n.path))), int(n.id)],
    )?;
    db::commit(st)
}

/// A note whose words are only in its file so far, called something else.
pub fn rename(st: &Arc<Store>, n: &Note, title: &str) -> Result<()> {
    let Some(id) = n.resource else {
        return Ok(());
    };
    let old = PathBuf::from(&n.path);
    let b = text(&old)?;
    let words = String::from_utf8_lossy(&b);
    let (head, _) = split(&words);
    let file = compose(&head, title, n.created, &body_of(&words, &n.title));
    let new = if n.app().is_empty() {
        let dir = old.parent().unwrap_or(Path::new("."));
        free(dir, &safe(title), ".md", Some(&old))
    } else {
        old.clone()
    };
    write(&new, file.as_bytes())?;
    db::exec(
        st,
        "UPDATE resources SET path = ?, name = ? WHERE id = ?",
        &[
            s(new.to_string_lossy().into_owned()),
            s(new
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()),
            int(id),
        ],
    )?;
    db::commit(st)?;
    if new != old && !same_file(&new, &old) {
        let _ = std::fs::remove_file(&old);
    }
    tell(st, id, title, n.created)
}

/// The words a note's file has, without its head and title.
pub fn body(n: &Note) -> Result<String> {
    let b = text(Path::new(&n.path))?;
    Ok(body_of(&String::from_utf8_lossy(&b), &n.title))
}

/// Other words in a note's file. The file as it was is kept among its earlier versions.
pub fn put_words(
    st: &Store,
    home: &Path,
    roots: &fusion_files::roots::Roots,
    n: &Note,
    body: &str,
) -> Result<()> {
    let path = Path::new(&n.path);
    let b = text(path)?;
    let words = String::from_utf8_lossy(&b);
    let (head, _) = split(&words);
    let file = compose(&head, &n.title, n.created, body);
    let next = own(home)?.join(format!(".{}.new", save::new_id()));
    write(&next, file.as_bytes())?;
    let done = fusion_files::versions::replace(st, roots, &n.path, &next);
    if done.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    done
}
