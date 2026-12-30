//! Everything out of Fusion at once, in formats other apps open (ADR-219): one folder a person can walk away with.
//!
//! [`PARTS`] is what's in it, a row for each kind of thing: contacts as vCard, calendars as iCalendar, notes as Markdown,
//! email as mbox, files as they are with what's known about each beside it, the rest as CSV and JSON. Whatever has no
//! format of its own is still in the plain copies of the databases. A new kind of thing in Fusion needs a row here (and a
//! function), nothing else.
//!
//! - One part that fails doesn't stop the others: it's on the list of what's missing, in the export itself.
//! - Nothing in Fusion changes. Passwords, keys and the addresses that open a private calendar stay behind.
//! - An export that stopped goes on in the same folder ([`out`]); a finished one is never written to again.

pub mod api;
mod files;
mod index;
mod out;
mod parts;
mod sql;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_reads::api::Api;
use fusion_stores::offsite::Here;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use out::{Go, Out, SUMS};
pub use out::{Missing, Stop};

/// Says what a folder is, and whether it's whole.
pub const ABOUT: &str = "fusion-export.json";
pub const FORMAT: &str = "fusion-export/1";

/// One kind of thing.
pub struct Part {
    pub id: &'static str,
    /// Its folder in the export.
    pub folder: &'static str,
    pub name: &'static str,
    /// What's there and what opens it, for the page and the index.
    pub about: &'static str,
    /// Off unless it's asked for, and why.
    pub off: Option<&'static str>,
    run: fn(&mut Ctx) -> Go<usize>,
}

/// In the order they're written and listed. A part's id is in what people saved: never change one.
pub const PARTS: [Part; 19] = [
    Part {
        id: "people",
        folder: "People",
        name: "People",
        about: "contacts.vcf opens in any contacts app. Birthdays, relationships and everyone's email addresses are CSV \
                files, for a spreadsheet.",
        off: None,
        run: parts::people::people,
    },
    Part {
        id: "calendar",
        folder: "Calendar",
        name: "Calendars",
        about: "One .ics file for each calendar. Any calendar app imports them.",
        off: None,
        run: parts::people::calendar,
    },
    Part {
        id: "todos",
        folder: "To-dos",
        name: "To-dos",
        about: "todos.ics for apps with tasks, todos.csv for a spreadsheet.",
        off: None,
        run: parts::people::todos,
    },
    Part {
        id: "notes",
        folder: "Notes",
        name: "Notes",
        about: "Markdown files in the folders they had, with their pictures. Obsidian, Notion and any text editor open them.",
        off: None,
        run: parts::notes::notes,
    },
    Part {
        id: "email",
        folder: "Email",
        name: "Email",
        about: "One .mbox file for each folder of each account, every message whole. Thunderbird and Apple Mail import them.",
        off: None,
        run: parts::email::email,
    },
    Part {
        id: "documents",
        folder: "Documents",
        name: "Documents",
        about: "What Fusion knows about your documents, in a spreadsheet: whose each is, its numbers, when it runs out, and \
                where its file is.",
        off: None,
        run: parts::people::documents,
    },
    Part {
        id: "files",
        folder: "Files",
        name: "Files",
        about: "Your files as they are, in their folders: photos, videos, recordings, PDFs. An .xmp file beside one has its \
                tags and people.",
        off: None,
        run: files::copy,
    },
    Part {
        id: "recordings",
        folder: "Transcripts",
        name: "Transcripts",
        about: "What was said in each recording: Markdown to read, WebVTT as subtitles, JSON with every line's time and speaker.",
        off: None,
        run: parts::library::recordings,
    },
    Part {
        id: "photos",
        folder: "Photos",
        name: "Photos",
        about: "A spreadsheet of your photos and videos: when, where, who's in them, which are favourites. The pictures are in \
                Files.",
        off: None,
        run: parts::library::photos,
    },
    Part {
        id: "collections",
        folder: "Collections",
        name: "Collections, tags and links",
        about: "What's in each collection, project and area, your tags and stars, and what you linked to what, as CSV files.",
        off: None,
        run: parts::library::collections,
    },
    Part {
        id: "graph",
        folder: "Graph",
        name: "Graph",
        about: "People, places and things and how they connect: GraphML for Gephi or yEd, CSV for a spreadsheet.",
        off: None,
        run: parts::library::graph,
    },
    Part {
        id: "chats",
        folder: "Chats",
        name: "Chats",
        about: "Each conversation with the AI as Markdown, its pictures and files beside it, and all of them as JSON Lines in \
                OpenAI's chat format.",
        off: None,
        run: parts::data::chats,
    },
    Part {
        id: "datasets",
        folder: "Datasets",
        name: "Datasets",
        about: "The examples you made for training, one JSON Lines file for each version.",
        off: None,
        run: parts::data::datasets,
    },
    Part {
        id: "models",
        folder: "Models",
        name: "Models you taught",
        about: "Models trained on your data, as safetensors and GGML. Hugging Face tools and whisper.cpp open them.",
        off: None,
        run: parts::data::models,
    },
    Part {
        id: "words",
        folder: "Words",
        name: "Dictionary",
        about: "Your words, names and snippets, as a CSV file.",
        off: None,
        run: parts::data::words,
    },
    Part {
        id: "clipboard",
        folder: "Clipboard",
        name: "Clipboard history",
        about: "What you copied, as a CSV file with the pictures beside it.",
        off: Some("It may have passwords you copied."),
        run: parts::data::clipboard,
    },
    Part {
        id: "flows",
        folder: "Workflows",
        name: "Workflows and feeds",
        about: "Your workflows as JSON, and the sites and podcasts you follow as OPML, which any feed reader imports.",
        off: None,
        run: parts::data::flows,
    },
    Part {
        id: "tasks",
        folder: "Tasks",
        name: "Tasks you recorded",
        about: "The steps of each task you showed your agent: Markdown to read, JSON for programs. Passwords were never kept.",
        off: None,
        run: parts::data::tasks,
    },
    Part {
        id: "databases",
        folder: "Databases",
        name: "Databases",
        about: "For someone who programs: everything Fusion keeps, as SQLite files that open without Fusion.",
        off: None,
        run: parts::data::databases,
    },
];

