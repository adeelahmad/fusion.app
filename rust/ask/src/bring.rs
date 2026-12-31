//! Chats brought in from other apps (ADR-220): ChatGPT, Claude, Gemini and the shapes other tools share, read by
//! `fusion-chats` and kept with Ask's own, so they're searched, gone on with and exported the same way.
//!
//! Bringing the same export again changes nothing. A newer one adds what's new, and a chat that has gone on in its app
//! since is brought up to date, unless it went on here: then it stays as it is here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use fusion_chats::{App, Attached, Chat, Files, Trouble, What};
use serde_json::{Value, json};

use crate::kept::{Put, Which};
use crate::recordings::Recordings;
use crate::service::{Ask, Refused, safe_name};

/// What came of it.
#[derive(Debug, Clone, Default)]
pub struct Brought {
    /// Names this time, to take it back.
    pub batch: String,
    /// New chats, by app.
    pub new: BTreeMap<&'static str, usize>,
    /// Gone on in their app since, and brought up to date.
    pub updated: usize,
    /// Already here, as they are.
    pub same: usize,
    /// Gone on here since, and left as they are.
    pub went_on: usize,
    pub messages: usize,
    pub files: usize,
    /// Files the chats name and the export doesn't have.
    pub missing: usize,
    /// (name, why)
    pub left: Vec<(String, String)>,
    /// The chat to open when there's only one.
    pub only: Option<i64>,
}

impl Brought {
    pub fn added(&self) -> usize {
        self.new.values().sum()
    }

    pub fn json(&self) -> Value {
        json!({"batch": self.batch, "added": self.added(), "new": self.new, "updated": self.updated,
               "same": self.same, "went_on": self.went_on, "messages": self.messages, "files": self.files,
               "missing": self.missing, "says": self.says(), "chat": self.only,
               "left": self.left.iter().map(|(n, w)| json!({"name": n, "why": w})).collect::<Vec<_>>()})
    }

    /// In words.
    pub fn says(&self) -> String {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let n = self.added();
        let mut out = Vec::new();
        if n > 0 {
            let from: Vec<&str> = self
                .new
                .keys()
                .filter_map(|k| App::parse(k))
                .map(App::name)
                .collect();
            out.push(format!(
                "Brought in {n} chat{} from {}.",
                s(n),
                match from.split_last() {
                    Some((last, [])) => (*last).to_string(),
                    Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
                    None => String::new(),
                }
            ));
        }
        if self.updated > 0 {
            out.push(format!(
                "{} chat{} brought up to date.",
                self.updated,
                s(self.updated)
            ));
        }
        if self.same > 0 {
            out.push(if n + self.updated == 0 && self.went_on == 0 {
                "Every chat in it was already here.".to_string()
            } else {
                format!(
                    "{} {} already here.",
                    self.same,
                    if self.same == 1 { "was" } else { "were" }
                )
            });
        }
        if self.went_on > 0 {
            out.push(format!(
                "{} you went on with here {} left as {}.",
                self.went_on,
                if self.went_on == 1 { "was" } else { "were" },
                if self.went_on == 1 {
                    "it is"
                } else {
                    "they are"
                },
            ));
        }
        if self.missing > 0 {
            out.push(format!(
                "The export names {} file{} it doesn't have.",
                self.missing,
                s(self.missing)
            ));
        }
        out.join(" ")
    }
}

/// How far along it is.
#[derive(Debug, Clone, Copy, Default)]
pub struct Along {
    pub chats: usize,
    /// Bytes read, of how many.
    pub done: u64,
    pub total: u64,
}

struct Here {
    id: i64,
    theirs: f64,
    title: String,
    /// The title it was brought with.
    given: String,
    went_on: bool,
    starred: bool,
    batch: String,
}

/// What was said, a line each and who said it, however it was spaced: whose chat it is when a file says nothing else.
fn words<'a>(said: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    said.map(|(who, t)| {
        (
            who.to_string(),
            t.split_whitespace().collect::<Vec<_>>().join(" "),
        )
    })
    .filter(|(_, t)| !t.is_empty())
    .collect()
}

/// The chats here by the first thing said in them.
type ByWords = HashMap<String, Vec<i64>>;

