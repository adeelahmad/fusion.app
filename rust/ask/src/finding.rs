//! The ways a question finds things in the recordings (the chat's upgrade): their words (the catalogue's
//! full-text search, the Search page's and `pytts search --files`'), their meaning (the index of passages,
//! rag.rs's, over the whole archive or a collection) and the knowledge graph (names, other names and types,
//! the graph's groups; walks through the relations to the recordings and the moments where each is heard).
//! The model picks among them. Each answers in text with the places to cite, [#id @ hh:mm:ss], and only
//! ever sees the conversation's scope (a collection's recordings, or one recording) when it has one.

use std::collections::HashSet;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_reads::graph_walk as GW;
use pycompat::Py;

use crate::meaning::Meaning;
use crate::recordings::{Recordings, date_of, hms, seconds};
use crate::tools::Sources;

/// What a conversation may see (a collection's recordings and files, or one recording); None in the sources: all.
#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    /// How the prompt and the tools name it: `the collection "Budgets"`, `the recording #12 ...`.
    pub name: String,
    /// The recordings, in order.
    pub ids: Vec<i64>,
    /// A collection's other files (documents, emails, web pages, pictures), in order of id.
    pub files: Vec<i64>,
    pub collection_id: Option<i64>,
    pub media_id: Option<i64>,
}

impl Scope {
    pub fn new(
        name: &str,
        mut ids: Vec<i64>,
        collection_id: Option<i64>,
        media_id: Option<i64>,
    ) -> Scope {
        ids.sort_unstable();
        ids.dedup();
        Scope {
            name: name.to_string(),
            ids,
            files: Vec::new(),
            collection_id,
            media_id,
        }
    }

    /// With a collection's other files.
    pub fn with_files(mut self, mut files: Vec<i64>) -> Scope {
        files.sort_unstable();
        files.dedup();
        self.files = files;
        self
    }

    pub fn has_file(&self, id: i64) -> bool {
        self.files.binary_search(&id).is_ok()
    }

    /// "3 recordings and 2 other files".
    pub fn size(&self) -> String {
        let many = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        match (self.ids.len(), self.files.len()) {
            (n, 0) => many(n, "recording"),
            (0, f) => many(f, "file"),
            (n, f) => format!("{} and {}", many(n, "recording"), many(f, "other file")),
        }
    }

    pub fn has(&self, id: i64) -> bool {
        self.ids.binary_search(&id).is_ok()
    }

    /// Why a recording can't be read here.
    pub fn outside(&self, id: i64) -> String {
        format!(
            "#{id} isn't in {}: only its recordings can be read here",
            self.name
        )
    }

    /// Why a file can't be read here.
    pub fn file_outside(&self, id: i64) -> String {
        format!(
            "x{id} isn't in {}: only what's in it can be read here",
            self.name
        )
    }
}

fn ids_of(scope: Option<&Scope>) -> Option<&[i64]> {
    scope.map(|s| &s.ids[..])
}

/// What the prompt says about the ways of searching this question has.
pub fn guide(s: &Sources) -> String {
    let mut ways = Vec::new();
    if s.kinds.words {
        ways.push("search_words finds what was said word for word (names, phrases; filters like speaker:John year:2024 lang:english)");
    }
    if s.meaning.is_some() {
        ways.push("search_meaning finds the passages closest in meaning to a description, whatever words or language they use, in the recordings and in documents, emails and text read from pictures, and the pictures, moments of videos and sounds that show or sound like it (topics, situations, feelings: when the exact words aren't known)");
    }
    if s.graph {
        ways.push("graph_find and graph_walk use the knowledge graph: who and what (people, places, organisations, events, dates), how they connect, and the moments each link is heard");
    }
    if ways.is_empty() {
        return "Find recordings with list_recordings and read them with read_recording.\n".into();
    }
    format!(
        "Ways to search the recordings (pick what fits the question, and combine them): {}. Read the strongest matches with read_recording (a file such as x12 with read_document) before relying on them.\n",
        ways.join("; ")
    )
}

fn get<'a>(v: &'a Py, k: &str) -> &'a Py {
    fusion_reads::py::get_or_none(v, k)
}

