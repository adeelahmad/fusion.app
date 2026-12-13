//! End to end on the file store with a tiny deterministic embedder (no downloads).

use desktop_core::{normalise, Embedder, Engine, FileStore, Result};

/// Hashes words into 64 buckets: texts that share words point the same way.
struct Bag(&'static str);

impl Embedder for Bag {
    fn name(&self) -> String {
        self.0.into()
    }
    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|t| bag(t)).collect())
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        Ok(bag(text))
    }
}

fn bag(text: &str) -> Vec<f32> {
    let mut v = vec![0.0f32; 64];
    for w in desktop_core::store::terms(text) {
        let h = w.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        v[(h % 64) as usize] += 1.0;
    }
    normalise(&mut v);
    v
}

const DOCS: &str =
    "The heart pumps blood through the arteries.\n\nRust programs compile to native code.\n\nTauri apps use the system web view.";

#[test]
fn keyword_and_vector_search_and_model_change() {
    let dir = tempfile::tempdir().unwrap();
    let open = |emb: Option<Box<dyn Embedder>>| {
        Engine::with_parts(Box::new(FileStore::open(&dir.path().join("store")).unwrap()), emb, dir.path(), &mut |_| {}).unwrap()
    };

    // Keywords only.
    let e = open(None);
    let n = e.ingest_text("notes", &DOCS.replace("\n\n", &format!("\n\n{}\n\n", "x ".repeat(500)))).unwrap();
    assert!(n >= 2);
    let hits = e.search("which web view does tauri use", 3).unwrap();
    assert!(hits[0].text.contains("Tauri"));
    assert_eq!(e.status().unwrap().embedder, None);

    // Re-ingesting a source replaces it.
    e.ingest_text("notes", DOCS).unwrap();
    assert_eq!(e.status().unwrap().chunks, 1);
    drop(e);

    // A model appears: stored chunks are embedded on open.
    let e = open(Some(Box::new(Bag("bag-v1"))));
    assert_eq!(e.status().unwrap().embedder.as_deref(), Some("bag-v1"));
    assert_eq!(e.status().unwrap().chunks, 1);
    e.ingest_text("more", "Blood flows from the heart into arteries.").unwrap();
    let hits = e.search("heart arteries blood", 1).unwrap();
    assert_eq!(hits[0].source, "more");
    drop(e);

    // Same model: nothing re-embedded, data persists.
    let e = open(Some(Box::new(Bag("bag-v1"))));
    assert_eq!(e.status().unwrap().chunks, 2);
    assert_eq!(e.remove_source("more").unwrap(), 1);
    e.clear().unwrap();
    assert_eq!(e.status().unwrap().chunks, 0);
}

const CORPUS: &[(&str, &str)] = &[
    ("erb", "Erb palsy is an upper trunk brachial plexus injury at C5 and C6 roots."),
    ("klumpke", "Klumpke palsy is a lower trunk injury affecting C8 and T1."),
    ("femoral", "The femoral nerve supplies the quadriceps and the skin of the anterior thigh."),
    ("heart", "The heart pumps blood through the arteries to the body."),
];

fn hybrid_checks(e: &Engine) {
    use desktop_core::{SearchConfig, SearchMode};
    for (source, text) in CORPUS {
        e.ingest_text(source, text).unwrap();
    }
    let hybrid = SearchConfig { mode: SearchMode::Hybrid, top_k: 3, ..SearchConfig::default() };
    let hits = e.search_with("upper trunk C5 palsy", &hybrid).unwrap();
    assert_eq!(hits[0].source, "erb", "{hits:?}");
    assert!(hits[0].vector_score.is_some() && hits[0].keyword_score.is_some(), "{hits:?}");
    // Provenance survives the store and the fusion.
    assert_eq!(hits[0].prov.as_ref().map(|p| p.extractor.as_str()), Some("direct"), "{hits:?}");
    // Keyword only, and a threshold that nothing meets.
    let kw = SearchConfig { mode: SearchMode::Keyword, ..hybrid.clone() };
    assert_eq!(e.search_with("quadriceps", &kw).unwrap()[0].source, "femoral");
    let strict = SearchConfig { min_score: Some(10.0), ..hybrid.clone() };
    assert!(e.search_with("upper trunk", &strict).unwrap().is_empty());
    // Vector weight 0 leaves the keyword ranking.
    let kw_only = SearchConfig { vector_weight: 0.0, ..hybrid };
    assert_eq!(e.search_with("femoral nerve", &kw_only).unwrap()[0].source, "femoral");
}

