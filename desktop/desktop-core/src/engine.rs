//! The one object the app talks to: a store plus (optionally) an embedder.
//!
//! [`Engine`] ties the parts together: it opens the store ([`Backend`]), loads the embedder
//! when there is one, keeps the live [`Config`], and offers ingest (text, files, folders, with
//! a crash-safe journal and a cancel switch), search, AI answers (feature `ai`), backups and
//! restores. The Tauri service and the worker process call nothing else in this crate for
//! documents. Every method takes `&self`, so one `Arc<Engine>` serves every thread.
//!
//! # Example
//!
//! ```
//! use desktop_core::{Backend, Config, Engine, EngineOptions};
//!
//! # let dir = std::env::temp_dir().join(format!("desktop-core-engine-{}", std::process::id()));
//! # let _ = std::fs::remove_dir_all(&dir);
//! let opts = EngineOptions { data_dir: dir.clone(), backend: Backend::File, embeddings: false, config: Config::default(), app_name: None };
//! let engine = Engine::open(&opts, &mut |step| println!("{step}"))?;
//! engine.ingest_text("cats.md", "The cat sat on the mat.")?;
//! assert_eq!(engine.status()?.chunks, 1);
//! assert_eq!(engine.search("cat", 5)?[0].source, "cats.md");
//! engine.remove_source("cats.md")?;
//! assert_eq!(engine.status()?.chunks, 0);
//! # let _ = std::fs::remove_dir_all(&dir);
//! # Ok::<(), desktop_core::Error>(())
//! ```

use crate::chunk::{chunks_from_text_with, Chunking};
use crate::config::{Config, SearchConfig};
use crate::store::{FileStore, Hit, Store};
use crate::{Chunk, Embedder, Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};

/// Where chunks are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// One JSON file in the data folder (`FileStore`); no setup, fine for tens of thousands of chunks.
    #[default]
    File,
    /// Embedded Postgres with pgvector (feature `postgres`).
    Postgres,
}

/// What [`Engine::open`] needs: the data folder, the store, the model switch and the config.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct EngineOptions {
    /// Private folder for the store, the database and the model cache.
    pub data_dir: PathBuf,
    /// The store to open.
    #[serde(default)]
    pub backend: Backend,
    /// Use the local model when it is built in (feature `embed`).
    #[serde(default = "yes")]
    pub embeddings: bool,
    /// Search, ingest and watch settings.
    #[serde(default)]
    pub config: Config,
    /// Names the default drop folder (`<Documents>/<app_name> Inbox`).
    #[serde(default)]
    pub app_name: Option<String>,
}

fn yes() -> bool {
    true
}

/// A snapshot of the engine for the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Status {
    /// `file` or `postgres`.
    pub backend: String,
    /// The embedding model in use, or `None` for keyword-only search.
    pub embedder: Option<String>,
    /// Chunks in the store.
    pub chunks: usize,
    /// The data folder, for display.
    pub data_dir: String,
    /// Something the user should know about the store (an old Postgres still running after
    /// an upgrade that is off or failed), shown beside the status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// The store, the optional embedder and the live config, behind one thread-safe object.
///
/// Share it with `Arc<Engine>`: every method takes `&self`.
pub struct Engine {
    store: Box<dyn Store>,
    embedder: Option<Box<dyn Embedder>>,
    data_dir: PathBuf,
    config: RwLock<Config>,
    journal: crate::jobs::Journal,
    /// Set by `cancel_ingest`: workers stop after their current file.
    cancel: AtomicBool,
}

/// What `ingest_paths` did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct IngestReport {
    /// Files ingested.
    pub files: usize,
    /// Chunks added.
    pub chunks: usize,
    /// Files left out, with the reason (type, size).
    pub skipped: Vec<String>,
    /// Files that failed, with the error.
    pub errors: Vec<String>,
    /// Stopped by `cancel_ingest` (the rest stays in the journal for the next start).
    #[serde(default)]
    pub cancelled: bool,
}