/// Conversations with the AI: the app hands them over, since Ask is its own.
pub trait Chats: Send + Sync {
    /// `(id, title)`, the newest first.
    fn list(&self) -> Result<Vec<(i64, String)>, String>;
    /// One as Markdown, with its steps.
    fn markdown(&self, id: i64) -> Result<Vec<u8>, String>;
    /// All of them, one `{"messages": […]}` a line.
    fn jsonl(&self) -> Result<Vec<u8>, String>;
}

/// What was asked for.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Wanted {
    /// The folder the export's own folder goes in.
    pub to: PathBuf,
    /// Parts to leave out.
    pub without: Vec<String>,
    /// Parts that are off unless asked for.
    pub with: Vec<String>,
    /// Copy what's in the person's own folders too, not only what Fusion keeps.
    pub own_files: bool,
}

impl Default for Wanted {
    fn default() -> Wanted {
        Wanted {
            to: PathBuf::new(),
            without: Vec::new(),
            with: Vec::new(),
            own_files: true,
        }
    }
}

impl Wanted {
    pub fn has(&self, p: &Part) -> bool {
        if p.off.is_some() {
            return self.with.iter().any(|w| w == p.id);
        }
        !self.without.iter().any(|w| w == p.id)
    }
}

/// What an export reads from.
pub struct Source {
    pub api: Arc<Api>,
    pub chats: Option<Arc<dyn Chats>>,
}

/// How an export is told to stop, and tells how far it is.
pub trait Watch {
    /// Whether to go on (it may wait here while Fusion is paused).
    fn go_on(&self) -> bool;
    fn says(&self, part: &str, done: u64, total: u64);
}

pub(crate) struct Ctx<'a> {
    pub st: Arc<Store>,
    pub home: PathBuf,
    pub here: Here,
    pub from: &'a Source,
    pub want: &'a Wanted,
    pub out: Out,
    pub files: files::Plan,
    /// Where each thing went, by its name in Fusion: `x12`, `m3`.
    pub went: HashMap<String, PathBuf>,
    pub notes: Vec<fusion_pages::tree::Note>,
    pub meter: Rc<Meter<'a>>,
}

/// How far it is.
pub(crate) struct Meter<'a> {
    pub watch: &'a dyn Watch,
    done: Cell<u64>,
    total: Cell<u64>,
    now: Cell<&'static str>,
}

impl Meter<'_> {
    /// `n` more bytes of what [`files::sizes`] counted are done.
    pub fn step(&self, n: u64) {
        self.done.set(self.done.get() + n);
        let total = self.total.get();
        self.watch
            .says(self.now.get(), self.done.get().min(total), total);
    }
}

impl Ctx<'_> {
    /// Between two things: whether to go on.
    pub fn go(&self) -> Go<()> {
        if self.meter.watch.go_on() {
            Ok(())
        } else {
            Err(Stop::Asked)
        }
    }

    pub fn step(&self, n: u64) {
        self.meter.step(n);
    }

    pub fn has_table(&self, name: &str) -> bool {
        sql::has(&self.st, name)
    }

    /// Where something is, as it's written in a table: in this export, or where it was when it stays there.
    pub fn place(&self, r: &str) -> String {
        match self.went.get(r) {
            Some(p) => out::slashed(p),
            None => self.files.elsewhere.get(r).cloned().unwrap_or_default(),
        }
    }
}