#[test]
fn hybrid_search_on_the_file_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileStore::open(&dir.path().join("store")).unwrap();
    let e = Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag"))), dir.path(), &mut |_| {}).unwrap();
    hybrid_checks(&e);
}

#[test]
fn parallel_folder_ingest_respects_types_and_size() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("sub")).unwrap();
    for i in 0..12 {
        std::fs::write(docs.join(format!("n{i}.md")), format!("Note {i} about the heart and blood.")).unwrap();
    }
    std::fs::write(docs.join("sub/deep.txt"), "Rust compiles to native code.").unwrap();
    std::fs::write(docs.join("skip.exe"), "binary").unwrap();
    std::fs::write(docs.join(".hidden.md"), "hidden").unwrap();
    let store = FileStore::open(&dir.path().join("store")).unwrap();
    let e = Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag"))), dir.path(), &mut |_| {}).unwrap();
    let mut cfg = e.config();
    cfg.ingest.workers = 4;
    e.configure(cfg).unwrap();
    let files = e.files_in(&docs, true);
    assert_eq!(files.len(), 13);
    let seen = std::sync::atomic::AtomicUsize::new(0);
    let report = e.ingest_paths(&files, &|_, total, _| {
        assert_eq!(total, 13);
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    assert_eq!((report.files, report.chunks, report.errors.len()), (13, 13, 0));
    assert_eq!(seen.into_inner(), 13);
    // Ingesting again replaces, it does not duplicate.
    e.ingest_paths(&files, &|_, _, _| {});
    assert_eq!(e.status().unwrap().chunks, 13);
}

#[test]
fn a_cancelled_ingest_resumes_where_it_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    for i in 0..20 {
        std::fs::write(docs.join(format!("n{i:02}.md")), format!("Note {i} about the heart.")).unwrap();
    }
    let open = || {
        let store = FileStore::open(&dir.path().join("store")).unwrap();
        Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag"))), dir.path(), &mut |_| {}).unwrap()
    };
    let e = open();
    let files = e.files_in(&docs, true);
    // Quit after 5 files (one worker, so the count is exact).
    let first = e.ingest_paths(&files, &|done, _, _| {
        if done == 5 {
            e.cancel_ingest();
        }
    });
    assert!(first.cancelled);
    assert_eq!(first.files, 5);
    drop(e);
    // The next start sees the rest and finishes it.
    let e = open();
    let left = e.interrupted();
    assert_eq!((left.len(), left[0].total, left[0].remaining.len()), (1, 20, 15));
    let rest = e.resume_interrupted(&|_, _, _| {});
    assert_eq!((rest.files, rest.cancelled), (15, false));
    assert!(e.interrupted().is_empty());
    assert_eq!(e.status().unwrap().chunks, 20);
}

