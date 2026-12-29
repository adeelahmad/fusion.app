//! Apple Notes, out of Apple's hands. Two ways:
//!
//! - the Notes app on a Mac, asked through Apple's own automation (`osascript`): folders, dates, tables, pictures and
//!   attached files. It never says which boxes are ticked or where a link goes, and it keeps locked notes to itself;
//! - Apple's copy of a person's data (privacy.apple.com), `iCloud Notes.zip`: plain words, dates and attached files, on
//!   any computer.
//!
//! What the app says is first written to a folder ([`take`]), and read from there like any export. Nothing in Notes is
//! changed.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bring::cannot_write;
use crate::files::Files;
use crate::plain::{Folders, join, parts};
use crate::{About, Item, Looked, Plan, Reader, Trouble, Words, when};

/// The list [`take`] writes, a line a note.
pub const LIST: &str = "apple-notes.jsonl";

/// A note as the app lists it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    pub id: String,
    pub name: String,
    /// Its folder and those above, the account first.
    pub folder: Vec<String>,
    /// Milliseconds since 1970.
    pub created: f64,
    pub changed: f64,
    pub locked: bool,
    /// Notes' own bin.
    pub deleted: bool,
}

const ASK: &str = r#"
ObjC.import('Foundation');
function put(path, text) {
  $(text).writeToFileAtomicallyEncodingError($(path), true, $.NSUTF8StringEncoding, null);
}
function ms(d) { try { return d.getTime(); } catch (e) { return 0; } }
function run(argv) {
  const app = Application('Notes');
  if (argv[0] === 'list') {
    const out = [];
    const walk = (f, above) => {
      const name = f.name();
      const path = above.concat([name]);
      const n = f.notes;
      const ids = n.id(), names = n.name(), made = n.creationDate(), changed = n.modificationDate();
      let locked = [];
      try { locked = n.passwordProtected(); } catch (e) {}
      for (let i = 0; i < ids.length; i++) {
        out.push({ id: ids[i], name: names[i] || '', folder: path, created: ms(made[i]), changed: ms(changed[i]),
                   locked: !!locked[i] });
      }
      const inside = f.folders;
      for (let i = 0; i < inside.length; i++) walk(inside[i], path);
    };
    for (let a = 0; a < app.accounts.length; a++) {
      const account = app.accounts[a];
      const under = new Set();
      const all = account.folders;
      const mark = (f) => { const c = f.folders; for (let i = 0; i < c.length; i++) { under.add(c[i].id()); mark(c[i]); } };
      for (let i = 0; i < all.length; i++) mark(all[i]);
      for (let i = 0; i < all.length; i++) if (!under.has(all[i].id())) walk(all[i], [account.name()]);
    }
    return JSON.stringify(out);
  }
  // notes DIR NUMBER ID NUMBER ID …
  const dir = argv[1];
  const done = [];
  for (let i = 2; i + 1 < argv.length; i += 2) {
    const n = argv[i], base = dir + '/' + n;
    const said = { n: n, files: [] };
    try {
      const note = app.notes.byId(argv[i + 1]);
      put(base + '.html', note.body());
      const files = note.attachments;
      for (let j = 0; j < files.length; j++) {
        const f = files[j];
        let name = null;
        try { name = f.name(); } catch (e) {}
        if (!name) continue;
        const safe = name.replace(/[\/:]/g, '-');
        const path = base + '-' + j + '-' + safe;
        try {
          app.save(f, { in: Path(path) });
          said.files.push({ name: name, at: n + '-' + j + '-' + safe });
        } catch (e) { said.files.push({ name: name, why: String(e.message || e) }); }
      }
    } catch (e) { said.why = String(e.message || e); }
    done.push(said);
  }
  return JSON.stringify(done);
}
"#;

/// How the Notes app is asked: `osascript` on a Mac, something that stands for it in a test.
#[derive(Debug, Clone)]
pub struct Notes {
    pub program: PathBuf,
}

impl Default for Notes {
    fn default() -> Self {
        Notes {
            program: "/usr/bin/osascript".into(),
        }
    }
}