/// What came of an export.
#[derive(Debug)]
pub struct Done {
    pub folder: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub missing: usize,
}

fn iso() -> String {
    fusion_xmp::iso_utc(fusion_catalogue::clock::time())
}

/// Writes it to `folder`, which is there: a new one, or one that stopped. The error is what to tell the person; None:
/// they stopped it.
pub fn run(
    from: &Source,
    want: &Wanted,
    folder: &Path,
    space: &str,
    watch: &dyn Watch,
) -> Result<Done, Option<String>> {
    go(from, want, folder, space, watch).map_err(|e| match e {
        Stop::Asked => None,
        Stop::Broken(m) | Stop::Part(m) => Some(m),
    })
}

fn about(folder: &Path, v: &Value) -> Go<()> {
    let at = folder.join(ABOUT);
    let part = folder.join(format!("{ABOUT}.part"));
    std::fs::write(&part, format!("{v:#}\n"))
        .and_then(|()| std::fs::rename(&part, &at))
        .map_err(|e| out::broken(folder, &e))
}

fn go(from: &Source, want: &Wanted, folder: &Path, space: &str, watch: &dyn Watch) -> Go<Done> {
    let st = from.api.store()?;
    let home = fusion_reads::api::home(&from.api);
    let here = Here::new(
        from.api.cfg()?.as_ref().clone(),
        from.api.env.clone(),
        home.clone(),
    );
    let started = iso();
    let mut head = json!({
        "format": FORMAT, "fusion": fusion_config::VERSION, "namespace": space, "started": started, "complete": false,
        "wanted": want,
    });
    about(folder, &head)?;
    let mut c = Ctx {
        out: Out::open(folder)?,
        files: files::Plan::default(),
        went: HashMap::new(),
        notes: Vec::new(),
        meter: Rc::new(Meter {
            watch,
            done: Cell::new(0),
            total: Cell::new(1),
            now: Cell::new("Looking at what there is"),
        }),
        st,
        home,
        here,
        from,
        want,
    };
    c.step(0);
    let sizes = files::sizes(&c.here, &c.st, want)?;
    c.meter.total.set(sizes.total(want).max(1));
    // where everything goes is known before the first file is written, so that one can point to another
    if let Err(e) = parts::notes::plan(&mut c) {
        part_failed(&mut c, "Notes", e)?;
    }
    if let Err(e) = files::plan(&mut c) {
        part_failed(&mut c, "Files", e)?;
    }
    let mut made: Vec<(&Part, usize)> = Vec::new();
    for p in PARTS.iter().filter(|p| want.has(p)) {
        c.go()?;
        c.meter.now.set(p.name);
        c.step(0);
        let n = match (p.run)(&mut c) {
            Ok(n) => n,
            Err(e) => {
                part_failed(&mut c, p.name, e)?;
                0
            }
        };
        made.push((p, n));
    }
    let missing = c.out.missing.clone();
    if !missing.is_empty() {
        let mut rows = vec![sql::row(["what", "why"])];
        rows.extend(missing.iter().map(|m| sql::row([&m.what, &m.why])));
        c.out.put("What's missing.csv", sql::csv(&rows))?;
    }
    let left_out: Vec<&Part> = PARTS.iter().filter(|p| !want.has(p)).collect();
    let (files, bytes) = c.out.count();
    let page = index::page(&index::Page {
        when: &started,
        space,
        made: &made,
        left_out: &left_out,
        own_files: want.own_files,
        missing: &missing,
        files,
        bytes,
    });
    c.out.put("Start here.html", page)?;
    let (files, bytes) = c.out.end()?;
    if let Some(o) = head.as_object_mut() {
        o.insert("complete".into(), json!(true));
        o.insert("finished".into(), json!(iso()));
        o.insert("files".into(), json!(files));
        o.insert("bytes".into(), json!(bytes));
        o.insert(
            "parts".into(),
            made.iter()
                .map(|(p, n)| json!({"id": p.id, "folder": p.folder, "count": n}))
                .collect(),
        );
        o.insert(
            "missing".into(),
            missing
                .iter()
                .map(|m| json!({"what": m.what, "why": m.why}))
                .collect(),
        );
    }
    about(folder, &head)?;
    Ok(Done {
        folder: folder.to_path_buf(),
        files,
        bytes,
        missing: missing.len(),
    })
}

/// A part that can't be read is on the list of what's missing; anything else ends the export.
fn part_failed(c: &mut Ctx, name: &str, e: Stop) -> Go<()> {
    match e {
        Stop::Part(why) => {
            c.out.miss(name, why);
            Ok(())
        }
        e => Err(e),
    }
}