fn text(v: &Py) -> String {
    fusion_reads::py::str_or_empty(v)
}

fn list(v: &Py) -> Vec<Py> {
    match v {
        Py::List(items) => items.clone(),
        _ => Vec::new(),
    }
}

/// `html.unescape` of a snippet (its marks as **bold**).
fn unmark(html: &str) -> String {
    let t = html.replace("<mark>", "**").replace("</mark>", "**");
    let mut out = String::with_capacity(t.len());
    let mut rest = t.as_str();
    'next: while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        for (ent, ch) in [
            ("&amp;", "&"),
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&#x27;", "'"),
            ("&#39;", "'"),
        ] {
            if let Some(r) = rest.strip_prefix(ent) {
                out.push_str(ch);
                rest = r;
                continue 'next;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// A recording's name as the lists show it: its title, else its file's name.
fn name_of(r: &Py) -> String {
    let t = get(r, "title");
    if t.truthy() {
        text(t)
    } else {
        text(get(r, "name"))
    }
}

/// The recordings that hold the words (the catalogue's full-text search): each with its best lines and
/// their times. When no recording has all the words of a plain query, those with any of them.
pub fn words(
    rec: &Recordings,
    scope: Option<&Scope>,
    query: &str,
    limit: usize,
) -> Result<String, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("nothing to search for".into());
    }
    let st = rec.store();
    let media_ids = scope.map(|s| {
        if s.ids.is_empty() {
            vec![-1]
        } else {
            s.ids.clone()
        }
    });
    let run = |q: &str| -> Result<Py, String> {
        let mut query = fusion_reads::catalog::Query::new(
            q,
            fusion_reads::catalog::Ask {
                per_page: Some(limit.clamp(1, 50) as i64),
                media_ids: media_ids.clone(),
                ..fusion_reads::catalog::Ask::default()
            },
        );
        fusion_reads::catalog::search(st, &mut query, false, 4).map_err(|e| e.message)
    };
    let mut res = run(q)?;
    let mut lead = String::new();
    let ws: Vec<&str> = q.split_whitespace().collect();
    let plain = ws.len() > 1
        && !["\"", " OR ", " AND ", " NOT ", "NEAR(", ":", "(", " -"]
            .iter()
            .any(|op| q.contains(op));
    if list(get(&res, "results")).is_empty() && plain {
        let any = ws
            .iter()
            .map(|w| format!("\"{}\"*", w.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ");
        res = run(&any)?;
        lead = "No recording has all of those words; those with any of them:\n".into();
    }
    let rows = list(get(&res, "results"));
    // a collection's other files: their text holds the words too
    let files = match scope {
        Some(s) if !s.files.is_empty() => rec.files_with(&s.files, q, limit.clamp(1, 50))?,
        _ => Vec::new(),
    };
    if rows.is_empty() && !files.is_empty() {
        return Ok(files.join("\n"));
    }
    if rows.is_empty() {
        return Ok(
            "no matching recordings. Try other words or spellings (Roman Urdu is spelled many ways), fewer words, or another way of searching"
                .into(),
        );
    }
    let mut out = Vec::new();
    let warning = text(get(&res, "warning"));
    if !warning.is_empty() {
        out.push(format!("(note: {warning})"));
    }
    out.push(format!(
        "{lead}{} recording(s) match; showing {}:",
        text(get(&res, "total")),
        rows.len()
    ));
    for r in &rows {
        let voices: Vec<String> = list(get(r, "voices")).iter().map(text).collect();
        out.push(format!(
            "#{} {} · {} · {} · {} · {} matching lines",
            text(get(r, "id")),
            name_of(r),
            date_of(get(r, "dated")),
            hms(seconds(get(r, "duration"))),
            if voices.is_empty() {
                "speakers unnamed".to_string()
            } else {
                voices.join(", ")
            },
            match get(r, "hits") {
                Py::None => "some".to_string(),
                n => text(n),
            }
        ));
        for sn in list(get(r, "snippets")) {
            let who = text(get(&sn, "speaker"));
            out.push(format!(
                "   [{}] {}{}",
                hms(seconds(get(&sn, "t0"))),
                if who.is_empty() {
                    String::new()
                } else {
                    format!("{who}: ")
                },
                unmark(&text(get(&sn, "html")))
            ));
        }
    }
    out.extend(files);
    Ok(out.join("\n"))
}

/// The passages closest in meaning to what's described (the index of meanings), with their recording and
/// times; says how much of what's in reach is indexed.
pub fn meaning(
    rec: &Recordings,
    m: &Meaning,
    scope: Option<&Scope>,
    query: &str,
    limit: usize,
) -> Result<String, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("describe what to look for".into());
    }
    let st = rec.store();
    let cov = m.coverage_with(st, ids_of(scope), scope.map_or(&[], |s| &s.files))?;
    // pictures, moments of videos and sounds, read by EmbeddingGemma 2 (ADR-136)
    let seen = media_lines(st, m, scope, q, limit.clamp(1, 20))?;
    if !cov.any() && !seen.is_empty() {
        return Ok(seen.join("\n"));
    }
    if !cov.any() {
        return Ok("nothing here is indexed by meaning yet (Settings › Ask › Search by meaning builds it): search by words or the graph".into());
    }
    let limit = limit.clamp(1, 20);
    let emb = m.embedder()?;
    // the recordings' passages and the files' (documents, emails, OCR), best first together
    let recs = if cov.indexed > 0 {
        list(
            &fusion_reads::rag::search_ids(st, ids_of(scope), &emb, q, limit, 2)
                .map_err(|e| e.message)?,
        )
    } else {
        Vec::new()
    };
    let files = if cov.files_indexed > 0 {
        let only: Option<HashSet<i64>> = scope.map(|s| s.files.iter().copied().collect());
        fusion_reads::rag_texts::search_in(st, &emb, q, only.as_ref(), limit, 2)
            .map_err(|e| e.message)?
    } else {
        Vec::new()
    };
    let mut partly = Vec::new();
    if cov.indexed < cov.recordings {
        partly.push(format!(
            "{} of the {} recordings",
            cov.indexed, cov.recordings
        ));
    }
    if cov.files_indexed < cov.files {
        partly.push(format!(
            "{} of the {} files with text",
            cov.files_indexed, cov.files
        ));
    }
    let partly = if partly.is_empty() {
        String::new()
    } else {
        format!(
            "; {} are indexed by meaning, find the others by words or the graph",
            partly.join(" and ")
        )
    };
    enum Found<'a> {
        Rec(&'a Py),
        File(&'a fusion_reads::rag_texts::Hit),
    }
    let score = |f: &Found<'_>| match f {
        Found::Rec(h) => fusion_reads::py::number(get(h, "score")).unwrap_or(0.0),
        Found::File(h) => h.score,
    };
    let mut all: Vec<Found<'_>> = recs
        .iter()
        .map(Found::Rec)
        .chain(files.iter().map(Found::File))
        .collect();
    all.sort_by(|a, b| score(b).total_cmp(&score(a)));
    all.truncate(limit);
    if all.is_empty() && seen.is_empty() {
        return Ok(format!("nothing close in meaning{partly}"));
    }
    let mut out = vec![format!(
        "{} passage(s), the closest in meaning first{partly}:",
        all.len()
    )];
    for f in &all {
        let body = match f {
            Found::Rec(h) => {
                let t0 = seconds(get(h, "t0"));
                let t1 = seconds(get(h, "t1"));
                out.push(format!(
                    "#{} {} · {} · [{}-{}] · closeness {}",
                    text(get(h, "media_id")),
                    name_of(h),
                    date_of(get(h, "dated")),
                    hms(t0),
                    hms(t1),
                    text(get(h, "score"))
                ));
                text(get(h, "text"))
            }
            Found::File(h) => {
                let name = if h.title.is_empty() {
                    &h.name
                } else {
                    &h.title
                };
                let dated = h.dated.map_or(Py::None, Py::Float);
                out.push(format!(
                    "x{} {} ({}{}) · {} · closeness {} · cite as {}",
                    h.resource_id,
                    name,
                    h.kind,
                    if h.kinds.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", h.kinds)
                    },
                    date_of(&dated),
                    h.score,
                    h.cite()
                ));
                h.text.clone()
            }
        };
        let body: String = body.chars().take(900).collect();
        for line in body.lines() {
            out.push(format!("   {line}"));
        }
    }
    out.extend(seen.iter().cloned());
    if !files.is_empty() || !seen.is_empty() {
        out.push("(x<id> is a file: resource_info opens it)".into());
    }
    Ok(out.join("\n"))
}