impl Notes {
    pub fn is_here(&self) -> bool {
        self.program.exists()
    }

    fn ask(&self, args: &[String]) -> Result<Value, Trouble> {
        let mut c = Command::new(&self.program)
            .args(["-l", "JavaScript", "-"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Trouble::End(format!("The Notes app can't be asked: {e}.")))?;
        if let Some(mut i) = c.stdin.take() {
            // (it may answer before it has read all of it)
            let _ = i.write_all(ASK.as_bytes());
        }
        let out = c
            .wait_with_output()
            .map_err(|e| Trouble::End(format!("The Notes app can't be asked: {e}.")))?;
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            // -1743: the person said no, or never answered
            return Err(Trouble::End(
                if why.contains("-1743") || why.contains("Not authorized") {
                    "macOS doesn't let Fusion ask the Notes app. Open System Settings › Privacy & Security › \
                     Automation, turn on Notes under Fusion, then start again."
                        .into()
                } else {
                    format!("The Notes app didn't answer: {why}")
                },
            ));
        }
        serde_json::from_slice(&out.stdout)
            .map_err(|e| Trouble::End(format!("The Notes app's answer can't be read: {e}.")))
    }

    pub fn list(&self) -> Result<Vec<Told>, Trouble> {
        let v = self.ask(&["list".into()])?;
        serde_json::from_value(v)
            .map_err(|e| Trouble::End(format!("The Notes app's answer can't be read: {e}.")))
    }
}