#[test]
fn hits_carry_provenance_and_newer_stores_are_refused() {
    use sha2::Digest;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("heart.md");
    std::fs::write(
        &file,
        format!(
            "The heart pumps blood. {}\n\nThe lungs exchange gas. {}",
            "Cardiac output rises. ".repeat(4),
            "Alveoli are thin. ".repeat(4)
        ),
    )
    .unwrap();
    let store = FileStore::open(&dir.path().join("store")).unwrap();
    let e = Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag"))), dir.path(), &mut |_| {}).unwrap();
    let mut cfg = e.config();
    cfg.ingest.chunk_chars = 100;
    e.configure(cfg).unwrap();
    e.ingest_file(&file).unwrap();
    e.ingest_text("note", "Typed heart facts.").unwrap();
    let hits = e.search("lungs gas", 5).unwrap();
    let p = hits[0].prov.clone().expect("provenance");
    assert_eq!(p.sha256, format!("{:x}", sha2::Sha256::digest(std::fs::read(&file).unwrap())));
    assert_eq!((p.extractor.as_str(), p.model.as_str()), ("text", "bag"));
    assert!(p.index > 0, "the lungs passage is not the first chunk");
    assert_eq!(p.size, std::fs::metadata(&file).unwrap().len());
    assert!(p.ingested.ends_with('Z') && !p.indexer.is_empty());
    let typed = e.search("typed", 5).unwrap().into_iter().find(|h| h.source == "note").unwrap().prov.unwrap();
    assert_eq!((typed.extractor.as_str(), typed.sha256.as_str()), ("direct", ""));
    drop(e);
    // A store written by a newer app is refused rather than overwritten.
    let f = dir.path().join("store/chunks.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    assert_eq!(v["version"], 1);
    v["version"] = 99.into();
    std::fs::write(&f, v.to_string()).unwrap();
    assert!(FileStore::open(&dir.path().join("store")).is_err());
}

#[test]
fn backup_and_restore_across_models_and_stores() {
    let dir = tempfile::tempdir().unwrap();
    let open = |sub: &str, model: &'static str| {
        let store = FileStore::open(&dir.path().join(sub)).unwrap();
        Engine::with_parts(Box::new(store), Some(Box::new(Bag(model))), dir.path(), &mut |_| {}).unwrap()
    };
    let a = open("a", "bag");
    a.ingest_text("notes.md", DOCS).unwrap();
    let before = a.status().unwrap().chunks;
    assert!(a.backup_if_due().is_none(), "no schedule by default");
    let info = a.backup().unwrap();
    assert_eq!(info.chunks, before);
    assert_eq!(a.backups().len(), 1);

    // Another store and another model: restoring embeds again and search still works.
    let b = open("b", "bag-2");
    b.ingest_text("other.md", "Something else entirely.").unwrap();
    assert_eq!(b.restore(&info.path, None).unwrap(), before);
    assert_eq!(b.status().unwrap().chunks, before);
    assert_eq!(b.search("heart blood", 1).unwrap()[0].source, "notes.md");
    assert_eq!(b.backups().len(), 2, "the replaced index was backed up first");

    // Scheduled backups and pruning follow the settings.
    let mut cfg = b.config();
    cfg.backup.interval_hours = 1;
    cfg.backup.keep = 1;
    cfg.backup.folder = Some(dir.path().join("elsewhere"));
    b.configure(cfg).unwrap();
    assert!(b.backup_if_due().unwrap().is_ok());
    assert!(b.backup_if_due().is_none());
    b.backup().unwrap();
    assert_eq!(b.backups().len(), 1);
}

#[test]
fn encrypted_backup_restores_elsewhere_with_the_recovery_key() {
    let (home, away) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let open = |dir: &std::path::Path| {
        let store = FileStore::open(&dir.join("store")).unwrap();
        Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag"))), dir, &mut |_| {}).unwrap()
    };
    let a = open(home.path());
    let mut cfg = a.config();
    cfg.backup.encrypt = true;
    a.configure(cfg).unwrap();
    a.ingest_text("notes.md", DOCS).unwrap();
    let info = a.backup().unwrap();
    assert!(info.encrypted);
    let recovery = a.backup_key().unwrap().to_text();

    let b = open(away.path());
    assert!(b.restore(&info.path, None).unwrap_err().to_string().contains("recovery key"));
    assert!(b.restore(&info.path, Some("not a key")).is_err());
    assert_eq!(b.restore(&info.path, Some(&recovery)).unwrap(), a.status().unwrap().chunks);
    assert_eq!(b.backup_key().unwrap().to_text(), recovery, "the recovery key became this computer's key");
}

/// Needs a Postgres with pgvector (and, for BM25, vchord_bm25 + pg_tokenizer):
/// `APP_TEST_PG_URL=postgres://... cargo test --features postgres,bm25`.
#[cfg(feature = "postgres")]
#[test]
fn hybrid_search_on_postgres() {
    let Ok(url) = std::env::var("APP_TEST_PG_URL") else {
        eprintln!("skipped: set APP_TEST_PG_URL");
        return;
    };
    std::env::set_var("APP_PG_URL", url);
    let dir = tempfile::tempdir().unwrap();
    let store = desktop_core::pgstore::PostgresStore::open(dir.path()).unwrap();
    let e = Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag-pg"))), dir.path(), &mut |_| {}).unwrap();
    e.clear().unwrap();
    e.configure(desktop_core::Config::default()).unwrap();
    hybrid_checks(&e);
    e.clear().unwrap();
}