impl Engine {
    /// Open the store and load the model. The first call downloads what is missing (the
    /// model, and Postgres with pgvector), so run it off the UI thread.
    pub fn open(opts: &EngineOptions, progress: &mut dyn FnMut(&str)) -> Result<Self> {
        crate::net::configure(opts.config.net.clone());
        progress("Opening the store");
        let store = open_store(opts, progress)?;
        let embedder = if opts.embeddings {
            load_embedder(&opts.data_dir.join("models"), opts.config.resources.onnx_provider, progress)?
        } else {
            None
        };
        let engine = Self::with_parts(store, embedder, &opts.data_dir, progress)?;
        engine.configure(opts.config.clone())?;
        Ok(engine)
    }

    /// Build from parts (tests use their own embedder). Chunks stored with another model
    /// are embedded again with this one.
    pub fn with_parts(
        store: Box<dyn Store>,
        embedder: Option<Box<dyn Embedder>>,
        data_dir: &Path,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Self> {
        let engine = Self {
            store,
            embedder,
            data_dir: data_dir.to_path_buf(),
            config: RwLock::new(Config::default()),
            journal: crate::jobs::Journal::new(data_dir),
            cancel: AtomicBool::new(false),
        };
        let want = engine.embedder.as_ref().map(|e| e.name());
        if engine.store.embedder()? != want {
            let chunks = engine.store.all()?;
            if !chunks.is_empty() {
                progress(&format!("Re-indexing {} chunks for the new model", chunks.len()));
            }
            engine.store.clear()?;
            engine.store.set_embedder(want.as_deref())?;
            engine.add(&chunks)?;
        }
        Ok(engine)
    }

    /// The private data folder the engine was opened on.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Run the plugins' ingest hooks (feature `plugins`; nothing without it).
    fn plugin_hooks(&self, source: &str, chunks: &mut Vec<Chunk>) -> Result<()> {
        let _ = (source, chunks);
        Ok(())
    }

    /// Store kind, model and chunk count.
    pub fn status(&self) -> Result<Status> {
        Ok(Status {
            backend: self.store.kind().into(),
            embedder: self.embedder.as_ref().map(|e| e.name()),
            chunks: self.store.count()?,
            data_dir: self.data_dir.to_string_lossy().into_owned(),
            notice: self.store.notice(),
        })
    }

    /// Apply new settings (validated first). Takes effect for the next ingest or search.
    pub fn configure(&self, config: Config) -> Result<()> {
        let config = config.validated();
        self.store.configure(&config)?;
        crate::net::configure(config.net.clone());
        *self.config.write().map_err(|_| Error::Store("lock poisoned".into()))? = config;
        Ok(())
    }

    /// A copy of the config in force.
    pub fn config(&self) -> Config {
        self.config.read().map(|c| c.clone()).unwrap_or_default()
    }

    /// The index changed: cached answers no longer hold.
    fn changed(&self) {}

    /// The embedding batch for one writer, under the memory budget.
    fn embed_batch(&self) -> usize {
        let cfg = self.config();
        let free = if cfg.resources.memory_budget_mb > 0 { crate::governor::free_memory_mb() } else { None };
        cfg.resources.plan(1, cfg.ingest.embed_batch, free).embed_batch
    }

    fn add(&self, chunks: &[Chunk]) -> Result<usize> {
        self.changed();
        let batch = self.embed_batch();
        // Re-embedding keeps where a chunk came from but records the new model.
        let model = self.model_name();
        let chunks: Vec<Chunk> = chunks
            .iter()
            .cloned()
            .map(|mut c| {
                if let Some(p) = c.prov.as_mut() {
                    p.model.clone_from(&model);
                }
                c
            })
            .collect();
        let mut added = 0;
        for batch in chunks.chunks(batch) {
            let vectors = match &self.embedder {
                Some(e) => Some(e.embed_documents(&batch.iter().map(|c| c.text.clone()).collect::<Vec<_>>())?),
                None => None,
            };
            added += self.store.add(batch, vectors.as_deref())?;
        }
        Ok(added)
    }

    /// Replace everything stored under `source` with these chunks.
    pub fn ingest_chunks(&self, source: &str, chunks: &[Chunk]) -> Result<usize> {
        self.store.remove_source(source)?;
        self.add(chunks)
    }

    /// Chunk `text`, embed it and store it under `source`, replacing what `source` had.
    /// Returns the number of chunks added.
    pub fn ingest_text(&self, source: &str, text: &str) -> Result<usize> {
        let chunking = Chunking::from(&self.config().ingest);
        let mut chunks = chunks_from_text_with(source, text, chunking);
        self.stamp(&mut chunks, None, "direct");
        self.plugin_hooks(source, &mut chunks)?;
        self.ingest_chunks(source, &chunks)
    }

    fn model_name(&self) -> String {
        self.embedder.as_ref().map(|e| e.name()).unwrap_or_default()
    }

    /// Fill in each chunk's provenance: the file's hash, size and time (when there is a
    /// file), how the text was extracted (kept when the reader set it), its position, the
    /// model and when it was indexed.
    fn stamp(&self, chunks: &mut [Chunk], file: Option<(&[u8], &std::fs::Metadata)>, extractor: &str) {
        use sha2::Digest;
        let (sha256, size, modified) = match file {
            Some((bytes, meta)) => {
                (format!("{:x}", sha2::Sha256::digest(bytes)), meta.len(), meta.modified().map(crate::logging::rfc3339).unwrap_or_default())
            }
            None => Default::default(),
        };
        let (model, ingested) = (self.model_name(), crate::logging::rfc3339(std::time::SystemTime::now()));
        for (i, c) in chunks.iter_mut().enumerate() {
            let method = c.prov.take().map(|p| p.extractor).filter(|e| !e.is_empty()).unwrap_or_else(|| extractor.into());
            c.prov = Some(crate::chunk::Provenance {
                sha256: sha256.clone(),
                size,
                modified: modified.clone(),
                extractor: method,
                index: i as u32,
                model: model.clone(),
                ingested: ingested.clone(),
                indexer: env!("CARGO_PKG_VERSION").into(),
            });
        }
    }

    /// Why `path` would be skipped by folder ingest and watching, if it would.
    pub fn skip_reason(&self, path: &Path) -> Option<String> {
        let cfg = self.config();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if cfg.watch.ignore.iter().any(|p| crate::watch_glob(p, &name)) {
            return Some(format!("{name}: ignored name"));
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !cfg.ingest.extensions.contains(&ext) {
            return Some(format!("{name}: .{ext} is not an ingested type"));
        }
        match std::fs::metadata(path) {
            Ok(m) if !m.is_file() => Some(format!("{name}: not a file")),
            Ok(m) if m.len() > cfg.ingest.max_file_mb * 1024 * 1024 => Some(format!("{name}: larger than {} MB", cfg.ingest.max_file_mb)),
            Ok(_) => None,
            Err(e) => Some(format!("{name}: {e}")),
        }
    }

    /// A PDF (feature `pdf`) or any UTF-8 text file.
    pub fn ingest_file(&self, path: &Path) -> Result<usize> {
        let (source, chunks) = self.read_file(path)?;
        self.ingest_chunks(&source, &chunks)
    }

    /// Read and chunk a file without touching the store (the parallel part of ingest).
    fn read_file(&self, path: &Path) -> Result<(String, Vec<Chunk>)> {
        let source = path.to_string_lossy().to_string();
        let cfg = self.config();
        let chunking = Chunking::from(&cfg.ingest);
        let is_pdf = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        let failed = |e: std::io::Error| Error::Source(format!("{}: {e}", path.display()));
        let meta = std::fs::metadata(path).map_err(failed)?;
        // Every file is untrusted: refuse one over the size limit before reading it.
        let max = usize::try_from(cfg.ingest.max_file_mb.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
        let bytes = crate::untrusted::read_capped(path, max)?;
        if is_pdf {
            #[cfg(feature = "pdf")]
            {
                let mut chunks = crate::pdf::chunks_from_pdf_config(path, chunking, &cfg.ingest.pdf)?;
                self.stamp(&mut chunks, Some((&bytes, &meta)), "pdf-text");
                self.plugin_hooks(&source, &mut chunks)?;
                return Ok((source, chunks));
            }
            #[cfg(not(feature = "pdf"))]
            return Err(Error::NotBuilt("PDF reading"));
        }
        let text = String::from_utf8(bytes).map_err(|_| Error::Source(format!("{}: not UTF-8 text", path.display())))?;
        let mut chunks = crate::untrusted::guard(&source, || Ok(chunks_from_text_with(&source, &text, chunking)))?;
        self.stamp(&mut chunks, Some((text.as_bytes(), &meta)), "text");
        self.plugin_hooks(&source, &mut chunks)?;
        Ok((source, chunks))
    }

    /// Every ingestable file in `dir` (and below it, when `recursive`).
    pub fn files_in(&self, dir: &Path, recursive: bool) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else { continue };
            for entry in entries.flatten() {
                let p = entry.path();
                // Symlinked folders are not followed, so a link cannot pull in the whole disk.
                match entry.file_type() {
                    Ok(t) if t.is_dir() && recursive && !crate::watch_glob(".*", &entry.file_name().to_string_lossy()) => stack.push(p),
                    Ok(t) if t.is_file() && self.skip_reason(&p).is_none() => out.push(p),
                    _ => {}
                }
            }
        }
        out.sort();
        out
    }

    /// Ingest files with `ingest.workers` threads (capped by `resources.cpuPercent`, at
    /// background priority when `resources.backgroundPriority`): reading, chunking and
    /// embedding run in parallel, store writes one file at a time. The list is journaled
    /// first, so an interrupted run can be resumed (`resume_interrupted`). `progress` gets
    /// `(done, total, path)`.
    pub fn ingest_paths(&self, paths: &[PathBuf], progress: &(dyn Fn(usize, usize, &Path) + Sync)) -> IngestReport {
        let job = match self.journal.begin(paths) {
            Ok(j) => Some(j),
            Err(e) => {
                log::warn!("ingest journal unavailable, continuing without it: {e}");
                None
            }
        };
        let all: Vec<usize> = (0..paths.len()).collect();
        self.run_ingest(paths, &all, job, progress)
    }

    /// Ingests that a crash or quit cut short.
    pub fn interrupted(&self) -> Vec<crate::jobs::Pending> {
        self.journal.pending()
    }

    /// Continue every interrupted ingest (oldest first).
    pub fn resume_interrupted(&self, progress: &(dyn Fn(usize, usize, &Path) + Sync)) -> IngestReport {
        let mut total = IngestReport::default();
        for p in self.journal.pending() {
            let Some(paths) = self.journal.paths(&p.id) else { continue };
            let left: Vec<usize> = paths.iter().enumerate().filter(|(_, x)| p.remaining.contains(x)).map(|(i, _)| i).collect();
            log::info!("resuming an interrupted ingest: {} of {} files left", left.len(), paths.len());
            let job = self.journal.reopen(&p.id).ok();
            let r = self.run_ingest(&paths, &left, job, progress);
            total.files += r.files;
            total.chunks += r.chunks;
            total.skipped.extend(r.skipped);
            total.errors.extend(r.errors);
            if r.cancelled {
                total.cancelled = true;
                break;
            }
        }
        total
    }

    /// Stop the running ingest after the files in progress (what is left is kept for later).
    pub fn cancel_ingest(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn run_ingest(
        &self,
        paths: &[PathBuf],
        todo: &[usize],
        job: Option<crate::jobs::Job>,
        progress: &(dyn Fn(usize, usize, &Path) + Sync),
    ) -> IngestReport {
        self.cancel.store(false, Ordering::SeqCst);
        let resources = self.config().resources;
        let workers = resources.workers(self.config_workers()).min(todo.len()).max(1);
        // Under a memory budget: fewer workers and smaller batches when memory is short,
        // and files too large for a worker's share are skipped (instead of running out).
        let free = if resources.memory_budget_mb > 0 { crate::governor::free_memory_mb() } else { None };
        let plan = resources.plan(workers, self.config().ingest.embed_batch, free);
        let (workers, batch) = (plan.workers, plan.embed_batch);
        self.changed();
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        let report = Mutex::new(IngestReport::default());
        let write = Mutex::new(());
        let run = || loop {
            if self.cancel.load(Ordering::SeqCst) {
                if let Ok(mut r) = report.lock() {
                    r.cancelled = true;
                }
                break;
            }
            let n = next.fetch_add(1, Ordering::SeqCst);
            let Some(&i) = todo.get(n) else { break };
            let Some(path) = paths.get(i) else { break };
            let result = (|| -> Result<Option<usize>> {
                let too_large =
                    || plan.too_large(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)).map(|r| format!("{}: {r}", path.display()));
                if let Some(reason) = self.skip_reason(path).or_else(too_large) {
                    report.lock().map_err(|_| Error::Store("lock poisoned".into()))?.skipped.push(reason);
                    return Ok(None);
                }
                let (source, chunks) = self.read_file(path)?;
                let vectors = self.embed_all(&chunks, batch)?;
                let _one_writer = write.lock().map_err(|_| Error::Store("lock poisoned".into()))?;
                self.store.remove_source(&source)?;
                let mut added = 0;
                for (n, part) in chunks.chunks(batch).enumerate() {
                    let v = vectors.as_ref().map(|v| &v[n * batch..n * batch + part.len()]);
                    added += self.store.add(part, v)?;
                }
                Ok(Some(added))
            })();
            if let Ok(mut r) = report.lock() {
                match result {
                    Ok(Some(n)) => {
                        r.files += 1;
                        r.chunks += n;
                    }
                    Ok(None) => {}
                    Err(e) => r.errors.push(format!("{}: {e}", path.display())),
                }
            }
            if let Some(j) = &job {
                j.done(i);
            }
            progress(done.fetch_add(1, Ordering::SeqCst) + 1, todo.len(), path);
        };
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    if resources.background_priority {
                        crate::governor::background_thread();
                    }
                    run()
                });
            }
        });
        let report = report.into_inner().unwrap_or_default();
        // Answers cached while the run was going are stale too.
        self.changed();
        if let Some(j) = job {
            if !report.cancelled {
                j.finish();
            }
        }
        report
    }

    fn config_workers(&self) -> usize {
        self.config().workers()
    }

    fn embed_all(&self, chunks: &[Chunk], batch: usize) -> Result<Option<Vec<Vec<f32>>>> {
        let Some(e) = &self.embedder else { return Ok(None) };
        let batch = batch.max(1);
        let mut out = Vec::with_capacity(chunks.len());
        for part in chunks.chunks(batch) {
            out.extend(e.embed_documents(&part.iter().map(|c| c.text.clone()).collect::<Vec<_>>())?);
        }
        Ok(Some(out))
    }

    /// Search with the configured settings, returning `k` results.
    pub fn search(&self, query: &str, k: usize) -> Result<Vec<Hit>> {
        let cfg = SearchConfig { top_k: k, ..self.config().search };
        self.search_with(query, &cfg)
    }

    /// Search with explicit settings (for a UI that tweaks them per query).
    pub fn search_with(&self, query: &str, cfg: &SearchConfig) -> Result<Vec<Hit>> {
        let cfg = Config { search: cfg.clone(), ..Config::default() }.validated().search;
        let qv = match &self.embedder {
            Some(e) if cfg.mode != crate::config::SearchMode::Keyword => Some(e.embed_query(query)?),
            _ => None,
        };
        let hits = self.store.search(query, qv.as_deref(), &cfg)?;
        Ok(hits)
    }

    /// Remove every chunk of `source`; returns how many went.
    pub fn remove_source(&self, source: &str) -> Result<usize> {
        self.changed();
        self.store.remove_source(source)
    }

    /// Remove every chunk (the model choice stays).
    pub fn clear(&self) -> Result<()> {
        self.changed();
        self.store.clear()
    }

    /// Where backups go: the configured folder, or `<data>/backups`.
    pub fn backup_dir(&self) -> PathBuf {
        self.config().backup.folder.unwrap_or_else(|| self.data_dir.join("backups"))
    }

    /// Write a backup of every chunk now, then delete the oldest beyond `backup.keep`.
    pub fn backup(&self) -> Result<crate::backup::BackupInfo> {
        let dir = self.backup_dir();
        let key = if self.config().backup.encrypt { Some(self.backup_key()?) } else { None };
        let info = crate::backup::write(&dir, &self.store.all()?, &self.model_name(), key.as_ref())
            .map_err(|e| Error::Store(format!("backup to {}: {e}", dir.display())))?;
        let pruned = crate::backup::prune(&dir, self.config().backup.keep);
        log::info!("backup written: {} chunks, {} bytes ({pruned} old backups removed)", info.chunks, info.bytes);
        Ok(info)
    }

    /// This computer's backup key (made the first time it is needed).
    pub fn backup_key(&self) -> Result<crate::backup::BackupKey> {
        crate::backup::BackupKey::load_or_create(&self.data_dir).map_err(|e| Error::Store(format!("backup key: {e}")))
    }

    /// Backups in the backup folder, newest first.
    pub fn backups(&self) -> Vec<crate::backup::BackupInfo> {
        crate::backup::list(&self.backup_dir())
    }

    /// Back up if the schedule says one is due (`None` when not).
    pub fn backup_if_due(&self) -> Option<Result<crate::backup::BackupInfo>> {
        crate::backup::due(&self.backup_dir(), self.config().backup.interval_hours).then(|| self.backup())
    }

    /// Replace the index with a backup. The file is verified first, and the current index
    /// is backed up before it is replaced (unless it is empty). Chunks are embedded again
    /// with the current model. An encrypted backup opens with this computer's key or the
    /// `recovery_key` given; a recovery key that works becomes this computer's key when it
    /// has none yet. Returns the chunks restored.
    pub fn restore(&self, path: &Path, recovery_key: Option<&str>) -> Result<usize> {
        let given = match recovery_key.filter(|k| !k.trim().is_empty()) {
            Some(text) => Some(
                crate::backup::BackupKey::from_text(text)
                    .ok_or_else(|| Error::Store("that is not a recovery key (64 hex digits)".into()))?,
            ),
            None => None,
        };
        let key_file = self.data_dir.join("backup.key");
        let local = if key_file.exists() { Some(self.backup_key()?) } else { None };
        let keys: Vec<_> = given.iter().chain(local.iter()).cloned().collect();
        let (manifest, chunks) = crate::backup::read(path, &keys).map_err(|e| Error::Store(format!("{}: {e}", path.display())))?;
        if let (Some(k), None) = (&given, &local) {
            if manifest.encrypted {
                k.save(&self.data_dir)?;
            }
        }
        if self.store.count()? > 0 {
            self.backup()?;
        }
        self.store.clear()?;
        let restored = self.add(&chunks)?;

        log::info!("restored {restored} chunks from a backup made {} by version {}", manifest.created, manifest.app_version);
        Ok(restored)
    }
}