/// A line of [`LIST`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Dumped {
    #[serde(flatten)]
    told: Told,
    /// Its files' number: `12.html`.
    n: String,
    files: Vec<Attached>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Attached {
    name: String,
    at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

fn stem(id: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(id.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How many notes are asked for at once: Stop works between them.
const AT_ONCE: usize = 10;

/// Everything in the Notes app written to `dir`. Notes that are there already, and haven't changed since, aren't asked
/// for again.
pub fn take(
    app: &Notes,
    dir: &Path,
    going: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<(), Trouble> {
    std::fs::create_dir_all(dir).map_err(|e| cannot_write(&e))?;
    let told = app.list()?;
    if told.is_empty() {
        return Err(Trouble::End("There are no notes in the Notes app.".into()));
    }
    let list = dir.join(LIST);
    let part = dir.join("apple-notes.part");
    let mut had: std::collections::HashMap<String, Dumped> = std::collections::HashMap::new();
    for p in [&list, &part] {
        for l in std::fs::read_to_string(p).unwrap_or_default().lines() {
            if let Ok(d) = serde_json::from_str::<Dumped>(l) {
                had.insert(d.told.id.clone(), d);
            }
        }
    }
    let mut log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(&part)
        .map_err(|e| cannot_write(&e))?;
    let mut all: Vec<Dumped> = Vec::new();
    let mut ask: Vec<Dumped> = Vec::new();
    let of = told.len();
    let mut names = std::collections::HashSet::new();
    for t in told {
        if !names.insert(t.id.clone()) {
            continue;
        }
        let n = stem(&t.id);
        match had.remove(&t.id) {
            Some(d)
                if d.told.changed == t.changed
                    && d.why.is_none()
                    && (t.locked || dir.join(format!("{n}.html")).is_file()) =>
            {
                all.push(Dumped { told: t, ..d });
            }
            _ if t.locked => all.push(Dumped {
                told: t,
                n,
                ..Dumped::default()
            }),
            _ => ask.push(Dumped {
                told: t,
                n,
                ..Dumped::default()
            }),
        }
    }
    let folder = dir.to_string_lossy().into_owned();
    for some in ask.chunks(AT_ONCE) {
        if !going(all.len(), of) {
            return Err(Trouble::Stopped);
        }
        let mut args = vec!["notes".to_string(), folder.clone()];
        for d in some {
            args.push(d.n.clone());
            args.push(d.told.id.clone());
        }
        let said: Vec<Dumped> = serde_json::from_value(app.ask(&args)?)
            .map_err(|e| Trouble::End(format!("The Notes app's answer can't be read: {e}.")))?;
        for d in some {
            let mut d = d.clone();
            match said.iter().find(|s| s.n == d.n) {
                Some(s) => {
                    d.files.clone_from(&s.files);
                    d.why.clone_from(&s.why);
                }
                None => d.why = Some("the Notes app said nothing of it".into()),
            }
            let mut l = serde_json::to_vec(&d).map_err(|e| Trouble::End(e.to_string()))?;
            l.push(b'\n');
            log.write_all(&l).map_err(|e| cannot_write(&e))?;
            all.push(d);
        }
    }
    let mut text = Vec::new();
    for d in &all {
        serde_json::to_writer(&mut text, d).map_err(|e| Trouble::End(e.to_string()))?;
        text.push(b'\n');
    }
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, &list))
        .map_err(|e| cannot_write(&e))
}

pub struct Apple;

pub fn plan(f: &mut Files) -> Result<(Apple, Plan), Trouble> {
    match f.at(LIST) {
        Some(i) => {
            let text = f.text(i, 1 << 30)?;
            Ok((Apple, from_app(f, &text)))
        }
        None => Ok((Apple, from_icloud(f))),
    }
}

fn bin(name: &str) -> bool {
    matches!(name, "Recently Deleted" | "Recently deleted")
}

fn from_app(f: &Files, text: &str) -> Plan {
    let mut plan = Plan::default();
    let all: Vec<Dumped> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let accounts: std::collections::HashSet<&String> =
        all.iter().filter_map(|d| d.told.folder.first()).collect();
    let skip = usize::from(accounts.len() < 2);
    let mut folders = Folders::default();
    let (mut locked, mut binned) = (0, 0);
    for d in &all {
        let t = &d.told;
        if t.deleted || t.folder.iter().any(|n| bin(n)) {
            binned += 1;
            continue;
        }
        if t.locked {
            locked += 1;
            continue;
        }
        let dir = t.folder[skip.min(t.folder.len())..]
            .iter()
            .map(|n| n.replace('/', "∕"))
            .collect::<Vec<_>>()
            .join("/");
        let title = if t.name.trim().is_empty() {
            "Untitled"
        } else {
            t.name.trim()
        };
        let html = f.at(&format!("{}.html", d.n));
        if let Some(why) = d.why.clone().or_else(|| {
            html.is_none()
                .then(|| "the Notes app didn't give its words".to_string())
        }) {
            plan.left.push((title.into(), why));
            continue;
        }
        let parent = folders.at(&dir, &mut plan, "apple:", None, &|_| None);
        let key = format!("apple:{}", t.id);
        let secs = |ms: f64| (ms > 0.0).then_some((ms / 1000.0) as i64);
        plan.items.push(Item {
            key: key.clone(),
            at: html,
            words: Some(Words::Html),
            title: title.into(),
            ext: String::new(),
            parent,
            also: Vec::new(),
            about: About {
                created: secs(t.created),
                changed: secs(t.changed),
                ..About::default()
            },
            table: false,
        });
        for (j, a) in d.files.iter().enumerate() {
            let at = f.at(&a.at).filter(|_| !a.at.is_empty());
            let (Some(at), None) = (at, &a.why) else {
                // (pictures are in the note's own words)
                if picture(&a.name) {
                    continue;
                }
                plan.left.push((
                    format!("{} in \"{title}\"", a.name),
                    a.why
                        .clone()
                        .unwrap_or_else(|| "the Notes app didn't hand it over".into()),
                ));
                continue;
            };
            let (_, stem, ext) = parts(&a.name);
            plan.items.push(Item {
                key: format!("{key}/{j}-{}", a.name),
                at: Some(at),
                words: None,
                title: stem.into(),
                ext,
                parent: Some(key.clone()),
                also: Vec::new(),
                about: About::default(),
                table: false,
            });
        }
    }
    if locked > 0 {
        plan.left.push((
            format!("{locked} locked notes"),
            "Apple keeps them locked. Remove the lock in Notes, then bring your notes in again."
                .into(),
        ));
    }
    if binned > 0 {
        plan.left.push((
            format!("{binned} notes in Recently Deleted"),
            "they were deleted".into(),
        ));
    }
    plan
}

pub fn picture(name: &str) -> bool {
    matches!(
        parts(name).2.as_str(),
        ".png"
            | ".jpg"
            | ".jpeg"
            | ".gif"
            | ".heic"
            | ".heif"
            | ".webp"
            | ".tiff"
            | ".tif"
            | ".bmp"
    )
}

/// `Trip plan-2021-03-04T05:06:07Z`: the name, and when the note was made.
fn dated(stem: &str) -> (&str, Option<i64>) {
    let b = stem.as_bytes();
    for at in 0..b.len().saturating_sub(9) {
        if b[at].is_ascii_digit()
            && stem.is_char_boundary(at)
            && b[at + 4] == b'-'
            && b[at + 7] == b'-'
            && let Some(rest) = stem.get(at..)
            && let Some(n) = when::of_iso(rest)
        {
            let name = stem[..at].trim_end_matches(['-', '_', ' ']);
            return (name, Some(n));
        }
    }
    (stem, None)
}

fn from_icloud(f: &Files) -> Plan {
    let mut plan = Plan::default();
    // what the zip wraps its folders in
    let cut = |p: &str| -> usize {
        let mut at = 0;
        while let Some((first, _)) = p[at..].split_once('/') {
            let l = first.to_lowercase().replace('_', " ");
            if !l.starts_with("icloud notes") && !(at > 0 && l == "notes") {
                break;
            }
            at += first.len() + 1;
        }
        at
    };
    // a note's own folder, which has its name: its files are in it
    let mut own: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for e in &f.all {
        let path = &e.path[cut(&e.path)..];
        let (dir, stem, ext) = parts(path);
        let name = dated(stem).0;
        let last = dir.rsplit('/').next().unwrap_or_default();
        if ext == ".txt"
            && !dir.is_empty()
            && !last.is_empty()
            && (last == name || last == stem || dated(last).0 == name)
        {
            own.entry(dir.to_string())
                .or_insert_with(|| format!("apple:{path}"));
        }
    }
    let mut folders = Folders::default();
    let mut binned = 0;
    for (i, e) in f.all.iter().enumerate() {
        let path = &e.path[cut(&e.path)..];
        let (dir, stem, ext) = parts(path);
        if dir.split('/').any(bin) {
            binned += usize::from(ext == ".txt");
            continue;
        }
        let key = format!("apple:{path}");
        let is_note = ext == ".txt" && own.get(dir).is_none_or(|k| *k == key);
        let up = if own.get(dir) == Some(&key) {
            dir.rsplit_once('/').map_or("", |d| d.0)
        } else {
            dir
        };
        let parent = folders.at(up, &mut plan, "apple:", None, &|d| own.get(d).cloned());
        let (name, made) = if is_note { dated(stem) } else { (stem, None) };
        plan.paths.insert(e.path.clone(), key.clone());
        plan.items.push(Item {
            key,
            at: Some(i),
            words: is_note.then_some(Words::Text),
            title: if name.trim().is_empty() {
                "Untitled".into()
            } else {
                name.trim().into()
            },
            ext: if is_note { String::new() } else { ext },
            parent,
            also: Vec::new(),
            about: About {
                created: made,
                changed: e.changed.or(made),
                ..About::default()
            },
            table: false,
        });
    }
    // (a file can stand before its note in the zip)
    plan.items
        .sort_by_key(|i| (i.words.is_none() && i.at.is_some(), 0));
    if binned > 0 {
        plan.left.push((
            format!("{binned} notes in Recently Deleted"),
            "they were deleted".into(),
        ));
    }
    plan
}

impl Reader for Apple {
    fn look(&self, _: &Item, text: String, _: &mut About) -> Looked {
        Looked { title: None, text }
    }

    fn find(&self, plan: &Plan, from: &str, link: &str) -> Option<String> {
        plan.paths.get(&join(from, link)?).cloned()
    }
}