/// Whether a chat here says all of this one, word for word.
fn said_here(cat: &Recordings, c: &Chat, by: &mut Option<ByWords>) -> Result<bool, String> {
    let theirs = words(
        c.messages
            .iter()
            .map(|m| (m.role.as_str(), m.text.as_str())),
    );
    let Some((_, first)) = theirs.first() else {
        return Ok(false);
    };
    if by.is_none() {
        let mut all = ByWords::new();
        for h in cat.chat_heads(&Which::default())? {
            let t = cat.first_words(h.id)?;
            for (_, t) in words(std::iter::once(("", t.as_str()))) {
                all.entry(t).or_default().push(h.id);
            }
        }
        *by = Some(all);
    }
    for id in by.iter().filter_map(|b| b.get(first)).flatten() {
        let had = cat.chat_history(*id)?;
        // (it may have gone on here since)
        if words(had.iter().map(|(w, t)| (w.as_str(), t.as_str()))).starts_with(&theirs) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A picture's ending, from how it starts: exports leave it out.
fn ending(head: &[u8]) -> Option<&'static str> {
    Some(match head {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xff, 0xd8, 0xff, ..] => "jpg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'A',
            b'V',
            b'E',
            ..,
        ] => "wav",
        [b'%', b'P', b'D', b'F', ..] => "pdf",
        [
            _,
            _,
            _,
            _,
            b'f',
            b't',
            b'y',
            b'p',
            b'a',
            b'v',
            b'i',
            b'f',
            ..,
        ] => "avif",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "mp4",
        _ => return None,
    })
}

/// Files for a chat being brought, in its folder.
struct Shelf<'a> {
    dir: PathBuf,
    from: &'a mut Files,
    used: HashSet<String>,
    /// Files of the export already in this chat: a picture shown twice is kept once.
    had: HashMap<usize, Value>,
}

impl Shelf<'_> {
    fn free(&mut self, name: &str) -> String {
        let name = safe_name(name);
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
            _ => (name.clone(), String::new()),
        };
        let mut file = name;
        let mut k = 2;
        // (a disk may not tell `A.png` from `a.png`)
        while !self.used.insert(file.to_lowercase()) {
            file = format!("{stem}-{k}{ext}");
            k += 1;
        }
        file
    }

    fn keep(&mut self, a: &Attached) -> Result<Option<Value>, String> {
        let cannot = |e: std::io::Error| format!("the files can't be kept: {e}");
        match &a.what {
            What::Missing => Ok(None),
            What::Text(t) => {
                std::fs::create_dir_all(&self.dir).map_err(cannot)?;
                let name = self.free(&a.name);
                fusion_crypt::door::put(self.dir.join(&name), t).map_err(cannot)?;
                Ok(Some(json!({"name": name, "size": t.len(), "text": true})))
            }
            What::In(i) => {
                if let Some(v) = self.had.get(i) {
                    return Ok(Some(v.clone()));
                }
                std::fs::create_dir_all(&self.dir).map_err(cannot)?;
                let tmp = self.dir.join(".coming");
                let mut head = Vec::new();
                let mut full = None;
                let got = self.from.read(*i, |r| {
                    r.take(16)
                        .read_to_end(&mut head)
                        .map_err(|e| Trouble::This(e.to_string()))?;
                    let mut out = fusion_crypt::door::create(&tmp).map_err(|e| {
                        full = Some(cannot(e));
                        Trouble::This(String::new())
                    })?;
                    let n = std::io::copy(&mut head.as_slice().chain(r), &mut out)
                        .map_err(|e| Trouble::This(e.to_string()))?;
                    out.finish().map_err(|e| Trouble::This(e.to_string()))?;
                    Ok(n)
                });
                if let Some(e) = full {
                    return Err(e);
                }
                let Ok(size) = got else {
                    let _ = std::fs::remove_file(&tmp);
                    return Ok(None);
                };
                let known = a
                    .name
                    .rsplit_once('.')
                    .is_some_and(|(_, e)| e != "dat" && (1..=5).contains(&e.len()));
                let name = match ending(&head) {
                    Some(e) if !known => {
                        format!("{}.{e}", a.name.trim_end_matches(".dat"))
                    }
                    _ => a.name.clone(),
                };
                let name = self.free(&name);
                std::fs::rename(&tmp, self.dir.join(&name)).map_err(cannot)?;
                let v = json!({"name": name, "size": size, "text": false});
                self.had.insert(*i, v.clone());
                Ok(Some(v))
            }
        }
    }
}