/// A local OpenAI-compatible server that answers every request with "Hello" and counts them.
#[cfg(feature = "ai")]
fn fake_llm() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut req = Vec::new();
            let mut buf = [0u8; 65536];
            loop {
                let n = s.read(&mut buf).unwrap_or(0);
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req);
                let Some(i) = text.find("\r\n\r\n") else {
                    if n == 0 {
                        break;
                    }
                    continue;
                };
                let len = text[..i]
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                    .unwrap_or(0);
                if n == 0 || req.len() >= i + 4 + len {
                    break;
                }
            }
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\ndata: [DONE]\n\n";
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(body.as_bytes());
        }
    });
    (url, count)
}

#[cfg(feature = "ai")]
#[test]
fn answer_cache_hits_near_duplicates_and_clears_on_ingest() {
    use desktop_core::llm::{Provider, Target};
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let store = FileStore::open(&dir.path().join("store")).unwrap();
    let e = Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag"))), dir.path(), &mut |_| {}).unwrap();
    e.ingest_text("docs", DOCS).unwrap();
    let (url, calls) = fake_llm();
    let mut cfg = desktop_core::Config::default();
    cfg.llm.enabled = true;
    cfg.llm.retries = 0;
    cfg.llm.target = Target { provider: Provider::Compatible, model: "m".into(), base_url: url };
    let none = |_| None;
    let ask = |q: &str| {
        let mut streamed = String::new();
        let a = e.ask(q, &none, &mut |t| streamed.push_str(t)).unwrap();
        assert_eq!((a.reply.text.as_str(), streamed.as_str()), ("Hello", "Hello"));
        a.cached
    };

    // Off by default: every question goes to the model.
    e.configure(cfg.clone()).unwrap();
    assert!(!ask("Which organ pumps blood?") && !ask("Which organ pumps blood?"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    cfg.llm.cache.enabled = true;
    cfg.llm.cache.similarity = 0.99;
    e.configure(cfg).unwrap();
    assert!(!ask("Which organ pumps blood?"));
    assert!(ask("  which ORGAN pumps blood "), "same normalised question");
    assert!(ask("pumps blood: which organ?"), "same words, so the same embedding");
    assert!(!ask("How do Rust programs compile?"), "a different question");
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    // Any change to the index empties the cache.
    e.ingest_text("more", "Lungs exchange oxygen.").unwrap();
    assert!(!dir.path().join("answer-cache.jsonl").exists());
    assert!(!ask("Which organ pumps blood?"));
    assert!(ask("Which organ pumps blood?"));
    e.remove_source("more").unwrap();
    assert!(!ask("Which organ pumps blood?"));
    e.clear().unwrap();
    assert!(!ask("Which organ pumps blood?"));
    assert_eq!(calls.load(Ordering::SeqCst), 7);
}

#[test]
fn memory_budget_skips_files_that_do_not_fit() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileStore::open(&dir.path().join("store")).unwrap();
    let e = Engine::with_parts(Box::new(store), Some(Box::new(Bag("bag"))), dir.path(), &mut |_| {}).unwrap();
    let small = dir.path().join("small.txt");
    let big = dir.path().join("big.txt");
    std::fs::write(&small, DOCS).unwrap();
    // 40 MB of text: about 160 MB while ingested, more than a 128 MB budget allows.
    std::fs::write(&big, "word ".repeat(8 << 20)).unwrap();
    let mut cfg = desktop_core::Config::default();
    cfg.resources.memory_budget_mb = 128;
    cfg.ingest.workers = 4;
    e.configure(cfg).unwrap();
    let r = e.ingest_paths(&[small, big], &|_, _, _| {});
    assert_eq!(r.files, 1, "{r:?}");
    assert!(r.skipped.iter().any(|s| s.contains("memory budget")), "{r:?}");
    assert!(r.errors.is_empty(), "{r:?}");
}
