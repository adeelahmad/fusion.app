//! The index of meanings over the whole archive (the chat's search by meaning). It is a collection's index
//! made for every recording: the same passages, embedded the same way (rag.rs `build_ids`, the embedding
//! model pytts's settings choose), the same rows in `<home>/lancedb/vectors.db` - one set per recording and
//! model. So a recording indexed for a collection is indexed here and the other way round, and searching it
//! by meaning is rag.rs `search_ids` over every recording in reach (all of them, or a conversation's scope).
//! It's built when asked (Settings › Ask), never by itself: an AI provider's embeddings cost money.
//!
//! Beside them, the text found in files (documents' pages, emails, OCR of scans, pictures and keyframes, captions;
//! `fusion_reads::rag_texts`, ADR-075), with the same model: the `text.embed` node keeps each file's as its flow
//! runs, and a build here brings every file's up to date too. A conversation scoped to a collection or a recording
//! searches only the recordings.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{Env, Settings};
use fusion_reads::{rag, rag_texts};
use pycompat::Py;

/// pytts's settings as the index needs them, and where its vectors are.
pub struct Meaning {
    cfg: Settings,
    pub home: PathBuf,
    /// The index searched and built (a model id, ADR-125); None: the one the settings choose.
    index: Option<String>,
}

/// How much of what's in reach is indexed, with which model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Coverage {
    pub model: String,
    /// Recordings with a transcript (not music) in reach.
    pub recordings: usize,
    /// ... of them indexed.
    pub indexed: usize,
    /// Files with text found in them (documents, emails, OCR), in reach (one recording's conversation has none).
    pub files: usize,
    /// ... of them indexed.
    pub files_indexed: usize,
}

impl Coverage {
    /// Whether anything in reach can be searched by meaning.
    pub fn any(&self) -> bool {
        self.indexed > 0 || self.files_indexed > 0
    }
}

impl Meaning {
    pub fn new(cfg: Settings, home: PathBuf) -> Meaning {
        Meaning {
            cfg,
            home,
            index: None,
        }
    }

    /// The same, on another index (a model id kept in `<home>/lancedb/vectors.db`; empty: the one in use).
    #[must_use]
    pub fn with_index(mut self, index: Option<&str>) -> Meaning {
        self.index = index
            .map(str::trim)
            .filter(|i| !i.is_empty())
            .map(str::to_string);
        self
    }

    /// From pytts's settings as they are now.
    pub fn from_env(env: &Env) -> Result<Meaning, String> {
        let cfg = crate::settings::pytts(env)?;
        let home = PathBuf::from(
            fusion_config::settings::Paths::from_env(env)
                .home
                .to_string(),
        );
        Ok(Meaning::new(cfg, home))
    }

    /// The embedding model's id ("fastembed:...", "ai:openai:...", with "+<adapter>" while one is in use), or why
    /// there's none.
    pub fn model(&self) -> Result<String, String> {
        match &self.index {
            Some(i) => Ok(i.clone()),
            None => rag::current_id(&self.cfg, &self.home).map_err(|e| e.message),
        }
    }

    pub fn embedder(&self) -> Result<rag::Embedder, String> {
        rag::Embedder::for_index(&self.cfg, &self.home, self.index.as_deref().unwrap_or(""))
            .map_err(|e| e.message)
    }

    /// This one on another index (empty: the one in use).
    pub fn on_index(&self, index: &str) -> Meaning {
        Meaning::new(self.cfg.clone(), self.home.clone()).with_index(Some(index))
    }

    /// Every index kept, by model id, and which one is in use.
    pub fn indexes(&self) -> Result<(Vec<rag_texts::Index>, String), String> {
        let current = rag::current_id(&self.cfg, &self.home).map_err(|e| e.message)?;
        let mut all = rag_texts::indexes(&self.home).map_err(|e| e.message)?;
        if !all.iter().any(|i| i.model == current) {
            all.insert(
                0,
                rag_texts::Index {
                    model: current.clone(),
                    ..rag_texts::Index::default()
                },
            );
        }
        Ok((all, current))
    }