/// The pictures, moments of videos and sounds closest in meaning, a line each under their own headings (their closeness
/// isn't on the passages' scale). None: nothing of the kind has been read.
fn media_lines(
    st: &Arc<Store>,
    m: &Meaning,
    scope: Option<&Scope>,
    q: &str,
    limit: usize,
) -> Result<Vec<String>, String> {
    use fusion_reads::rag_media::{self, Kind};
    let emb = m.embedder()?;
    let model = rag_media::model_for(&emb.id);
    let counts = rag_media::counts(&m.home, &model).map_err(|e| e.message)?;
    if counts.values().all(|n| *n == 0) {
        return Ok(Vec::new());
    }
    let only: Option<HashSet<i64>> = match ids_of(scope) {
        None => None,
        Some(ids) => Some(
            fusion_reads::db::all(
                st,
                "SELECT id FROM resources WHERE media_id IN (SELECT value FROM json_each(?))",
                &[Py::Str(fusion_reads::db::ids_json(ids))],
            )
            .map_err(|e| e.message)?
            .iter()
            .filter_map(|r| fusion_reads::db::i(fusion_reads::db::at(r, "id")))
            .chain(scope.iter().flat_map(|s| s.files.iter().copied()))
            .collect(),
        ),
    };
    let qv = emb
        .of_index(&model)
        .embed_query(&[q.to_string()])
        .map_err(|e| e.message)?
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (kind, heading) in [
        (Kind::Picture, "Pictures, the closest first:"),
        (
            Kind::Video,
            "Moments of videos, by what they show, the closest first:",
        ),
        (
            Kind::Sound,
            "Stretches of sound, by what is heard, the closest first:",
        ),
    ] {
        let hits = rag_media::search(
            st,
            &m.home,
            &model,
            &qv,
            kind,
            only.as_ref(),
            limit.min(5),
            1,
        )
        .map_err(|e| e.message)?;
        if hits.is_empty() {
            continue;
        }
        out.push(heading.into());
        for h in hits {
            let recording = h.media_id.map_or(String::new(), |id| format!(" (#{id})"));
            let when = match (h.t0, h.t1) {
                (Some(a), Some(b)) => format!(" · [{}-{}]", hms(a), hms(b)),
                _ => String::new(),
            };
            out.push(format!(
                "x{}{recording} {}{when} · {} · closeness {}",
                h.resource_id,
                if h.title.is_empty() {
                    &h.name
                } else {
                    &h.title
                },
                date_of(&h.dated.map_or(Py::None, Py::Float)),
                h.score
            ));
        }
    }
    Ok(out)
}