impl Ask {
    /// Brings the chats in these files or folders. `say` hears how far it is, and says whether to go on.
    pub fn bring(
        &self,
        given: &[PathBuf],
        work: &Path,
        say: &mut dyn FnMut(Along) -> bool,
    ) -> Result<Brought, Refused> {
        let told = |t: Trouble| match t {
            Trouble::Stopped => "stopped".to_string(),
            Trouble::This(w) | Trouble::End(w) => w,
        };
        let mut files = Files::open(given, work).map_err(told)?;
        // (the chats are read as a stream, so what goes with them is read through a second way in)
        let mut beside = Files::open(given, work).map_err(told)?;
        let cat = self.recordings()?;
        let mut here: HashMap<(String, String), Here> = HashMap::new();
        let mut own: HashMap<i64, Vec<i64>> = HashMap::new();
        for h in cat.chat_heads(&Which::default())? {
            if h.from.is_null() {
                own.entry(h.created.floor() as i64).or_default().push(h.id);
                continue;
            }
            let s = |k: &str| h.from[k].as_str().unwrap_or_default().to_string();
            here.insert(
                (h.app().to_string(), s("key")),
                Here {
                    id: h.id,
                    theirs: h.from["theirs"].as_f64().unwrap_or(0.0),
                    given: s("title"),
                    batch: s("batch"),
                    went_on: h.went_on(),
                    starred: h.starred,
                    title: h.title,
                },
            );
        }
        let mut out = Brought {
            batch: format!(
                "b{:x}{:04x}",
                (crate::recordings::now() * 1000.0) as u64,
                fastrand::u16(..)
            ),
            ..Brought::default()
        };
        let mut failed: Option<String> = None;
        let mut by_words = None;
        let mut n = 0;
        let mut one = |c: Chat, at: (u64, u64)| {
            n += 1;
            if let Err(e) = self.bring_one(
                &cat,
                c,
                &mut here,
                (&own, &mut by_words),
                &mut beside,
                &mut out,
            ) {
                failed = Some(e);
                return false;
            }
            say(Along {
                chats: n,
                done: at.0,
                total: at.1,
            })
        };
        let read = fusion_chats::read(&mut files, &mut one);
        if let Some(e) = failed {
            return Err(e.into());
        }
        // (stopped: what's in stays, and Undo takes it out)
        if let Err(e @ (Trouble::This(_) | Trouble::End(_))) = read {
            return Err(told(e).into());
        }
        out.left = std::mem::take(&mut files.left);
        if n == 0 {
            return Err(match out.left.first() {
                Some((name, why)) => format!("{name}: {why}."),
                None => "There are no chats in it that Fusion can read. It reads ChatGPT's, Claude's and Gemini's \
                         exports, and chats as JSON or JSON Lines."
                    .into(),
            }
            .into());
        }
        if out.added() != 1 || out.updated > 0 {
            out.only = None;
        }
        Ok(out)
    }