fn open_store(opts: &EngineOptions, _progress: &mut dyn FnMut(&str)) -> Result<Box<dyn Store>> {
    match opts.backend {
        Backend::File => Ok(Box::new(FileStore::open(&opts.data_dir.join("store"))?)),
        #[cfg(feature = "postgres")]
        Backend::Postgres => {
            Ok(Box::new(crate::pgstore::PostgresStore::open_with(&opts.data_dir.join("postgres"), &opts.config.postgres, _progress)?))
        }
        #[cfg(not(feature = "postgres"))]
        Backend::Postgres => Err(Error::NotBuilt("Postgres")),
    }
}

#[cfg(feature = "embed")]
fn load_embedder(
    cache: &Path,
    provider: crate::governor::OnnxProvider,
    progress: &mut dyn FnMut(&str),
) -> Result<Option<Box<dyn Embedder>>> {
    progress("Loading the search model (the first time downloads it)");
    Ok(Some(Box::new(crate::embed::LocalEmbedder::with_provider(cache, provider)?)))
}

#[cfg(not(feature = "embed"))]
fn load_embedder(
    _cache: &Path,
    _provider: crate::governor::OnnxProvider,
    _progress: &mut dyn FnMut(&str),
) -> Result<Option<Box<dyn Embedder>>> {
    Ok(None)
}