/// People, places, things and groups of the knowledge graph by name, other name or type.
pub fn graph_find(
    rec: &Recordings,
    scope: Option<&Scope>,
    name: &str,
    typ: &str,
    limit: usize,
) -> Result<String, String> {
    if name.trim().is_empty() && typ.trim().is_empty() {
        return Err(
            "give a name, or a type (Person, Location, Organization, Event, Date...)".into(),
        );
    }
    let hits = GW::find(rec.store(), name, typ, ids_of(scope), limit.clamp(1, 30))
        .map_err(|e| e.message)?;
    if hits.is_empty() {
        return Ok(format!(
            "nothing in the graph{} by that name or type (try part of the name, another spelling, or search_words)",
            scope.map(|s| format!(" of {}", s.name)).unwrap_or_default()
        ));
    }
    Ok(format!(
        "{}\n(graph_walk from=<id> follows one to its relations, recordings and moments)",
        GW::found_text(&hits)
    ))
}

/// A walk from a node through its relations to the recordings and moments where each is heard; with `to`,
/// the chain of relations that joins two.
pub fn graph_walk(
    rec: &Recordings,
    scope: Option<&Scope>,
    from: &str,
    to: &str,
    hops: usize,
) -> Result<String, String> {
    let from = from.trim();
    if from.is_empty() {
        return Err("from: a node id from graph_find (e12, v3, g5) or a name".into());
    }
    let st = rec.store();
    let within = scope.map(|s| format!(" in {}", s.name)).unwrap_or_default();
    if !to.trim().is_empty() {
        return Ok(
            match GW::path(st, from, to.trim(), ids_of(scope), 4).map_err(|e| e.message)? {
                Some(links) => GW::path_text(from, &links),
                None => format!(
                    "no chain of relations{within} joins {from} and {}",
                    to.trim()
                ),
            },
        );
    }
    Ok(
        match GW::walk(st, from, hops.clamp(1, 3), ids_of(scope), 2, 24).map_err(|e| e.message)? {
            Some(w) => GW::walk_text(&w),
            None => format!("nothing called {from}{within} (graph_find finds ids)"),
        },
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;

    /// A bag of words in 64 dimensions: texts that share words are close (a stand-in for the embedding model).
    pub(crate) fn fake_embed(
        model: &str,
        _cache: &std::path::Path,
        texts: &[String],
    ) -> Option<Result<Vec<Vec<f32>>, String>> {
        fusion_reads::rag::BUILT_IN.contains(&model).then(|| {
            Ok(texts
                .iter()
                .map(|t| {
                    // what EmbeddingGemma is told a text is (a query or a document) isn't its words
                    let t = ["task: search result | query: ", "title: none | text: "]
                        .iter()
                        .find_map(|p| t.strip_prefix(p))
                        .unwrap_or(t);
                    let mut v = vec![0f32; 64];
                    for w in t.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
                        if w.chars().count() < 3 {
                            continue;
                        }
                        let h = w.bytes().fold(2166136261u32, |h, b| {
                            (h ^ u32::from(b)).wrapping_mul(16777619)
                        });
                        v[(h % 64) as usize] += 1.0;
                    }
                    v[63] += 0.01;
                    v
                })
                .collect())
        })
    }

    /// A copy of the 30-minute recording's catalogue (full3.db), with a second recording added (some of
    /// the same lines again), its graph built by rules, in a home of its own.
    pub(crate) struct Copy {
        pub dir: std::path::PathBuf,
        pub rec: Arc<Recordings>,
    }

    impl Drop for Copy {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// (None where that catalogue isn't: PYTTS_TEST_CATALOGUE names another; the end-to-end tests use the
    /// fixture's, which is always there.)
    pub(crate) fn copy() -> Option<Copy> {
        let src = fusion_config::brand::var("TEST_CATALOGUE")
            .unwrap_or_else(|| "/home/claude/scratch/e2e/home/full3.db".into());
        if !std::path::Path::new(&src).is_file() {
            eprintln!("skipped: no transcribed catalogue at {src} (set PYTTS_TEST_CATALOGUE)");
            return None;
        }
        let dir = std::env::temp_dir().join(format!(
            "fusion-ask-find-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap_or_else(|e| panic!("{e}"));
        let db = dir.join("home/pytts.db");
        std::fs::copy(&src, &db).unwrap_or_else(|e| panic!("{src}: {e}"));
        let rec = Recordings::open(&db.to_string_lossy()).unwrap_or_else(|e| panic!("{e}"));
        rec.store()
            .with(|d| {
                d.execute(
                    "INSERT INTO media(id, path, name, ext, dir, duration, first_seen, updated) VALUES \
                     (2, '/rec/two.m4a', 'two.m4a', '.m4a', '/rec', 600, 1, 1)",
                    &[],
                )?;
                d.execute(
                    "INSERT INTO segments(media_id, idx, t0, t1, speaker, text) SELECT 2, idx, t0, t1, speaker, \
                     'Again: ' || text FROM segments WHERE media_id = 1 AND idx BETWEEN 150 AND 160",
                    &[],
                )?;
                d.commit()
            })
            .unwrap_or_else(|e| panic!("{}", e.message));
        fusion_reads::graph_build::catch_up(rec.store(), None, 25, Some(vec![1, 2]), true, None)
            .unwrap_or_else(|e| panic!("{}: {}", e.kind, e.message));
        Some(Copy {
            dir,
            rec: Arc::new(rec),
        })
    }

    pub(crate) fn meaning_here(home: &std::path::Path) -> Meaning {
        fusion_reads::rag::set_local_embed(fake_embed);
        let mut cfg = fusion_config::Settings::defaults(&fusion_config::settings::PATHS);
        cfg.set("embed_provider", Py::Str("fastembed".into()));
        cfg.set("embed_model", Py::Str(String::new()));
        Meaning::new(cfg, home.to_path_buf())
    }

    #[test]
    fn words_find_lines_with_their_times_in_scope() {
        let Some(c) = copy() else { return };
        let out = words(&c.rec, None, "Alice fan", 5).unwrap();
        assert!(
            out.contains("#1 rec.m4a") && out.contains("[00:14:"),
            "{out}"
        );
        // the second recording says it too, but a scope of #1 alone doesn't see it
        let both = words(&c.rec, None, "Dear queer", 5).unwrap();
        assert!(
            both.contains("#1 ") && both.contains("#2 two.m4a"),
            "{both}"
        );
        let one = Scope::new("the collection \"One\"", vec![1], Some(9), None);
        let scoped = words(&c.rec, Some(&one), "Dear queer", 5).unwrap();
        assert!(
            scoped.contains("#1 ") && !scoped.contains("#2 "),
            "{scoped}"
        );
        let none = words(&c.rec, None, "zzqxv", 5).unwrap();
        assert!(none.starts_with("no matching"), "{none}");
        let any = words(&c.rec, None, "Hawkeye zzqxv", 5).unwrap();
        assert!(any.starts_with("No recording has all"), "{any}");
        assert!(words(&c.rec, None, "  ", 5).is_err());
    }

    #[test]
    fn meaning_finds_passages_once_they_are_indexed() {
        let Some(c) = copy() else { return };
        let m = meaning_here(&c.dir.join("home"));
        let st = c.rec.store();
        assert_eq!(m.coverage(st, None).unwrap().indexed, 0);
        let before = meaning(&c.rec, &m, None, "the white rabbit with gloves", 3).unwrap();
        assert!(before.starts_with("nothing here is indexed"), "{before}");
        let emb = m.embedder().unwrap();
        m.build_one(st, &emb, 1, false).unwrap();
        let cov = m.coverage(st, None).unwrap();
        assert_eq!((cov.indexed, cov.recordings), (1, 2));
        let out = meaning(
            &c.rec,
            &m,
            None,
            "the white rabbit with kid gloves and a fan",
            3,
        )
        .unwrap();
        assert!(out.contains("1 of the 2 recordings are indexed"), "{out}");
        assert!(
            out.contains("#1 rec.m4a") && out.to_lowercase().contains("rabbit"),
            "{out}"
        );
        // a scope that holds only what isn't indexed finds nothing by meaning
        let two = Scope::new("the recording #2 two.m4a", vec![2], None, Some(2));
        let none = meaning(&c.rec, &m, Some(&two), "rabbit", 3).unwrap();
        assert!(none.starts_with("nothing here is indexed"), "{none}");
        m.build_one(st, &emb, 2, false).unwrap();
        let scoped = meaning(&c.rec, &m, Some(&two), "goddess dance", 3).unwrap();
        assert!(
            scoped.contains("#2 two.m4a") && !scoped.contains("#1 "),
            "{scoped}"
        );
    }

    /// A new, empty catalogue with two files' text (an email, a scanned PDF's OCR) as fusion-resources keeps it.
    fn files_only() -> (std::path::PathBuf, Arc<Recordings>) {
        let dir = std::env::temp_dir().join(format!(
            "fusion-ask-files-{}-{}",
            std::process::id(),
            fastrand::u32(..)
        ));
        std::fs::create_dir_all(dir.join("home")).unwrap_or_else(|e| panic!("{e}"));
        let db = dir.join("home/pytts.db");
        let rec = Recordings::open(&db.to_string_lossy()).unwrap_or_else(|e| panic!("{e}"));
        rec.store()
            .with(|d| {
                d.executescript(
                    "CREATE TABLE IF NOT EXISTS resources (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, media_id INTEGER, \
                     name TEXT, title TEXT, dated REAL, state TEXT NOT NULL DEFAULT 'ok'); \
                     CREATE TABLE IF NOT EXISTS resource_text (id INTEGER PRIMARY KEY, resource_id INTEGER NOT NULL, \
                     derivative_id INTEGER, kind TEXT NOT NULL, t0 REAL, page INTEGER, lang TEXT, text TEXT NOT NULL); \
                     INSERT INTO resources(id, kind, name, title) VALUES (7, 'email', 'rent.eml', 'Late rent'), \
                     (8, 'document', 'lease.pdf', NULL), (9, 'document', 'gone.pdf', NULL); \
                     UPDATE resources SET state = 'gone' WHERE id = 9; \
                     INSERT INTO resource_text(resource_id, kind, page, text) VALUES \
                     (7, 'subject', NULL, 'Late rent'), (7, 'body', NULL, 'The landlord wants the rent paid by Friday'), \
                     (8, 'ocr', 3, 'Penalty clause: the tenant pays a penalty for every late payment'), \
                     (8, 'label', 3, 'zebra'), (9, 'page', 1, 'penalty clause again');",
                )?;
                d.commit()
            })
            .unwrap_or_else(|e| panic!("{}", e.message));
        (dir, Arc::new(rec))
    }

    #[test]
    fn meaning_finds_files_text_beside_the_recordings() {
        let (dir, rec) = files_only();
        let m = meaning_here(&dir.join("home"));
        let st = rec.store();
        let cov = m.coverage(st, None).unwrap();
        assert_eq!((cov.files, cov.files_indexed, cov.any()), (2, 0, false));
        let before = meaning(&rec, &m, None, "penalty for late payment", 3).unwrap();
        assert!(before.starts_with("nothing here is indexed"), "{before}");
        let emb = m.embedder().unwrap();
        assert!(m.build_file(st, &emb, 8, false).unwrap().0);
        // unchanged text isn't embedded again
        assert!(!m.build_file(st, &emb, 8, false).unwrap().0);
        let cov = m.coverage(st, None).unwrap();
        assert_eq!((cov.files, cov.files_indexed, cov.any()), (2, 1, true));
        let out = meaning(&rec, &m, None, "penalty for late payment", 3).unwrap();
        assert!(out.contains("1 of the 2 files with text"), "{out}");
        assert!(
            out.contains("x8 lease.pdf (document: ocr)") && out.contains("[x8 p.3]"),
            "{out}"
        );
        assert!(!out.contains("zebra"), "labels are words only: {out}");
        // the email too, once indexed; the stale list follows what's done
        assert_eq!(fusion_reads::rag_texts::stale(st, &emb).unwrap(), vec![7]);
        m.build_file(st, &emb, 7, false).unwrap();
        assert!(fusion_reads::rag_texts::stale(st, &emb).unwrap().is_empty());
        let out = meaning(&rec, &m, None, "landlord wants the rent paid", 2).unwrap();
        assert!(
            out.lines()
                .nth(1)
                .is_some_and(|l| l.starts_with("x7 Late rent (email: subject,body)")),
            "{out}"
        );
        // a collection's scope sees its own files, and no others
        let two = Scope::new("the collection \"Home\"", vec![], Some(1), None).with_files(vec![8]);
        let scoped = meaning(&rec, &m, Some(&two), "landlord wants the rent paid", 4).unwrap();
        assert!(
            scoped.contains("x8 lease.pdf") && !scoped.contains("x7 "),
            "{scoped}"
        );
        // their words too: all of them, else any, and only its own files
        let said = words(&rec, Some(&two), "late penalty", 5).unwrap();
        assert!(
            said.contains("x8 lease.pdf") && said.contains("[x8 p.3] Penalty clause"),
            "{said}"
        );
        assert!(
            words(&rec, Some(&two), "landlord", 5)
                .unwrap()
                .starts_with("no matching")
        );
        assert_eq!(two.size(), "1 file");
        // a scope of recordings doesn't see files
        let one = Scope::new("the recording #1", vec![1], None, Some(1));
        let scoped = meaning(&rec, &m, Some(&one), "landlord", 2).unwrap();
        assert!(scoped.starts_with("nothing here is indexed"), "{scoped}");
        // a file's text changed: embedded again
        st.with(|d| {
            d.execute("UPDATE resource_text SET text = 'The landlord forgave the rent' WHERE kind = 'body'", &[])?;
            d.commit()
        })
        .unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(fusion_reads::rag_texts::stale(st, &emb).unwrap(), vec![7]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Indexes of two models kept side by side (ADR-125): EmbeddingGemma 2 in use, the MiniLM index of before
    /// still searched when asked for, and removed only when asked.
    #[test]
    fn indexes_of_two_models_are_kept_side_by_side() {
        let (dir, rec) = files_only();
        let home = dir.join("home");
        let m = meaning_here(&home);
        let st = rec.store();
        let gemma = format!("fastembed:{}", fusion_reads::rag::GEMMA);
        let minilm = format!("fastembed:{}", fusion_reads::rag::MINILM);
        assert_eq!(m.model().unwrap(), gemma);
        // the index of before: made with MiniLM
        let old = m.on_index(&minilm);
        let emb = old.embedder().unwrap();
        old.build_file(st, &emb, 8, false).unwrap();
        // the one in use: EmbeddingGemma 2
        let emb = m.embedder().unwrap();
        m.build_file(st, &emb, 8, false).unwrap();
        m.build_file(st, &emb, 7, false).unwrap();
        let (all, current) = m.indexes().unwrap();
        assert_eq!(current, gemma);
        let files: Vec<(String, usize)> = all.iter().map(|i| (i.model.clone(), i.files)).collect();
        assert!(
            files.contains(&(gemma.clone(), 2)) && files.contains(&(minilm.clone(), 1)),
            "{files:?}"
        );
        // search picks the index: the old one has only the lease
        let out = meaning(&rec, &old, None, "landlord wants the rent paid", 2).unwrap();
        assert!(out.contains("x8 ") && !out.contains("x7 "), "{out}");
        let out = meaning(&rec, &m, None, "landlord wants the rent paid", 2).unwrap();
        assert!(out.contains("x7 "), "{out}");
        // removing the old index leaves the one in use
        fusion_reads::rag_texts::remove_index(st, &home, &minilm).unwrap();
        let (all, _) = m.indexes().unwrap();
        assert_eq!(
            all.iter().map(|i| i.model.as_str()).collect::<Vec<_>>(),
            [gemma.as_str()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_graph_is_found_and_walked_to_moments() {
        let Some(c) = copy() else { return };
        let found = graph_find(&c.rec, None, "Alice", "", 5).unwrap();
        assert!(found.contains("Alice"), "{found}");
        let id = found
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        let walk = graph_walk(&c.rec, None, &id, "", 2).unwrap();
        assert!(walk.contains("[#1 @ 00:"), "{walk}");
        assert!(walk.contains("source recordings: [#1]"), "{walk}");
        // by name too, and only within a scope
        assert!(
            graph_walk(&c.rec, None, "Alice", "", 1)
                .unwrap()
                .contains("[#1 @")
        );
        let two = Scope::new("the recording #2 two.m4a", vec![2], None, Some(2));
        let scoped = graph_walk(&c.rec, Some(&two), "Alice", "", 1).unwrap();
        assert!(!scoped.contains("[#1 "), "{scoped}");
        let types = graph_find(&c.rec, None, "", "Person", 10).unwrap();
        assert!(types.contains("(Person)"), "{types}");
        assert!(graph_find(&c.rec, None, "", "", 5).is_err());
        assert!(
            graph_walk(&c.rec, None, "e999999", "", 1)
                .unwrap()
                .starts_with("nothing called")
        );
    }
}