    fn bring_one(
        &self,
        cat: &Recordings,
        c: Chat,
        here: &mut HashMap<(String, String), Here>,
        (own, by_words): (&HashMap<i64, Vec<i64>>, &mut Option<ByWords>),
        beside: &mut Files,
        out: &mut Brought,
    ) -> Result<(), String> {
        let id = (c.app.as_str().to_string(), c.key.clone());
        let had = here.get(&id);
        if let Some(h) = had {
            if h.went_on {
                out.went_on += 1;
                return Ok(());
            }
            if c.updated <= h.theirs {
                out.same += 1;
                return Ok(());
            }
        } else if c.app == App::Fusion {
            // this Fusion's own export
            let first = c.messages.first().map_or("", |m| m.text.as_str());
            for id in own.get(&(c.created.floor() as i64)).into_iter().flatten() {
                if cat.first_words(*id)?.trim() == first.trim() {
                    out.same += 1;
                    return Ok(());
                }
            }
        } else if c.app == App::Other && c.created <= 0.0 && said_here(cat, &c, by_words)? {
            // (JSON Lines and ShareGPT are only what was said, as training wants it: no date, nor whose it is)
            out.same += 1;
            return Ok(());
        }
        let (chat, title, starred, batch) = match had {
            Some(h) => (
                h.id,
                // a name given here stays
                if h.title == h.given {
                    c.title.clone()
                } else {
                    h.title.clone()
                },
                h.starred,
                h.batch.clone(),
            ),
            None => {
                let id = cat.room_for(&c.title, c.created)?;
                // (a deleted chat's number can come again)
                self.forget(id);
                (id, c.title.clone(), c.starred, out.batch.clone())
            }
        };
        let dir = self.attachments_dir(chat);
        let _ = std::fs::remove_dir_all(&dir);
        let mut shelf = Shelf {
            dir,
            from: beside,
            used: HashSet::new(),
            had: HashMap::new(),
        };
        let count = c.messages.len();
        let mut put = Vec::with_capacity(count);
        for (i, m) in c.messages.iter().enumerate() {
            let mut files = Vec::new();
            for a in &m.files {
                match shelf.keep(a)? {
                    Some(v) => {
                        out.files += 1;
                        files.push(v);
                    }
                    None => {
                        out.missing += 1;
                        files.push(json!({"name": a.name, "missing": true}));
                    }
                }
            }
            let mut meta = json!({});
            if m.role == fusion_chats::Role::Assistant {
                meta["status"] = json!("complete");
                meta["model"] = json!(m.model);
                meta["sources"] = json!(m.sources);
                meta["steps"] = json!(m.steps);
                meta["tool_calls"] = json!(m.steps.iter().filter(|s| s["type"] == "tool").count());
            }
            if !files.is_empty() {
                meta["attachments"] = json!(files);
            }
            if i == 0 {
                meta["chat"] = json!({"star": starred, "from": {
                    "app": c.app.as_str(), "key": c.key, "title": c.title, "url": c.url,
                    "count": count, "theirs": c.updated, "batch": batch,
                }});
            }
            put.push(Put {
                role: m.role.as_str(),
                content: &m.text,
                meta,
                at: m.at,
            });
        }
        cat.fill_chat(chat, &title, c.updated, &put)?;
        if had.is_some() {
            out.updated += 1;
        } else {
            *out.new.entry(c.app.as_str()).or_default() += 1;
            out.only = Some(chat);
        }
        out.messages += count;
        here.insert(
            id,
            Here {
                id: chat,
                theirs: c.updated,
                given: c.title,
                title,
                went_on: false,
                starred,
                batch,
            },
        );
        Ok(())
    }

    /// Takes one import back: the chats it added, but for those gone on with here since. How many went, and stayed.
    pub fn unbring(&self, batch: &str) -> Result<(usize, usize), Refused> {
        let cat = self.recordings()?;
        let (mut gone, mut stayed) = (0, 0);
        for h in cat.chat_heads(&Which::default())? {
            if batch.is_empty() || h.from["batch"] != batch {
                continue;
            }
            if h.went_on() {
                stayed += 1;
                continue;
            }
            self.delete_chat(h.id)?;
            gone += 1;
        }
        Ok((gone, stayed))
    }

    /// What Ask keeps about a chat beside its words: its runs, settings, changes and files.
    pub(crate) fn forget(&self, chat: i64) {
        let _ = self.db.forget_chat(chat);
        let dir = self.attachments_dir(chat);
        if let Some(d) = dir.parent().filter(|d| d.is_dir()) {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Deletes a chat for good, with everything kept for it.
    pub fn delete_chat(&self, chat: i64) -> Result<(), Refused> {
        let cat = self.recordings()?;
        if cat.chat_scope(chat)?.is_none() {
            return Err(format!("there's no chat {chat}").into());
        }
        if self.is_answering(chat) {
            return Err("it's being answered now: stop it first".into());
        }
        cat.delete_chat(chat)?;
        self.forget(chat);
        Ok(())
    }
}