    /// The recordings in reach that have a transcript and aren't music, in order.
    pub fn candidates(st: &Store, scope: Option<&[i64]>) -> Result<Vec<i64>, String> {
        let (within, args) = match scope {
            Some(ids) => (
                " AND m.id IN (SELECT value FROM json_each(?))",
                vec![Py::Str(fusion_reads::db::ids_json(ids))],
            ),
            None => ("", Vec::new()),
        };
        Ok(st
            .with(|d| {
                d.dicts(
                    &format!(
                        "SELECT m.id FROM media m WHERE EXISTS (SELECT 1 FROM segments s WHERE s.media_id = m.id AND \
                         s.text != '') AND m.id NOT IN {}{within} ORDER BY m.id",
                        fusion_catalogue::MUSIC
                    ),
                    &args,
                )
            })
            .map_err(|e| e.message)?
            .iter()
            .filter_map(|r| fusion_reads::db::i(fusion_reads::db::at(r, "id")))
            .collect())
    }

    /// How much of what's in reach (None: everything) is indexed with the model the settings choose.
    pub fn coverage(&self, st: &Store, scope: Option<&[i64]>) -> Result<Coverage, String> {
        self.coverage_with(st, scope, &[])
    }

    /// The same, with the files a collection has beside its recordings.
    pub fn coverage_with(
        &self,
        st: &Store,
        scope: Option<&[i64]>,
        within: &[i64],
    ) -> Result<Coverage, String> {
        let model = self.model()?;
        let ids = Meaning::candidates(st, scope)?;
        let have: HashSet<i64> = rag::indexed_media(&self.home, &model).map_err(|e| e.message)?;
        let (files, files_indexed) = match scope {
            Some(_) if within.is_empty() => (0, 0),
            Some(_) => {
                rag_texts::coverage_of(st, &self.home, &model, within).map_err(|e| e.message)?
            }
            None => rag_texts::coverage(st, &self.home, &model).map_err(|e| e.message)?,
        };
        Ok(Coverage {
            indexed: ids.iter().filter(|i| have.contains(i)).count(),
            recordings: ids.len(),
            files,
            files_indexed,
            model,
        })
    }

    /// One recording indexed (again only when its lines changed, or with force): whether it was (or was
    /// already up to date), and the passages made.
    pub fn build_one(
        &self,
        st: &Arc<Store>,
        emb: &rag::Embedder,
        id: i64,
        force: bool,
    ) -> Result<(bool, i64), String> {
        let r = rag::build_ids(st, &[id], &self.cfg, emb, None, force).map_err(|e| e.message)?;
        let get = |k: &str| fusion_reads::db::i(fusion_reads::py::get_or_none(&r, k)).unwrap_or(0);
        Ok((get("indexed") > 0, get("passages")))
    }

    /// One file's text indexed (again only when it changed, or with force): whether it was, and the passages made.
    pub fn build_file(
        &self,
        st: &Store,
        emb: &rag::Embedder,
        id: i64,
        force: bool,
    ) -> Result<(bool, i64), String> {
        let o = rag_texts::build_one(st, emb, id, force).map_err(|e| e.message)?;
        Ok((o.made, o.passages as i64))
    }

    pub fn home(&self) -> &Path {
        &self.home
    }
}

/// A build of the whole archive's index, as the settings page follows it.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Building {
    pub running: bool,
    pub model: String,
    /// Recordings and files looked at, of all of them.
    pub done: usize,
    pub total: usize,
    /// ... of them indexed now (the rest were already), and the passages made.
    pub indexed: usize,
    /// Files (documents, emails, OCR) among them, looked at and indexed now.
    pub files_done: usize,
    pub files_indexed: usize,
    pub passages: i64,
    pub error: String,
    pub stopped: bool,
    pub started: f64,
    pub finished: Option<f64>,
}
