//! The recordings, read from the catalogue beside the original (fusion-catalogue; SQLite in WAL lets a
//! reader in while the original writes): searching the transcripts, reading one, facts about one, the
//! people, a listing. What the model is given is text with [#id @ hh:mm:ss] places to cite.

use std::collections::HashMap;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catalogue::store::{at, int, text};
use pycompat::{Dict, Py};

pub struct Recordings {
    store: Arc<Store>,
}

/// Whom a chat belongs to: its recording, its collection (neither: Ask's own).
pub type ChatOwner = (Option<i64>, Option<i64>);

pub fn hms(t: f64) -> String {
    let t = if t.is_finite() && t > 0.0 {
        t as u64
    } else {
        0
    };
    format!("{:02}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
}

pub(crate) fn seconds(v: &Py) -> f64 {
    match v {
        Py::Float(f) => *f,
        Py::Int(i) => i.to_string().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn opt_str(d: &Dict, k: &str) -> String {
    match at(d, k) {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

/// A date as the tools show it (yyyy-mm-dd, local), or "date unknown".
pub(crate) fn date_of(v: &Py) -> String {
    date(v)
}

fn date(v: &Py) -> String {
    let t = seconds(v);
    if t <= 0.0 {
        return "date unknown".into();
    }
    pycompat::datetime::local_strftime("%Y-%m-%d", t)
}

/// "[hh:mm:ss]" or "hh:mm:ss" or "mm:ss" or seconds.
pub fn time_of(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => {
            let s = s.trim().trim_matches(['[', ']']);
            if s.is_empty() {
                return None;
            }
            let parts: Option<Vec<f64>> =
                s.split(':').map(|p| p.trim().parse::<f64>().ok()).collect();
            Some(
                parts?
                    .iter()
                    .rev()
                    .enumerate()
                    .map(|(i, p)| p * 60f64.powi(i as i32))
                    .sum(),
            )
        }
        _ => None,
    }
}

/// A message of a conversation as it's kept, `meta` still as text.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Said {
    #[serde(skip)]
    pub id: i64,
    pub role: String,
    pub content: String,
    pub meta: String,
    pub at: f64,
}

impl Said {
    /// Whether it's the answer of this run. The number alone won't do: the catalogue gives a removed message's to
    /// the next one.
    pub(crate) fn is_from(&self, run: &str, message: i64) -> bool {
        let meta: serde_json::Value = serde_json::from_str(&self.meta).unwrap_or_default();
        meta["run_id"]
            .as_str()
            .map_or(self.id == message, |r| r == run)
    }
}

impl Recordings {
    pub fn open(db: &str) -> Result<Recordings, String> {
        let store = Store::new(db)
            .and_then(Store::open)
            .map_err(|e| format!("the catalogue ({db}): {}", e.message))?;
        Ok(Recordings {
            store: Arc::new(store),
        })
    }

    /// The catalogue itself (the reads crate's searches take it).
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub(crate) fn rows(&self, sql: &str, args: &[Py]) -> Result<Vec<Dict>, String> {
        self.store
            .with(|db| db.dicts(sql, args))
            .map_err(|e| e.message)
    }

    /// Writes, all or nothing.
    pub(crate) fn write<T>(
        &self,
        f: impl FnOnce(&mut fusion_catalogue::store::Db) -> Result<T, fusion_config::PyError>,
    ) -> Result<T, String> {
        self.store
            .with(|db| match f(db) {
                Ok(v) => {
                    db.commit()?;
                    Ok(v)
                }
                Err(e) => {
                    let _ = db.rollback();
                    Err(e)
                }
            })
            .map_err(|e| e.message)
    }

    fn media_of(&self, id: i64) -> Result<Option<Dict>, String> {
        Ok(self
            .rows(
                "SELECT m.id, m.path, COALESCE(NULLIF(m.title, ''), m.name) AS name, m.dir, m.dated, m.duration, \
                 r.language FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?",
                &[int(id)],
            )?
            .into_iter()
            .next())
    }

    pub fn name_of(&self, id: i64) -> Option<String> {
        self.media_of(id)
            .ok()
            .flatten()
            .map(|m| opt_str(&m, "name"))
    }

    /// The title or name of a file that isn't a recording.
    pub fn thing_name(&self, id: i64) -> Option<String> {
        self.rows(
            "SELECT COALESCE(NULLIF(title, ''), name, '') AS name FROM resources WHERE id = ?",
            &[int(id)],
        )
        .ok()?
        .first()
        .map(|r| opt_str(r, "name"))
    }

    fn voices_in(&self, id: i64) -> Result<HashMap<String, String>, String> {
        Ok(self
            .rows(
                "SELECT sp.label, v.name AS voice FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ?",
                &[int(id)],
            )?
            .iter()
            .filter_map(|r| {
                let v = opt_str(r, "voice");
                (!v.is_empty()).then(|| (opt_str(r, "label"), v))
            })
            .collect())
    }

    /// The lines that match (all the words, prefix-matched; "quoted phrases", OR, NOT work), grouped by
    /// recording, best first; when no line has all the words, lines with any of them.
    pub fn search(
        &self,
        query: &str,
        speaker: &str,
        language: &str,
        folder: &str,
        limit: usize,
    ) -> Result<(String, Vec<(i64, String)>), String> {
        let limit = limit.clamp(1, 50);
        let opt = |s: &str| {
            if s.trim().is_empty() {
                Py::None
            } else {
                text(s.trim())
            }
        };
        let run = |q: &str| {
            self.store
                .search(
                    q,
                    &opt(language),
                    &opt(speaker),
                    &opt(folder),
                    &int((limit * 8) as i64),
                )
                .map_err(|e| e.message)
        };
        let mut hits = run(query)?;
        let mut lead = String::new();
        let words: Vec<&str> = query.split_whitespace().collect();
        let plain = words.len() > 1
            && !["\"", " OR ", " AND ", " NOT ", "NEAR("]
                .iter()
                .any(|op| query.contains(op));
        if hits.is_empty() && plain {
            let any = words
                .iter()
                .map(|w| format!("\"{}\"*", w.replace('"', "")))
                .collect::<Vec<_>>()
                .join(" OR ");
            hits = run(&any)?;
            lead = "No line has all of those words; lines with any of them:\n".into();
        }
        if hits.is_empty() {
            return Ok((
                "no matching recordings. Try other words or spellings (Roman Urdu is spelled many ways), or fewer words".into(),
                Vec::new(),
            ));
        }
        let mut order: Vec<String> = Vec::new();
        let mut by: HashMap<String, Vec<Dict>> = HashMap::new();
        for h in hits {
            let p = opt_str(&h, "path");
            if !by.contains_key(&p) {
                order.push(p.clone());
            }
            by.entry(p).or_default().push(h);
        }
        let mut out = vec![format!(
            "{lead}{} recording(s) match; showing {}:",
            order.len(),
            order.len().min(limit)
        )];
        let mut cited = Vec::new();
        for p in order.iter().take(limit) {
            let Some(id) = self.store.media_id(&text(p)).map_err(|e| e.message)? else {
                continue;
            };
            let m = self.media_of(id)?.unwrap_or_default();
            let name = opt_str(&m, "name");
            let lines = &by[p];
            let mut voices: Vec<String> = lines
                .iter()
                .map(|l| opt_str(l, "voice"))
                .filter(|v| !v.is_empty())
                .collect();
            voices.dedup();
            out.push(format!(
                "#{id} {name} · {} · {} · {} · {} matching lines",
                date(at(&m, "dated")),
                hms(seconds(at(&m, "duration"))),
                if voices.is_empty() {
                    "speakers unnamed".into()
                } else {
                    voices.join(", ")
                },
                lines.len()
            ));
            for l in lines.iter().take(4) {
                let who = match opt_str(l, "voice") {
                    v if !v.is_empty() => v,
                    _ => opt_str(l, "speaker"),
                };
                out.push(format!(
                    "   [{}] {who}: {}",
                    hms(seconds(at(l, "t0"))),
                    opt_str(l, "snippet").replace(['[', ']'], "**")
                ));
            }
            cited.push((id, name));
        }
        Ok((out.join("\n"), cited))
    }

    /// A recording's transcript from a time on, a page at a time.
    pub fn read(
        &self,
        id: i64,
        start: Option<f64>,
        max_chars: usize,
    ) -> Result<(String, (i64, String)), String> {
        let Some(m) = self.media_of(id)? else {
            return Err(format!("no recording #{id}"));
        };
        let name = opt_str(&m, "name");
        let voices = self.voices_in(id)?;
        let segs = self.store.segments(&int(id)).map_err(|e| e.message)?;
        let start = start.unwrap_or(0.0);
        let limit = max_chars.clamp(500, 12_000);
        let mut out = vec![format!("#{id} {name}")];
        let mut used = 0;
        let mut any = false;
        for s in segs
            .iter()
            .filter(|s| seconds(at(s, "t0")) + 0.001 >= start)
        {
            let label = opt_str(s, "speaker");
            let who = voices.get(&label).cloned().unwrap_or(label);
            let line = format!(
                "[{}] {who}: {}",
                hms(seconds(at(s, "t0"))),
                opt_str(s, "text")
            );
            if used + line.len() > limit && any {
                let next = hms(seconds(at(s, "t0")));
                out.push(format!(
                    "… continues at [{next}] (read_recording file_id={id} start={next})"
                ));
                break;
            }
            used += line.len() + 1;
            any = true;
            out.push(line);
        }
        if !any {
            return Ok((
                format!(
                    "#{id}: no transcript{}",
                    if start > 0.0 { " after that time" } else { "" }
                ),
                (id, name),
            ));
        }
        Ok((out.join("\n"), (id, name)))
    }

    /// A document's, an email's or a web page's text (ADR-121), from a page on, a part at a time: its name, kind,
    /// language and the names it says first, then its text with each page marked `[x12 p.3]`.
    pub fn read_document(&self, id: i64, page: i64, max_chars: usize) -> Result<String, String> {
        let there = self.rows(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'resource_text'",
            &[],
        )?;
        if there.is_empty() {
            return Err("no documents have been read yet".into());
        }
        let Some(r) = self
            .rows(
                "SELECT id, kind, COALESCE(title, name) AS name, language, pages FROM resources WHERE id = ? \
                 AND media_id IS NULL",
                &[int(id)],
            )?
            .into_iter()
            .next()
        else {
            return Err(format!("no file x{id} (a recording is read with read_recording)"));
        };
        let lang = match opt_str(&r, "language") {
            l if l.is_empty() => "language not known yet".to_string(),
            l => format!("in {} ({l})", fusion_reads::lang::name(&l)),
        };
        let mut out = vec![format!(
            "x{id} {} · {} · {lang}",
            opt_str(&r, "name"),
            opt_str(&r, "kind")
        )];
        let names = self
            .rows(
                "SELECT entity_key, MIN(entity_type) AS type, MIN(quote) AS quote, COUNT(*) AS said FROM \
                 kg_resource_evidence WHERE resource_id = ? GROUP BY entity_key ORDER BY said DESC LIMIT 20",
                &[int(id)],
            )
            .unwrap_or_default();
        if !names.is_empty() {
            let said: Vec<String> = names
                .iter()
                .map(|n| format!("{} ({})", opt_str(n, "quote"), opt_str(n, "type")))
                .collect();
            out.push(format!("names it says: {}", said.join(", ")));
        }
        let limit = max_chars.clamp(500, 12_000);
        let mut used = 0;
        let mut any = false;
        for t in self.rows(
            "SELECT COALESCE(page, 0) AS page, text FROM resource_text WHERE resource_id = ? AND kind IN \
             ('subject', 'page', 'body', 'cell', 'ocr') AND COALESCE(page, 0) >= ? ORDER BY COALESCE(page, 0), id",
            &[int(id), int(page.max(0))],
        )? {
            let p = crate::recordings::seconds(at(&t, "page")) as i64;
            let line = format!("[x{id} p.{p}] {}", opt_str(&t, "text"));
            if used + line.len() > limit && any {
                out.push(format!("… continues at page {p} (read_document file=x{id} page={p})"));
                break;
            }
            used += line.len() + 1;
            any = true;
            out.push(line);
        }
        if !any {
            out.push("no text read in it (from that page on)".into());
        }
        Ok(out.join("\n"))
    }

    /// Facts about one recording: date, length, speakers, the AI notes saved for it.
    pub fn info(&self, id: i64) -> Result<(String, (i64, String)), String> {
        let Some(m) = self.media_of(id)? else {
            return Err(format!("no recording #{id}"));
        };
        let name = opt_str(&m, "name");
        let speakers = self.rows(
            "SELECT sp.label, sp.seconds, v.name AS voice FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id \
             WHERE sp.media_id = ? ORDER BY sp.seconds DESC",
            &[int(id)],
        )?;
        let spk: Vec<String> = speakers
            .iter()
            .map(|s| {
                let who = match opt_str(s, "voice") {
                    v if !v.is_empty() => v,
                    _ => opt_str(s, "label"),
                };
                format!("{who} {:.1} min", seconds(at(s, "seconds")) / 60.0)
            })
            .collect();
        let lines = self.rows(
            "SELECT COUNT(*) AS n FROM segments WHERE media_id = ?",
            &[int(id)],
        )?;
        let notes = self.rows(
            "SELECT title, content FROM ai_docs WHERE media_id = ? ORDER BY created DESC LIMIT 2",
            &[int(id)],
        )?;
        let mut out = vec![
            format!(
                "#{id} {name} · {} · {} · {}",
                date(at(&m, "dated")),
                hms(seconds(at(&m, "duration"))),
                opt_str(&m, "language")
            ),
            format!("folder: {}", opt_str(&m, "dir")),
            format!(
                "speakers: {}",
                if spk.is_empty() {
                    "none indexed".into()
                } else {
                    spk.join(", ")
                }
            ),
            format!(
                "lines: {}",
                lines.first().map(|r| opt_str(r, "n")).unwrap_or_default()
            ),
        ];
        for n in notes {
            let content: String = opt_str(&n, "content").chars().take(3000).collect();
            out.push(format!("AI note '{}':\n{content}", opt_str(&n, "title")));
        }
        Ok((out.join("\n"), (id, name)))
    }

    /// The named voices who speak in these recordings, with how much they speak there.
    pub fn speakers_in(&self, ids: &[i64]) -> Result<String, String> {
        let rows = self.rows(
            "SELECT v.name, COUNT(DISTINCT sp.media_id) AS files, ROUND(SUM(sp.seconds) / 60.0, 1) AS minutes FROM speakers sp \
             JOIN voices v ON v.id = sp.voice_id WHERE COALESCE(v.auto, 0) = 0 AND sp.media_id IN (SELECT value FROM \
             json_each(?)) GROUP BY v.id ORDER BY minutes DESC",
            &[text(&fusion_reads::db::ids_json(ids))],
        )?;
        Ok(if rows.is_empty() {
            "no named voices in these recordings".into()
        } else {
            rows.iter()
                .map(|v| {
                    format!(
                        "{}: {} recordings, {} min",
                        opt_str(v, "name"),
                        opt_str(v, "files"),
                        opt_str(v, "minutes")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    pub fn speakers(&self) -> Result<String, String> {
        let vs = self.store.voices().map_err(|e| e.message)?;
        let named: Vec<String> = vs
            .iter()
            .filter(|v| !at(v, "auto").truthy())
            .map(|v| {
                format!(
                    "{}: {} recordings, {} min",
                    opt_str(v, "name"),
                    opt_str(v, "files"),
                    opt_str(v, "minutes")
                )
            })
            .collect();
        Ok(if named.is_empty() {
            "no named voices yet (speakers are 'Unknown N' until someone names them)".into()
        } else {
            named.join("\n")
        })
    }

    /// Recordings by their facts: newest, oldest, longest, shortest; a language, a year, part of a folder.
    pub fn list(
        &self,
        sort: &str,
        limit: usize,
        language: &str,
        year: &str,
        folder: &str,
        scope: Option<&[i64]>,
    ) -> Result<String, String> {
        let mut sql = "SELECT m.id, COALESCE(NULLIF(m.title, ''), m.name) AS name, m.dated, m.duration, r.language \
                       FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE 1 = 1"
            .to_string();
        let mut args = Vec::new();
        if let Some(ids) = scope {
            sql.push_str(" AND m.id IN (SELECT value FROM json_each(?))");
            args.push(text(&fusion_reads::db::ids_json(ids)));
        }
        if !language.trim().is_empty() {
            sql.push_str(" AND r.language = ?");
            args.push(text(language.trim()));
        }
        if let Ok(y) = year.trim().parse::<i32>() {
            sql.push_str(" AND strftime('%Y', m.dated, 'unixepoch', 'localtime') = ?");
            args.push(text(&format!("{y:04}")));
        }
        if !folder.trim().is_empty() {
            sql.push_str(" AND m.dir LIKE ?");
            args.push(text(&format!("%{}%", folder.trim())));
        }
        sql.push_str(match sort {
            "oldest" => " ORDER BY m.dated ASC",
            "longest" => " ORDER BY m.duration DESC",
            "shortest" => " ORDER BY m.duration ASC",
            _ => " ORDER BY m.dated DESC",
        });
        sql.push_str(" LIMIT ?");
        args.push(int(limit.clamp(1, 50) as i64));
        let rows = self.rows(&sql, &args)?;
        if rows.is_empty() {
            return Ok("no recordings with those facts".into());
        }
        Ok(rows
            .iter()
            .map(|r| {
                format!(
                    "#{} {} · {} · {} · {}",
                    opt_str(r, "id"),
                    opt_str(r, "name"),
                    date(at(r, "dated")),
                    hms(seconds(at(r, "duration"))),
                    opt_str(r, "language")
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    pub fn count(&self) -> Result<i64, String> {
        let r = self.rows("SELECT COUNT(*) AS n FROM media", &[])?;
        Ok(r.first()
            .and_then(|r| fusion_catalogue::store::as_i64(at(r, "n")))
            .unwrap_or(0))
    }

    /// The catalogue's chats (the history the web app lists): a new one, a message, a message replaced.
    pub fn new_chat(&self, title: &str) -> Result<i64, String> {
        self.new_chat_for(title, None, None)
    }

    /// A chat about one recording or one collection (listed with its chats), or neither (Ask's history).
    pub fn new_chat_for(
        &self,
        title: &str,
        media_id: Option<i64>,
        collection_id: Option<i64>,
    ) -> Result<i64, String> {
        let now = now();
        let t: String = title.chars().take(200).collect();
        let opt = |x: Option<i64>| x.map_or(Py::None, int);
        self.store
            .with(|db| {
                let done = db.execute(
                    "INSERT INTO chats(media_id, title, created, updated, collection_id) VALUES (?, ?, ?, ?, ?)",
                    &[opt(media_id), text(&t), Py::Float(now), Py::Float(now), opt(collection_id)],
                )?;
                db.commit()?;
                Ok(done.lastrowid)
            })
            .map_err(|e| e.message)
    }

    /// Whom a chat belongs to: (its recording, its collection); None: no such chat.
    pub fn chat_scope(&self, chat: i64) -> Result<Option<ChatOwner>, String> {
        Ok(self
            .rows(
                "SELECT media_id, collection_id FROM chats WHERE id = ?",
                &[int(chat)],
            )?
            .first()
            .map(|r| {
                (
                    fusion_catalogue::store::as_i64(at(r, "media_id")),
                    fusion_catalogue::store::as_i64(at(r, "collection_id")),
                )
            }))
    }

    /// A collection's conversation: its recordings (brought up to date when it's made by rules).
    pub fn collection_scope(&self, cid: i64) -> Result<crate::finding::Scope, String> {
        let id = fusion_reads::collect::resolve(&self.store, &int(cid)).map_err(|e| e.message)?;
        fusion_reads::collect::ensure_fresh(&self.store, Some(id)).map_err(|e| e.message)?;
        let ids = fusion_reads::collect::member_ids(&self.store, id).map_err(|e| e.message)?;
        let name = self
            .rows("SELECT name FROM collections WHERE id = ?", &[int(id)])?
            .first()
            .map(|r| opt_str(r, "name"))
            .unwrap_or_default();
        let files = fusion_reads::shelf::files(&self.store, id).map_err(|e| e.message)?;
        Ok(
            crate::finding::Scope::new(&format!("the collection \"{name}\""), ids, Some(id), None)
                .with_files(files.iter().map(|f| f.id).collect()),
        )
    }

    /// Which of these files say the words (all of them, else any), the most first, each with the lines that do.
    pub fn files_with(
        &self,
        files: &[i64],
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>, String> {
        let words: Vec<String> = query
            .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’'))
            .filter(|w| !w.is_empty() && !["OR", "AND", "NOT", "NEAR"].contains(w))
            .map(str::to_lowercase)
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        struct Said {
            id: i64,
            name: String,
            has: usize,
            lines: Vec<(usize, String)>,
        }
        let mut found: Vec<Said> = Vec::new();
        for &id in files {
            let name = self.thing_name(id).unwrap_or_default();
            let mut seen = vec![false; words.len()];
            let mut mark = |t: &str| {
                let low = t.to_lowercase();
                let mut n = 0;
                for (i, w) in words.iter().enumerate() {
                    if low.contains(w.as_str()) {
                        seen[i] = true;
                        n += 1;
                    }
                }
                n
            };
            let _ = mark(&name);
            let mut lines: Vec<(usize, String)> = Vec::new();
            for line in fusion_reads::shelf::file_lines(&self.store, id).map_err(|e| e.message)? {
                let n = mark(line.split_once("] ").map_or(line.as_str(), |x| x.1));
                if n > 0 {
                    lines.push((n, line.chars().take(400).collect()));
                }
            }
            let has = seen.iter().filter(|x| **x).count();
            if has > 0 {
                lines.sort_by_key(|l| std::cmp::Reverse(l.0));
                lines.truncate(4);
                found.push(Said {
                    id,
                    name,
                    has,
                    lines,
                });
            }
        }
        if found.iter().any(|f| f.has == words.len()) {
            found.retain(|f| f.has == words.len());
        }
        found.sort_by_key(|f| std::cmp::Reverse(f.has));
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = vec![format!(
            "{} other file(s) match; showing {}:",
            found.len(),
            found.len().min(limit)
        )];
        for f in found.iter().take(limit) {
            out.push(format!("x{} {}", f.id, f.name));
            out.extend(f.lines.iter().map(|l| format!("   {}", l.1)));
        }
        Ok(out)
    }

    /// Everything in a collection that isn't a recording: its files (x ids, read with read_document), then the
    /// people, topics and other things put in it, by name.
    pub fn collection_things(&self, cid: i64, limit: usize) -> Result<String, String> {
        let files = fusion_reads::shelf::files(&self.store, cid).map_err(|e| e.message)?;
        let mut out = Vec::new();
        for f in files.iter().take(limit) {
            out.push(format!(
                "x{} {} · {} · {}",
                f.id,
                f.name,
                f.kind,
                f.day().map_err(|e| e.message)?
            ));
        }
        if files.len() > limit {
            out.push(format!("… and {} more files", files.len() - limit));
        }
        for (target, _) in fusion_reads::shelf::things(&self.store, cid).map_err(|e| e.message)? {
            if let Some(d) =
                fusion_reads::homes::describe(&self.store, &target).map_err(|e| e.message)?
            {
                out.push(format!("{} ({})", opt_str(&d, "name"), opt_str(&d, "kind")));
            }
        }
        if out.is_empty() {
            out.push("only recordings are in it (list_recordings)".into());
        }
        Ok(out.join("\n"))
    }

    /// A recording's conversation: that recording alone.
    pub fn recording_scope(&self, mid: i64) -> Result<crate::finding::Scope, String> {
        let Some(m) = self.media_of(mid)? else {
            return Err(format!("no recording #{mid}"));
        };
        Ok(crate::finding::Scope::new(
            &format!("the recording #{mid} {}", opt_str(&m, "name")),
            vec![mid],
            None,
            Some(mid),
        ))
    }

    /// The people, places and things the graph has heard in reach (None: everywhere).
    pub fn graph_size(&self, scope: Option<&[i64]>) -> Result<i64, String> {
        let r = match scope {
            None => self.rows("SELECT COUNT(*) AS n FROM kg_entities WHERE hidden = 0", &[])?,
            Some(ids) => self.rows(
                "SELECT COUNT(DISTINCT x.entity_id) AS n FROM kg_evidence x WHERE x.entity_id IS NOT NULL AND x.media_id IN \
                 (SELECT value FROM json_each(?))",
                &[text(&fusion_reads::db::ids_json(ids))],
            )?,
        };
        Ok(r.first()
            .and_then(|r| fusion_catalogue::store::as_i64(at(r, "n")))
            .unwrap_or(0))
    }

    pub fn chat_history(&self, chat: i64) -> Result<Vec<(String, String)>, String> {
        Ok(self
            .rows(
                "SELECT role, content FROM chat_messages WHERE chat_id = ? ORDER BY id",
                &[int(chat)],
            )?
            .iter()
            .map(|r| (opt_str(r, "role"), opt_str(r, "content")))
            .collect())
    }

    /// A conversation's messages as they're kept.
    pub(crate) fn said(&self, chat: i64) -> Result<Vec<Said>, String> {
        Ok(self
            .rows(
                "SELECT id, role, content, meta, at FROM chat_messages WHERE chat_id = ? ORDER BY id",
                &[int(chat)],
            )?
            .iter()
            .map(|r| Said {
                id: fusion_catalogue::store::as_i64(at(r, "id")).unwrap_or_default(),
                role: opt_str(r, "role"),
                content: opt_str(r, "content"),
                meta: opt_str(r, "meta"),
                at: seconds(at(r, "at")),
            })
            .collect())
    }

    /// The conversation's messages from `from` on give way to these, in one go. Which question's run each answer is
    /// from, with the number its message has now.
    pub(crate) fn replace_said(
        &self,
        chat: i64,
        from: i64,
        with: &[Said],
    ) -> Result<Vec<(String, i64)>, String> {
        self.store
            .with(|db| {
                db.execute(
                    "DELETE FROM chat_messages WHERE chat_id = ? AND id >= ?",
                    &[int(chat), int(from)],
                )?;
                let mut runs = Vec::new();
                for m in with {
                    let id = db
                        .execute(
                            "INSERT INTO chat_messages(chat_id, role, content, meta, at) VALUES (?, ?, ?, ?, ?)",
                            &[int(chat), text(&m.role), text(&m.content), text(&m.meta), Py::Float(m.at)],
                        )?
                        .lastrowid;
                    let meta: serde_json::Value = serde_json::from_str(&m.meta).unwrap_or_default();
                    if m.role == "assistant"
                        && let Some(run) = meta["run_id"].as_str()
                    {
                        runs.push((run.to_string(), id));
                    }
                }
                db.execute("UPDATE chats SET updated = ? WHERE id = ?", &[Py::Float(now()), int(chat)])?;
                db.commit()?;
                Ok(runs)
            })
            .map_err(|e| e.message)
    }

    /// Add a message (None) or replace one; its id.
    pub fn put_message(
        &self,
        chat: i64,
        id: Option<i64>,
        role: &str,
        content: &str,
        meta: &serde_json::Value,
    ) -> Result<i64, String> {
        let now = now();
        let meta =
            pycompat::json_dumps(&pycompat::from_json(meta), false).unwrap_or_else(|_| "{}".into());
        self.store
            .with(|db| {
                let id = match id {
                    Some(id) => {
                        db.execute(
                            "UPDATE chat_messages SET content = ?, meta = ?, at = ? WHERE id = ?",
                            &[text(content), text(&meta), Py::Float(now), int(id)],
                        )?;
                        id
                    }
                    None => db
                        .execute(
                            "INSERT INTO chat_messages(chat_id, role, content, meta, at) VALUES (?, ?, ?, ?, ?)",
                            &[int(chat), text(role), text(content), text(&meta), Py::Float(now)],
                        )?
                        .lastrowid,
                };
                db.execute("UPDATE chats SET updated = ? WHERE id = ?", &[Py::Float(now), int(chat)])?;
                db.commit()?;
                Ok(id)
            })
            .map_err(|e| e.message)
    }

    /// The recordings among these ids that exist, with their names.
    pub fn names(&self, ids: &[i64]) -> Result<Vec<(i64, String)>, String> {
        let mut out = Vec::new();
        for part in ids.chunks(500) {
            let marks = vec!["?"; part.len()].join(", ");
            let args: Vec<Py> = part.iter().map(|i| int(*i)).collect();
            for r in self.rows(
                &format!(
                    "SELECT id, COALESCE(NULLIF(title, ''), name) AS name FROM media WHERE id IN ({marks}) ORDER BY id"
                ),
                &args,
            )? {
                if let Some(id) = fusion_catalogue::store::as_i64(at(&r, "id")) {
                    out.push((id, opt_str(&r, "name")));
                }
            }
        }
        Ok(out)
    }

    /// A collection of these recordings, added by hand (collect.create, as the Collections page makes
    /// one): its id and its name, made unique ("Name (2)") when another has it.
    pub fn make_collection(
        &self,
        name: &str,
        description: &str,
        ids: &[i64],
    ) -> Result<(i64, String), String> {
        let base: String = name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(72)
            .collect();
        let base = if base.trim().is_empty() {
            "Found by the AI".to_string()
        } else {
            base.trim().to_string()
        };
        let mut name = base.clone();
        let mut n = 2;
        while !self
            .rows(
                "SELECT id FROM collections WHERE name = ? COLLATE NOCASE",
                &[text(&name)],
            )?
            .is_empty()
        {
            name = format!("{base} ({n})");
            n += 1;
        }
        let description: String = description.trim().chars().take(2000).collect();
        let cid = fusion_reads::collect::create(
            &self.store,
            &Py::Str(name.clone()),
            &description,
            &Py::None,
            None,
            ids,
        )
        .map_err(|e| e.message)?;
        Ok((cid, name))
    }

    /// A conversation as it is kept, for exporting it: its title, when it began and was last added to, whom it
    /// belongs to, and its messages in order (role, text, meta as JSON, time). None: no such conversation.
    pub fn chat_for_export(&self, chat: i64) -> Result<Option<crate::export::Kept>, String> {
        let Some(head) = self
            .rows(
                "SELECT id, title, created, updated, media_id, collection_id FROM chats WHERE id = ?",
                &[int(chat)],
            )?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        let messages = self
            .rows(
                "SELECT role, content, meta, at FROM chat_messages WHERE chat_id = ? ORDER BY id",
                &[int(chat)],
            )?
            .iter()
            .map(|r| crate::export::KeptMessage {
                role: opt_str(r, "role"),
                content: opt_str(r, "content"),
                meta: serde_json::from_str(&opt_str(r, "meta")).unwrap_or(serde_json::Value::Null),
                at: seconds(at(r, "at")),
            })
            .collect();
        Ok(Some(crate::export::Kept {
            id: chat,
            title: opt_str(&head, "title"),
            created: seconds(at(&head, "created")),
            updated: seconds(at(&head, "updated")),
            media_id: fusion_catalogue::store::as_i64(at(&head, "media_id")),
            collection_id: fusion_catalogue::store::as_i64(at(&head, "collection_id")),
            messages,
        }))
    }

    /// Every conversation that has a message, newest first (Export all).
    pub fn chat_ids(&self) -> Result<Vec<i64>, String> {
        Ok(self
            .rows(
                "SELECT c.id FROM chats c WHERE EXISTS (SELECT 1 FROM chat_messages x WHERE x.chat_id = c.id) \
                 ORDER BY c.updated DESC, c.id DESC",
                &[],
            )?
            .iter()
            .filter_map(|r| fusion_catalogue::store::as_i64(at(r, "id")))
            .collect())
    }

    /// A saved report's Markdown (None: it was deleted).
    pub fn report_text(&self, id: i64) -> Result<Option<String>, String> {
        Ok(self
            .rows(
                "SELECT content FROM ai_docs WHERE id = ? AND kind = 'report'",
                &[int(id)],
            )?
            .first()
            .map(|r| opt_str(r, "content")))
    }

    /// The catalogue's file at this path, if it has one (a folder file the AI read may also be in the library).
    pub fn media_at(&self, path: &str) -> Result<Option<i64>, String> {
        Ok(self
            .rows("SELECT id FROM media WHERE path = ? LIMIT 1", &[text(path)])?
            .first()
            .and_then(|r| fusion_catalogue::store::as_i64(at(r, "id"))))
    }

    /// A report, saved with the AI notes (catalog.save_doc), so the Ask page's list has it.
    pub fn save_report(
        &self,
        title: &str,
        md: &str,
        question: &str,
        model: &str,
        meta: &serde_json::Value,
    ) -> Result<i64, String> {
        let meta =
            pycompat::json_dumps(&pycompat::from_json(meta), false).unwrap_or_else(|_| "{}".into());
        self.store
            .with(|db| {
                let done = db.execute(
                    "INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created, collection_id, voice) \
                     VALUES (NULL, 'report', ?, '', ?, ?, ?, ?, ?, NULL, NULL)",
                    &[text(title), text(question), text(model), text(md), text(&meta), Py::Float(now())],
                )?;
                db.commit()?;
                Ok(done.lastrowid)
            })
            .map_err(|e| e.message)
    }
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (std::path::PathBuf, Recordings) {
        let dir = std::env::temp_dir().join(format!(
            "fusion-ask-rec-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
        std::fs::copy(src, dir.join("pytts.db")).unwrap();
        let r = Recordings::open(&dir.join("pytts.db").to_string_lossy()).unwrap();
        (dir, r)
    }

    #[test]
    fn searches_reads_and_keeps_chats() {
        let (dir, r) = fixture();
        assert!(r.count().unwrap() > 0);
        let (found, cited) = r.search("party", "", "", "", 5).unwrap();
        assert!(
            found.contains("matching lines") && !cited.is_empty(),
            "{found}"
        );
        let (none, cited0) = r.search("zzzxqq", "", "", "", 5).unwrap();
        assert!(none.starts_with("no matching") && cited0.is_empty());
        let (any, _) = r.search("party zzzxqq", "", "", "", 5).unwrap();
        assert!(any.starts_with("No line has all"), "{any}");
        let id = cited[0].0;
        let (page, _) = r.read(id, None, 600).unwrap();
        assert!(page.contains("continues at"), "{page}");
        assert!(r.info(id).unwrap().0.contains("speakers:"));
        assert!(r.read(999_999, None, 600).is_err());
        assert!(!r.list("newest", 3, "", "", "", None).unwrap().is_empty());
        let one = r.list("newest", 10, "", "", "", Some(&[2])).unwrap();
        assert!(one.starts_with("#2 ") && !one.contains("\n#1 "), "{one}");
        assert!(r.speakers_in(&[2]).unwrap().contains("Ali"));
        assert!(r.graph_size(None).unwrap() > r.graph_size(Some(&[2])).unwrap());
        let chat = r.new_chat_for("About a budget", Some(2), None).unwrap();
        assert_eq!(r.chat_scope(chat).unwrap(), Some((Some(2), None)));
        assert_eq!(r.recording_scope(2).unwrap().ids, vec![2]);
        assert!(r.collection_scope(999).is_err());
        let chat = r.new_chat("When is the launch?").unwrap();
        let m = r
            .put_message(
                chat,
                None,
                "user",
                "When is the launch?",
                &serde_json::json!({"deep": false}),
            )
            .unwrap();
        let a = r
            .put_message(chat, None, "assistant", "draft", &serde_json::json!({}))
            .unwrap();
        r.put_message(
            chat,
            Some(a),
            "assistant",
            "On the 15th [#1 @ 00:00:13].",
            &serde_json::json!({"status": "complete"}),
        )
        .unwrap();
        assert!(m > 0);
        let h = r.chat_history(chat).unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[1].1, "On the 15th [#1 @ 00:00:13].");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn times_as_people_write_them() {
        use serde_json::json;
        assert_eq!(time_of(&json!("00:03:21")), Some(201.0));
        assert_eq!(time_of(&json!("[1:05]")), Some(65.0));
        assert_eq!(time_of(&json!(12.5)), Some(12.5));
        assert_eq!(time_of(&json!("soon")), None);
        assert_eq!(hms(3725.9), "01:02:05");
    }
}
