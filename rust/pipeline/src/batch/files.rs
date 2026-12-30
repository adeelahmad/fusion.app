//! One file through the batch: what's to be done with it (`decide`), its transcription, the outputs
//! beside it, the catalogue's record, the same recording reused, files done before brought into the
//! catalogue (`backfill`), and translation (`finish`).

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use fusion_audio as A;
use fusion_catalogue::Store;
use fusion_reads::text::{self as T, Seg};
use pycompat::{Dict, Py};

use super::{Batch, Fail, Job, Outcome, Res, Stop, file_name, fmt, int, resolve, round, s};
use crate::markers::{Partial, Resume, fingerprint};
use crate::outputs::{Outputs, is_marker, outputs, size, unlink, write_atomic};
use crate::report::now;
use crate::work::Voiceprints;

/// What a transcription gives: (label, media seconds, segments, speakers, voiceprints).
type Transcribed = (
    String,
    f64,
    Vec<Seg>,
    Vec<Option<String>>,
    Option<Voiceprints>,
);

fn io(e: std::io::Error, p: &Path) -> Stop {
    Stop::from(fusion_config::path::os_error(&e, &p.to_string_lossy()))
}

/// A run stopped by the file itself (ADR-104): it can't be decoded, or holds 0 bytes, while this computer could open
/// it (there, a file, readable). Such a file is an invalid source, kept apart from real failures.
fn invalid_source(src: &Path, f: &Fail) -> bool {
    let Ok(meta) = std::fs::metadata(src) else {
        return false;
    };
    if !meta.is_file() || std::fs::File::open(src).is_err() {
        return false;
    }
    meta.len() == 0 || fusion_catalogue::invalid::says_invalid(&f.trace())
}

/// A file gone before it was done (moved, renamed or deleted: a copy still arriving, a temporary
/// file): skipped, never a failure. The file it became is found on its own.
pub(crate) fn gone(src: &Path) -> Outcome {
    Outcome::new(
        src,
        "skipped",
        "skipped: the file was moved or deleted before it could be transcribed",
    )
}

fn get(d: &Dict, k: &str) -> Py {
    d.get_str(k).cloned().unwrap_or(Py::None)
}

fn dict(v: Py) -> Dict {
    match v {
        Py::Dict(d) => d,
        _ => Dict::new(),
    }
}

/// `seg` as the catalogue takes it: (t0, t1, text).
fn seg_py((a, b, t): &Seg) -> Py {
    Py::Tuple(vec![
        a.map_or(Py::None, Py::Float),
        b.map_or(Py::None, Py::Float),
        s(t),
    ])
}

fn opt_s(v: &Option<String>) -> Py {
    v.as_deref().map_or(Py::None, s)
}

fn read_lossy(p: &Path) -> String {
    std::fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// A catalogue row's segments: (segments, speakers, translations).
fn rows_to_segs(rows: &[Dict]) -> (Vec<Seg>, Vec<Option<String>>, Vec<Py>) {
    let f = |v: Py| match v {
        Py::None => None,
        v => Some(crate::work::number(&v)),
    };
    let segs = rows
        .iter()
        .map(|r| (f(get(r, "t0")), f(get(r, "t1")), get(r, "text").to_str()))
        .collect();
    let speakers = rows
        .iter()
        .map(|r| match get(r, "speaker") {
            Py::None => None,
            v => Some(v.to_str()),
        })
        .collect();
    let translations = rows.iter().map(|r| get(r, "translation")).collect();
    (segs, speakers, translations)
}

impl Batch {
    // -- the same recording twice ------------------------------------------------ //
    pub fn dedup(&self) -> bool {
        self.store().is_some() && self.c.same_recording == "reuse" && self.c.existing == "skip"
    }

    /// This file is being transcribed with this key (its bytes', or its sound's): another copy waits
    /// for it (Park) instead of transcribing the same thing at the same time.
    pub fn hold(&self, src: &Path, key: &str) -> Res<()> {
        if self
            .holding
            .borrow()
            .get(key)
            .is_some_and(|other| other != src)
        {
            return Err(Stop::Park(key.to_string()));
        }
        self.holding
            .borrow_mut()
            .insert(key.to_string(), src.to_path_buf());
        self.held
            .borrow_mut()
            .entry(src.to_path_buf())
            .or_default()
            .insert(key.to_string());
        Ok(())
    }

    /// Done with this file (whatever came of it): the copies waiting for it go back in line - first,
    /// they'll find its transcript.
    pub fn let_go(&self, src: &Path) {
        let keys = self.held.borrow_mut().remove(src).unwrap_or_default();
        for key in keys {
            if self.holding.borrow().get(&key).is_some_and(|p| p == src) {
                self.holding.borrow_mut().remove(&key);
            }
            let items = self.parked.borrow_mut().remove(&key).unwrap_or_default();
            if let Some(work) = self.work.borrow().as_ref() {
                for item in items {
                    work.bring_back(item);
                }
            }
        }
    }

    /// Renames existing outputs to <name>.bak-<time> before they're replaced.
    pub fn backup(&self, out: &Outputs) -> Vec<String> {
        let stamp = pycompat::datetime::local_strftime("%Y%m%d-%H%M%S", now());
        let mut moved = Vec::new();
        for p in out.all() {
            if p.is_file() && !is_marker(p) {
                let name = file_name(p);
                let dest = p.with_file_name(format!("{name}.bak-{stamp}"));
                match std::fs::rename(p, &dest) {
                    Ok(()) => moved.push(file_name(&dest)),
                    Err(e) => self.say(&format!(
                        "can't back up {name}: {}",
                        fusion_config::path::os_error(&e, &p.to_string_lossy()).message
                    )),
                }
            }
        }
        moved
    }

    fn old_outputs(out: &Outputs) -> bool {
        out.all().iter().any(|p| p.is_file() && !is_marker(p))
    }

    // -- existing outputs ------------------------------------------------------ //
    /// work | done | no speech | in db | reuse (and why) for a file under the current `existing`
    /// policy. reuse: the same file was done before under another path (same_recording: reuse).
    pub async fn decide(&self, src: &Path, out: &Outputs) -> Res<(String, String)> {
        let c = &self.c;
        if matches!(c.existing.as_str(), "overwrite" | "backup") {
            return Ok(("work".into(), String::new()));
        }
        let tsize = size(&out.transcript);
        if tsize >= c.skip_min_bytes.max(2) {
            return Ok(("done".into(), format!("transcript {tsize} B")));
        }
        if tsize == 0 && out.skipped.is_file() {
            return Ok(("no speech".into(), "no speech earlier".into()));
        }
        if let Some(store) = self.store() {
            let st = std::fs::metadata(src).map_err(|e| io(e, src))?;
            let path = s(&resolve(src));
            let (n, mtime) = (
                int(st.len() as i64),
                int(fusion_reads::select::mtime_ns(&st)),
            );
            if let Some(row) = store.done(&path, &n, &mtime)? {
                let lang = get(&row, "language");
                let lang = if lang.truthy() {
                    format!(", {}", lang.to_str())
                } else {
                    String::new()
                };
                return Ok((
                    "in db".into(),
                    format!("in db ({}{lang})", get(&row, "kind").to_str()),
                ));
            }
            if self.gating()
                && let Some(waiting) = store.voices_only(&path, &n, &mtime)?
            {
                let rules = self.voice_rules.borrow().clone();
                let id = fusion_reads::db::i(&get(&waiting, "id")).unwrap_or(0);
                let why = fusion_reads::voicerules::waiting(
                    &store,
                    id,
                    &rules,
                    c.only_known_voices,
                    self.named_count(),
                )?;
                if !why.is_empty() {
                    return Ok(("in db".into(), why));
                }
            }
            let p = src.to_path_buf();
            let len = st.len();
            let key = tokio::task::spawn_blocking(move || A::content_key(&p, Some(len)))
                .await
                .map_err(|e| Stop::failed("RuntimeError", e.to_string()))??;
            self.keys
                .borrow_mut()
                .insert(src.to_path_buf(), key.clone());
            if let Some(dup) = store.same_audio(&s(&key), &path)? {
                if c.same_recording == "skip" {
                    return Ok((
                        "in db".into(),
                        format!("same audio as {}", get(&dup, "path").to_str()),
                    ));
                }
                if c.same_recording == "reuse" {
                    let why = format!("same recording as {}", get(&dup, "path").to_str());
                    self.same.borrow_mut().insert(src.to_path_buf(), dup);
                    return Ok(("reuse".into(), why));
                }
            }
        }
        Ok(("work".into(), String::new()))
    }

    // -- catalogue -------------------------------------------------------------- //
    #[expect(clippy::too_many_arguments, reason = "the original's record_db")]
    pub async fn record_db(
        &self,
        src: &Path,
        o: &Outcome,
        info: &Rc<RefCell<Dict>>,
        segs: Option<&[Seg]>,
        speakers: Option<&[Option<String>]>,
        vp: Option<&Voiceprints>,
        source: &str,
    ) -> Option<i64> {
        let store = self.store()?;
        if o.kind == "not run" {
            return None;
        }
        let done: Res<i64> = async {
            let meta = match info.borrow().get_str("meta") {
                Some(Py::Dict(m)) if !m.is_empty() => Some(m.clone()),
                _ => None,
            };
            let meta = match meta {
                Some(m) => m,
                None => self.metadata(src, None).await?,
            };
            let held = info.clone();
            let info = info.borrow().clone();
            let path = fusion_config::path::PurePath::new(&resolve(src));
            let mid = store.upsert_media(
                &path,
                &dict(get(&meta, "fs")),
                &dict(get(&meta, "info")),
                &get(&meta, "content_key"),
                &get(&meta, "probe"),
                &get(&meta, "archive"),
                &get(&info, "audio_key"),
            )?;
            let lang = dict(get(&info, "language"));
            let probe = dict(get(&info, "probe"));
            let label = get(&lang, "label");
            let pick =
                |k: &str, pk: &str| lang.get_str(k).cloned().unwrap_or_else(|| get(&probe, pk));
            let mut settings = self.cfg.as_dict();
            settings.remove_str("inputs");
            for k in ["voice_rules", "known_voices"] {
                let v = get(&info, k);
                if v.truthy() {
                    settings.insert(s(k), v);
                }
            }
            let mut f = Dict::new();
            let mut put = |k: &str, v: Py| f.insert(s(k), v);
            put("kind", s(&o.kind));
            put("status", s(&o.status));
            put(
                "language",
                if label.truthy() {
                    label
                } else {
                    get(&probe, "label")
                },
            );
            put("urdu_share", pick("urdu_share", "urdu_share"));
            put("probe_hits", pick("hits", "hits"));
            put(
                "model",
                s(fusion_config::path::PurePath::new(&self.c.model).name()),
            );
            put("quality", get(&info, "quality"));
            put("speech", get(&info, "speech"));
            put("restore", get(&info, "restore"));
            put("timings", get(&info, "timings"));
            put("outputs", get(&info, "outputs"));
            put("settings", Py::Dict(settings));
            put(
                "transcript",
                match segs {
                    Some(segs) if !segs.is_empty() => s(&segs
                        .iter()
                        .map(|x| x.2.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")),
                    _ => Py::None,
                },
            );
            put("source", s(source));
            put("voice_model", get(&info, "voice_model"));
            put(
                "error",
                if o.kind == "failed" || o.kind == fusion_catalogue::invalid::KIND {
                    s(if o.trace.is_empty() {
                        &o.status
                    } else {
                        &o.trace
                    })
                } else {
                    Py::None
                },
            );
            put(
                "reused_parts",
                if o.kind == "ok" {
                    get(&info, "reused_parts")
                } else {
                    Py::None
                },
            );
            let run = self.run_id.get().map_or(Py::None, int);
            store.save_result(&int(mid), &run, &f)?;
            if let Some(segs) = segs {
                let spk: Vec<Py> = match speakers {
                    Some(sp) => sp.iter().map(opt_s).collect(),
                    None => vec![Py::None; segs.len()],
                };
                let langs: Vec<Py> = segs
                    .iter()
                    .map(|x| T::segment_language(&x.2).map_or(Py::None, s))
                    .collect();
                store.save_segments(
                    &int(mid),
                    &segs.iter().map(seg_py).collect::<Vec<_>>(),
                    &spk,
                    &langs,
                    None,
                )?;
                self.keep_doubts(&store, src, mid, &held, source != "sidecar");
            }
            if let Some(vp) = vp {
                self.save_voice(mid, vp)?;
                self.voices_indexed.set(self.voices_indexed.get() + 1);
            }
            if matches!(o.kind.as_str(), "ok" | "no speech") {
                self.listening_copy(src, mid, &meta).await;
            }
            Ok(mid)
        }
        .await;
        match done {
            Ok(mid) => Some(mid),
            Err(e) => {
                // the catalogue must never cost a transcript
                let (kind, msg) = match &e {
                    Stop::Failed(f) => (f.kind.clone(), f.message.clone()),
                    other => ("Error".into(), format!("{other:?}")),
                };
                self.say(&format!(
                    "db: couldn't record {}: {kind}: {msg}",
                    file_name(src)
                ));
                None
            }
        }
    }

    /// The words Whisper wasn't sure of, for the recording's page. Never costs the transcript.
    pub(super) fn keep_doubts(
        &self,
        store: &Store,
        src: &Path,
        mid: i64,
        info: &Rc<RefCell<Dict>>,
        heard_now: bool,
    ) {
        let words = super::stages::take_doubts(&mut info.borrow_mut());
        if words.is_none() && !heard_now {
            return;
        }
        if let Err(e) =
            fusion_reads::unsure::save(store, mid, &words.unwrap_or_default(), self.c.fill_gaps)
        {
            self.say(&format!(
                "{}: the words it wasn't sure of weren't kept ({})",
                file_name(src),
                e.message
            ));
        }
    }

    /// A light copy to play (listening.py), made while the file is at hand: a video's sound, heavy audio
    /// made light, a format the browser can't play. Never costs the transcript.
    async fn listening_copy(&self, src: &Path, mid: i64, meta: &Dict) {
        let (info, fs) = (dict(get(meta, "info")), dict(get(meta, "fs")));
        let mut row = Dict::new();
        let ext =
            pycompat::lower(fusion_config::path::PurePath::new(&src.to_string_lossy()).suffix());
        row.insert(s("path"), s(&src.to_string_lossy()));
        row.insert(s("ext"), s(ext.trim_start_matches('.')));
        row.insert(s("has_video"), get(&info, "has_video"));
        row.insert(s("bit_rate"), get(&info, "bit_rate"));
        row.insert(s("size"), get(&fs, "size"));
        row.insert(s("duration"), get(&info, "duration"));
        let cache = crate::work::cache_dir();
        let mtime = get(&fs, "mtime_ns");
        if matches!(get(&info, "has_audio"), Py::Bool(false))
            || !fusion_reads::listening::wanted(&row)
            || fusion_reads::listening::ready(&cache, mid, &mtime).is_some()
        {
            return;
        }
        let dest = fusion_reads::listening::path_for(&cache, mid, &mtime);
        let (setting, from) = (
            self.c.ffmpeg_path.clone(),
            src.to_string_lossy().into_owned(),
        );
        let made = tokio::task::spawn_blocking(move || {
            fusion_reads::listening::make(&setting, &from, &dest, "")
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.message));
        if let Err(e) = made {
            self.say(&format!("{}: no listening copy ({e})", file_name(src)));
        }
    }

    // -- one file ------------------------------------------------------------------ //
    /// A file done before still has something to do: catalogue it, index its voices, translate it.
    async fn background_work(&self, src: &Path, out: &Outputs) -> bool {
        if self.c.translate && !self.features.off("translate") && self.needs_translation(out) {
            return true;
        }
        let Some(store) = self.store() else {
            return false;
        };
        let row = store.media(&s(&resolve(src))).ok().flatten();
        let known = row.as_ref().is_some_and(|r| get(r, "kind").truthy());
        !known || self.backfill_wanted(row.as_ref()) || self.print_wanted(row.as_ref()).await
    }

    pub fn needs_translation(&self, out: &Outputs) -> bool {
        if self.c.existing == "overwrite" || size(&out.translation) < 2 {
            return true;
        }
        self.c.has_output("srt") && size(&out.srt) > 1 && size(&out.translation_srt) < 2
    }

    /// A transcribed file's voices still need indexing (never indexed, or by another voice model).
    /// A file an earlier run found silent (its `.transcription.skipped` marker) that the catalogue doesn't
    /// know yet: catalogued as no speech, so the watcher counts it as done and doesn't hand it to a run
    /// again after every restart (a run that then did nothing but say "0 transcribed").
    async fn catalogue_no_speech(self: &Rc<Batch>, src: &Path, marker: &Path) {
        let Some(store) = self.store() else {
            return;
        };
        let row = store.media(&s(&resolve(src))).ok().flatten();
        if row.as_ref().is_some_and(|r| get(r, "kind").truthy()) {
            return;
        }
        let why = pycompat::strip(&read_lossy(marker)).to_string();
        let why = if why.is_empty() {
            "no speech earlier".to_string()
        } else {
            why
        };
        let o = Outcome::new(src, "no speech", format!("no speech: {why}"));
        let info = Rc::new(RefCell::new(Dict::new()));
        self.record_db(src, &o, &info, None, None, None, "run")
            .await;
    }

    pub fn backfill_wanted(&self, row: Option<&Dict>) -> bool {
        self.store().is_some()
            && self.c.backfill_voices
            && self.voices_wanted()
            && !row.is_some_and(|r| {
                get(r, "voice_model").str_value() == Some(fusion_ml::voice::MODEL_ID)
            })
    }

    pub async fn process(
        self: &Rc<Batch>,
        src: &Path,
        deferred: bool,
        lane: i64,
        background: bool,
    ) -> Option<Outcome> {
        let (t0, out) = (now(), outputs(src));
        let info = Rc::new(RefCell::new(Dict::new()));
        let result = self
            .process_inner(src, deferred, lane, background, t0, &out, &info)
            .await;
        let outcome = match result {
            Ok(o) => o,
            // filling gaps (ADR-133) never changes what the catalogue has unless lines are added
            Err(e) if self.c.fill_gaps => Some(super::gaps::not_filled(src, e)),
            Err(Stop::Skip(why)) => {
                if let Err(e) = write_atomic(&out.skipped, &format!("{why}\n")) {
                    self.say(&format!(
                        "can't write {}: {}",
                        file_name(&out.skipped),
                        fusion_config::path::os_error(&e, &out.skipped.to_string_lossy()).message
                    ));
                }
                self.forget(src);
                let o = Outcome::new(src, "no speech", format!("no speech: {why}"))
                    .timed(now() - t0, 0.0);
                self.record_db(src, &o, &info, None, None, None, "run")
                    .await;
                Some(o)
            }
            Err(Stop::VoicesOnly {
                reason,
                vp,
                audio_s,
            }) => {
                self.forget(src);
                let o = Outcome::new(
                    src,
                    "voices",
                    format!("voices indexed, not transcribed: {reason}"),
                )
                .timed(now() - t0, audio_s);
                self.record_db(src, &o, &info, None, None, vp.as_deref(), "run")
                    .await;
                Some(o)
            }
            Err(Stop::Deferred { reason, last }) => {
                let (kind, what) = if last {
                    ("english", "english, left for later")
                } else {
                    ("deferred", "deferred")
                };
                let o = Outcome::new(src, kind, format!("{what}: {reason}")).timed(now() - t0, 0.0);
                self.record_db(src, &o, &info, None, None, None, "run")
                    .await;
                Some(o)
            }
            Err(Stop::Abandoned(why)) => Some(Outcome::new(
                src,
                "not run",
                if why.is_empty() {
                    "not run".to_string()
                } else {
                    format!("not run: {why}")
                },
            )),
            Err(Stop::Reuse { dup, audio_key }) => {
                // its sound, decoded, is a recording done before
                self.reuse(src, &out, &dup, t0, &info, lane, audio_key)
                    .await
            }
            Err(Stop::Park(key)) => {
                let other = self.holding.borrow().get(&key).map(|p| file_name(p));
                self.park_key.borrow_mut().insert(src.to_path_buf(), key);
                Some(Outcome::new(
                    src,
                    "parked",
                    format!(
                        "waits for {} (the same recording)",
                        other.unwrap_or_else(|| "its copy".into())
                    ),
                ))
            }
            Err(Stop::Failed(_)) if !src.exists() => {
                // moved, renamed or deleted while it was read (a copy still arriving, a temporary
                // file): not a failure; the file it became is found on its own
                Some(gone(src))
            }
            Err(Stop::Failed(f)) if invalid_source(src, &f) => {
                // the file itself is broken (can't be decoded, 0 bytes): an invalid source, not a failure (ADR-104)
                log::warn!("{} is an invalid source file: {}", src.display(), f.text());
                let mut o = Outcome::new(
                    src,
                    fusion_catalogue::invalid::KIND,
                    format!("{}{}", fusion_catalogue::invalid::STATUS_PREFIX, f.text()),
                )
                .timed(now() - t0, 0.0);
                o.trace = f.trace();
                self.record_db(src, &o, &info, None, None, None, "run")
                    .await;
                Some(o)
            }
            Err(Stop::Failed(f)) => {
                // report and keep going with the other files
                log::error!("{} failed: {}", src.display(), f.text());
                let mut o = Outcome::new(src, "failed", format!("FAILED: {}", f.text()))
                    .timed(now() - t0, 0.0);
                o.trace = f.trace();
                self.record_db(src, &o, &info, None, None, None, "run")
                    .await;
                Some(o)
            }
        };
        self.let_go(src);
        self.state().clear(lane);
        if let Some(Py::Dict(timings)) = info.borrow().get_str("timings") {
            let mut stage_s = self.stage_s.borrow_mut();
            for (k, v) in timings.iter() {
                let stage = k.to_str();
                if stage.ends_with("_pieces") || !matches!(v, Py::Float(_) | Py::Int(_)) {
                    continue;
                }
                let key = if stage.starts_with("whisper") {
                    "whisper".to_string()
                } else {
                    stage
                };
                let secs = crate::work::number(v);
                match stage_s.iter_mut().find(|(k, _)| *k == key) {
                    Some(e) => e.1 += secs,
                    None => stage_s.push((key, secs)),
                }
            }
        }
        outcome
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "process's state, as the original's locals"
    )]
    async fn process_inner(
        self: &Rc<Batch>,
        src: &Path,
        deferred: bool,
        lane: i64,
        background: bool,
        t0: f64,
        out: &Outputs,
        info: &Rc<RefCell<Dict>>,
    ) -> Res<Option<Outcome>> {
        let c = &self.c;
        if self.stopping.get() {
            return Ok(Some(Outcome::new(src, "not run", "not run")));
        }
        if !src.exists() {
            return Ok(Some(gone(src)));
        }
        let (verdict, why) = self.decide(src, out).await?;
        let key = self.keys.borrow_mut().remove(src);
        match verdict.as_str() {
            "no speech" | "in db" => {
                if verdict == "no speech" {
                    self.catalogue_no_speech(src, &out.skipped).await;
                }
                return Ok(Some(Outcome::new(
                    src,
                    "skipped",
                    format!("skipped: {why}"),
                )));
            }
            "reuse" => {
                let dup = self.same.borrow_mut().remove(src).unwrap_or_default();
                return Ok(self.reuse(src, out, &dup, t0, info, lane, None).await);
            }
            "done" => {
                if !background && self.background_work(src, out).await {
                    return Ok(Some(Outcome::new(src, "background", ""))); // the background lane does it
                }
                let (note, audio_s) = self.backfill(src, out, lane).await;
                if c.translate && !self.features.off("translate") && self.needs_translation(out) {
                    let mut done = vec!["already transcribed".to_string()];
                    if !note.is_empty() {
                        done.push(note);
                    }
                    let (b, src2, out2) = (self.clone(), src.to_path_buf(), out.clone());
                    self.spawn(async move {
                        b.finish(
                            &src2, &out2, done, t0, audio_s, None, None, None, None, None,
                        )
                        .await
                    });
                    return Ok(None);
                }
                let status = format!(
                    "skipped: {why}{}",
                    if note.is_empty() {
                        String::new()
                    } else {
                        format!("; {note}")
                    }
                );
                return Ok(Some(
                    Outcome::new(src, "skipped", status).timed(now() - t0, audio_s),
                ));
            }
            _ => {}
        }
        if !deferred
            && !c.fill_gaps
            && let Some(r) = self.load_resume(src)
        {
            return Err(Stop::Deferred {
                reason: format!("{} (probed in an earlier run)", r.reason),
                last: c.only_urdu,
            });
        }
        if let Some(key) = key.filter(|_| self.dedup()) {
            self.hold(src, &key)?; // a copy of it being transcribed in another lane: this one waits (Park)
            if let Some(store) = self.store()
                && let Some(dup) = store.same_audio(&s(&key), &s(&resolve(src)))?
            {
                // done meanwhile, as another copy
                return Ok(self.reuse(src, out, &dup, t0, info, lane, None).await);
            }
        }
        if c.existing != "overwrite" && Batch::old_outputs(out) {
            let moved = self.backup(out);
            if !moved.is_empty() {
                info.borrow_mut()
                    .insert(s("backup"), Py::List(moved.iter().map(|m| s(m)).collect()));
            }
        }
        let (label, audio_s, segs, speakers, vp) =
            self.transcribe(src, out, deferred, lane, info).await?;
        if c.fill_gaps {
            self.forget(src);
            let added = self.merge_gaps(src, &segs, &speakers, vp.as_ref(), info)?;
            let mut o = Batch::filled(src, added, audio_s);
            o.secs = now() - t0;
            return Ok(Some(o));
        }
        unlink(&out.skipped);
        self.forget(src);
        let nspk = speakers.iter().flatten().collect::<HashSet<_>>().len();
        let (resumed_s, heard_s, parts) = {
            let i = info.borrow();
            let n = |k: &str| i.get_str(k).map_or(0.0, crate::work::number);
            let parts: Vec<Dict> = match i.get_str("reused_parts") {
                Some(Py::List(v)) => v.iter().map(|u| dict(u.clone())).collect(),
                _ => Vec::new(),
            };
            (n("resumed_s"), n("reused_s"), parts)
        };
        let mut msg = format!("transcribed ({label}) {}", fmt(audio_s));
        if nspk > 0 {
            msg += &format!(", {nspk} speaker{}", if nspk != 1 { "s" } else { "" });
        }
        if resumed_s != 0.0 {
            msg += &format!(", resumed after {}", fmt(resumed_s));
        }
        if !parts.is_empty() {
            let lines: i64 = parts
                .iter()
                .map(|u| fusion_reads::db::i(&get(u, "lines")).unwrap_or(0))
                .sum();
            let mut names: Vec<String> = Vec::new();
            for u in &parts {
                let name = get(u, "name").to_str();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            msg += &format!(
                ", {} of it heard before: {lines} lines reused from {}",
                fmt(heard_s),
                names.join(", ")
            );
        }
        let done = vec![msg];
        let reused_s = if parts.is_empty() { 0.0 } else { heard_s };
        // speed: this run's whisper only
        let audio_s = (audio_s - resumed_s - reused_s).max(0.0);
        let mid = self
            .record_db(
                src,
                &Outcome::new(src, "ok", done.join(", ")),
                info,
                Some(&segs),
                Some(&speakers),
                vp.as_ref(),
                "run",
            )
            .await;
        let (made, key) = {
            let mut i = info.borrow_mut();
            (
                i.remove_str("_print"),
                get(&dict(get(&i, "meta")), "content_key"),
            )
        };
        self.keep_print(mid, made, key).await;
        if !parts.is_empty() {
            self.reused_parts.set(self.reused_parts.get() + 1);
        }
        if c.translate && !self.features.off("translate") && self.needs_translation(out) {
            let (b, src2, out2, info2) =
                (self.clone(), src.to_path_buf(), out.clone(), info.clone());
            let extra = (reused_s != 0.0).then_some((false, reused_s));
            self.spawn(async move {
                b.finish(
                    &src2,
                    &out2,
                    done,
                    t0,
                    audio_s,
                    mid,
                    Some(segs),
                    Some(speakers),
                    Some(info2),
                    extra,
                )
                .await;
            });
            return Ok(None);
        }
        let mut o = Outcome::new(src, "ok", done.join(", ")).timed(now() - t0, audio_s);
        o.media_s = reused_s;
        Ok(Some(o))
    }

    /// The transcription itself: prepare, the speech check, who speaks, the language probe, the pieces
    /// on the GPU, voiceprints alongside, cleanup and the outputs.
    async fn transcribe(
        self: &Rc<Batch>,
        src: &Path,
        out: &Outputs,
        deferred: bool,
        lane: i64,
        info: &Rc<RefCell<Dict>>,
    ) -> Res<Transcribed> {
        let c = &self.c;
        // --fill-gaps (ADR-133): only what the catalogue's lines don't cover, whoever speaks in it
        let fill = if c.fill_gaps {
            self.private.borrow_mut().insert(src.to_path_buf()); // no partial: never a transcript of its own
            Some(self.have(src)?)
        } else {
            None
        };
        let resume = if deferred && fill.is_none() {
            self.resume.borrow().get(src).cloned()
        } else {
            None
        };
        let part0 = if fill.is_some() {
            None
        } else {
            self.load_partial(src)
        };
        let tmp = self.tempdir()?;
        let mut job = Job::new(src, &tmp.path, lane, info.clone());
        job.dedup = self.dedup();
        job.prints = self.prints().is_some();
        let job = Rc::new(job);
        let fresh = resume.is_none() && part0.is_none();
        self.prepare(&job, true).await?;
        self.checkpoint(&job)?;
        if resume.is_some() || part0.is_some() {
            // decisions already made for this file: keep them, so every piece agrees
            {
                let mut st = job.st.borrow_mut();
                (st.use_vad, st.note) = match (&resume, &part0) {
                    (Some(r), _) => (r.use_vad, r.note.clone()),
                    (None, Some(p)) => (p.use_vad, p.note.clone()),
                    (None, None) => (st.use_vad, st.note.clone()),
                };
            }
            if let Some(p) = &part0 {
                let mut i = info.borrow_mut();
                for (k, v) in p.info.iter() {
                    if !matches!(v, Py::None) {
                        i.insert(k.clone(), v.clone());
                    }
                }
            }
            if job.st.borrow().use_vad {
                self.stage(&job, "vad", None);
                let prepared = job.st.borrow().prepared.clone().unwrap_or_default();
                let a = self
                    .cpu_pool
                    .call(job.prio, move |m| {
                        crate::work::analyse(m, &prepared, false, true)
                    })
                    .await?;
                job.st.borrow_mut().spans = a.spans;
            }
        } else {
            self.speech_check(&job).await?;
        }
        self.checkpoint(&job)?;
        let resumed = part0.as_ref().is_some_and(|p| !p.done.is_empty());
        let part = RefCell::new(match part0 {
            Some(p) => {
                if resumed {
                    self.say(&format!("{}: {}", file_name(src), Batch::resumed_note(&p)));
                    info.borrow_mut()
                        .insert(s("resumed_s"), Py::Float(round(p.seconds(), 1)));
                }
                p
            }
            None => {
                let (use_vad, note) = {
                    let st = job.st.borrow();
                    (st.use_vad, st.note.clone())
                };
                let mut pinfo = Dict::new();
                pinfo.insert(s("speech"), get(&info.borrow(), "speech"));
                Partial {
                    fingerprint: fingerprint(&self.cfg, src)?,
                    use_vad,
                    note,
                    info: pinfo,
                    done: Vec::new(),
                }
            }
        });
        let mut gate_vp = None;
        let mut keep: Option<HashSet<String>> = None;
        let mut drop: HashSet<String> = HashSet::new();
        let decided = resume.is_some() || !part.borrow().done.is_empty();
        if let Some(have) = &fill {
            self.mute_covered(&job, &tmp.path, have).await?;
        } else if self.gating() && (!decided || !self.voice_rules.borrow().is_empty()) {
            // who speaks decides what's transcribed: voiceprints before any whisper
            self.stage(&job, "voiceprints", None);
            gate_vp = self.voiceprints(&job).await?;
            let d = {
                let mut i = info.borrow_mut();
                self.voice_decision(gate_vp.as_ref(), decided, &mut i)?
            };
            if !d.why.is_empty() {
                let audio_s = job.st.borrow().audio_s;
                return Err(Stop::VoicesOnly {
                    reason: d.why,
                    vp: gate_vp.map(Box::new),
                    audio_s,
                });
            }
            (keep, drop) = (d.keep, d.drop);
            if let Some(vp) = &gate_vp
                && (keep.is_some() || !drop.is_empty())
            {
                self.private.borrow_mut().insert(src.to_path_buf());
                let prepared = job.st.borrow().prepared.clone().unwrap_or_default();
                if prepared.starts_with(&tmp.path) {
                    let (turns, k2, d2) = (vp.turns.clone(), keep.clone(), drop.clone());
                    self.cpu_pool
                        .call(job.prio, move |_| {
                            crate::work::mute(&prepared, &turns, k2.as_ref(), &d2)
                        })
                        .await?;
                }
            }
        }
        if info.borrow().get_str("_print").is_some_and(Py::truthy)
            && fresh
            && fill.is_none()
            && part.borrow().done.is_empty()
        {
            self.reuse_parts(&job, &part).await?; // lines heard before in another recording: pieces done
        }
        let sr = i64::from(A::SR);
        let target = (c.checkpoint_minutes * 60.0 * sr as f64) as i64;
        // Language probe: transcribe the opening (ending at a pause); if it reads English, defer the file
        // so Roman Urdu goes first. A deferred file comes back for its tail only.
        let probe = if deferred || fill.is_some() {
            0.0
        } else {
            c.language_probe_seconds
        };
        let mut head: Vec<Seg> = Vec::new();
        let mut start = 0;
        let samples = job.st.borrow().samples;
        let probed_before = part.borrow().info.get_str("probe").is_some_and(Py::truthy);
        if let Some(r) = &resume {
            head = r.head.clone();
            let at = (job.st.borrow().to_original.inverse(r.split_at) * sr as f64).round_ties_even()
                as i64;
            start = at.max(0).min(samples);
        } else if !part.borrow().done.is_empty() || probed_before {
            // an earlier run probed this file (Roman Urdu) and saved pieces
        } else if probe != 0.0 && samples as f64 > probe * 1.5 * sr as f64 {
            let choose = A::choose_split((probe * sr as f64) as i64, samples, job.cut_points());
            let first = self.whisper(&job, 0, choose, "head", false).await?;
            let texts: Vec<String> = first.iter().map(|x| x.2.clone()).collect();
            let (label, share, hits) = T::language_probe(&texts);
            let mut p = Dict::new();
            p.insert(s("label"), s(label));
            p.insert(s("urdu_share"), Py::Float(round(share, 3)));
            p.insert(s("hits"), int(hits as i64));
            p.insert(s("seconds"), Py::Float(round(choose as f64 / sr as f64, 1)));
            info.borrow_mut().insert(s("probe"), Py::Dict(p.clone()));
            let split = job
                .st
                .borrow()
                .to_original
                .call(choose as f64 / sr as f64, false);
            if label == "english" {
                let reason = format!(
                    "English in first {:.0}s (roman-urdu share {share:.2}, {hits} hits)",
                    choose as f64 / sr as f64
                );
                let (use_vad, note) = {
                    let st = job.st.borrow();
                    (st.use_vad, st.note.clone())
                };
                self.defer(
                    src,
                    Resume {
                        fingerprint: fingerprint(&self.cfg, src)?,
                        split_at: split,
                        use_vad,
                        note,
                        reason: reason.clone(),
                        head: first,
                    },
                );
                return Err(Stop::Deferred {
                    reason,
                    last: c.only_urdu,
                });
            }
            let end = round(
                job.st
                    .borrow()
                    .to_original
                    .call(choose as f64 / sr as f64, true),
                3,
            );
            {
                let mut pt = part.borrow_mut();
                pt.info.insert(s("probe"), Py::Dict(p));
                pt.done.push((0.0, end, first));
            }
            job.st.borrow_mut().done_samples = choose;
            if target > 0 && samples - choose > target {
                self.save_partial(src, &part.borrow()); // long enough to be worth resuming
            }
        }
        if let Some(r) = &resume {
            // pieces saved for this file's tail only
            part.borrow_mut().done.retain(|d| d.0 >= r.split_at - 0.5);
        }
        let pieces = self.plan_pieces(&job, start, &part.borrow());
        job.st.borrow_mut().done_samples = samples - pieces.iter().map(|(a, b)| b - a).sum::<i64>();
        let save = target > 0 && (pieces.len() > 1 || resumed);
        // filling gaps: the turns the catalogue keeps name the new lines' speakers (same labels as the old)
        let known_turns = fill
            .as_ref()
            .map(|h| h.turns.clone())
            .filter(|t| !t.is_empty());
        let vtask = if self.voices_wanted() && gate_vp.is_none() && known_turns.is_none() {
            let (b, j) = (self.clone(), job.clone());
            Some(tokio::task::spawn_local(
                async move { b.voiceprints(&j).await },
            ))
        } else {
            None
        };
        let ran: Res<()> = async {
            if pieces.len() == 1 && !save && part.borrow().done.is_empty() {
                let (a, b) = pieces[0];
                let whole = self
                    .whisper(&job, a, b, if start != 0 { "tail" } else { "all" }, false)
                    .await?;
                let srf = sr as f64;
                let (t0, t1) = {
                    let st = job.st.borrow();
                    (
                        st.to_original.call(a as f64 / srf, false),
                        st.to_original.call(b as f64 / srf, true),
                    )
                };
                part.borrow_mut()
                    .done
                    .push((round(t0, 3), round(t1, 3), whole));
            } else if !pieces.is_empty() {
                self.run_pieces(&job, &pieces, &part, save).await?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = ran {
            if let Some(t) = vtask {
                t.abort();
            }
            return Err(e);
        }
        let mut done = part.borrow().done.clone();
        done.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut segs = head;
        segs.extend(done.into_iter().flat_map(|(_, _, ss)| ss));
        let texts: Vec<String> = segs.iter().map(|x| x.2.clone()).collect();
        let (label, share, hits) = T::language_probe(&texts);
        if c.only_urdu && label == "english" && resume.is_none() && fill.is_none() {
            // short files have no probe: the whole transcript was the probe
            let (use_vad, note, audio_s) = {
                let st = job.st.borrow();
                (st.use_vad, st.note.clone(), st.audio_s)
            };
            self.defer(
                src,
                Resume {
                    fingerprint: fingerprint(&self.cfg, src)?,
                    split_at: audio_s + 1.0,
                    use_vad,
                    note,
                    reason: format!("English ({hits} hits)"),
                    head: segs.clone(),
                },
            );
            unlink(&out.partial); // all of it is in the marker now
            if let Some(t) = vtask {
                t.abort();
            }
            return Err(Stop::Deferred {
                reason: format!("English (roman-urdu share {share:.2}, {hits} hits)"),
                last: true,
            });
        }
        let label = fusion_reads::lang::of_transcript(&texts, label);
        let mut vp = gate_vp;
        if let Some(t) = vtask {
            self.stage(&job, "voiceprints", None);
            match t.await {
                Ok(Ok(v)) => vp = v,
                Ok(Err(Stop::Failed(f))) => self.say(&format!(
                    "{}: voiceprints failed ({}: {}); transcript kept",
                    file_name(src),
                    f.kind,
                    f.message
                )),
                Ok(Err(other)) => return Err(other),
                Err(e) => self.say(&format!(
                    "{}: voiceprints failed ({e}); transcript kept",
                    file_name(src)
                )),
            }
        }
        let (audio_s, note) = {
            let st = job.st.borrow();
            (st.audio_s, st.note.clone())
        };
        drop_job(job, tmp);
        let mut lang = Dict::new();
        lang.insert(s("label"), s(&label));
        lang.insert(s("urdu_share"), Py::Float(round(share, 3)));
        lang.insert(s("hits"), int(hits as i64));
        info.borrow_mut().insert(s("language"), Py::Dict(lang));
        let mut segs = if c.cleanup {
            T::clean_segments(&segs, &label)
        } else {
            segs.into_iter()
                .filter(|x| !pycompat::strip(&x.2).is_empty())
                .map(|(a, b, t)| (a, b, pycompat::strip(&t).to_string()))
                .collect()
        };
        if fill.is_some() {
            // merged into the catalogue by the caller; nothing of its own is written here
            let speakers = match (&known_turns, &vp) {
                (Some(turns), _) => super::gaps::speakers_from_turns(&segs, turns),
                (None, Some(vp)) => super::gaps::speakers_from_turns(&segs, &vp.turns_s),
                (None, None) => vec![None; segs.len()],
            };
            return Ok((label.to_string(), audio_s, segs, speakers, vp));
        }
        if segs.is_empty() {
            return Err(Stop::Skip("no speech after VAD/cleanup".into()));
        }
        let mut speakers: Vec<Option<String>> = match &vp {
            Some(vp) => {
                let times: Vec<(Option<f64>, Option<f64>)> =
                    segs.iter().map(|x| (x.0, x.1)).collect();
                fusion_ml::voice::assign_speakers(&times, &vp.turns_s, 2.0)
            }
            None => vec![None; segs.len()],
        };
        if vp.is_some() && (keep.is_some() || !drop.is_empty()) {
            // any line still from someone left out goes too
            let before = segs.len() as i64;
            let kept: Vec<(Seg, Option<String>)> = segs
                .into_iter()
                .zip(speakers)
                .filter(|(_, sp)| {
                    let k = keep
                        .as_ref()
                        .is_none_or(|k| sp.as_ref().is_some_and(|x| k.contains(x)));
                    k && !sp.as_ref().is_some_and(|x| drop.contains(x))
                })
                .collect();
            {
                let mut i = info.borrow_mut();
                let mut vr = match i.get_str("voice_rules") {
                    Some(Py::Dict(d)) => d.clone(),
                    _ => Dict::new(),
                };
                vr.insert(s("lines_left_out"), int(before - kept.len() as i64));
                i.insert(s("voice_rules"), Py::Dict(vr));
            }
            if kept.is_empty() {
                return Err(Stop::VoicesOnly {
                    reason: "only voices the voice rules leave out speak in it".into(),
                    vp: vp.map(Box::new),
                    audio_s,
                });
            }
            (segs, speakers) = kept.into_iter().unzip();
        }
        self.write_outputs(src, out, &segs, &speakers, info, None)?;
        let label = if note.is_empty() {
            label.to_string()
        } else {
            format!("{label}; {note}")
        };
        Ok((label, audio_s, segs, speakers, vp))
    }

    pub fn write_outputs(
        &self,
        src: &Path,
        out: &Outputs,
        segs: &[Seg],
        speakers: &[Option<String>],
        info: &Rc<RefCell<Dict>>,
        translations: Option<&[String]>,
    ) -> Res<()> {
        let c = &self.c;
        let mut written = Vec::new();
        let w = |p: &Path, text: &str| write_atomic(p, text).map_err(|e| io(e, p));
        let srt = if c.has_output("srt") {
            T::to_srt(segs)
        } else {
            String::new()
        };
        if !srt.is_empty() {
            w(&out.srt, &srt)?;
            written.push(out.srt.clone());
        } else if translations.is_none() {
            unlink(&out.srt); // an older .srt would no longer match the new transcript
        }
        if c.has_output("dialog") && speakers.iter().any(Option::is_some) {
            w(&out.dialog, &T::to_dialog(segs, speakers, None))?;
            written.push(out.dialog.clone());
        }
        if c.has_output("json") {
            let i = info.borrow();
            let mut extra = Dict::new();
            extra.insert(s("language"), get(&i, "language"));
            extra.insert(s("media"), get(&dict(get(&i, "meta")), "info"));
            extra.insert(s("quality"), get(&i, "quality"));
            extra.insert(s("restore"), get(&i, "restore"));
            extra.insert(s("speech"), get(&i, "speech"));
            let doc = T::transcript_doc(
                &src.to_string_lossy(),
                segs,
                speakers,
                translations,
                Some(&extra),
            );
            drop(i);
            w(&out.json, &doc)?;
            written.push(out.json.clone());
        }
        if translations.is_none() {
            let text = segs
                .iter()
                .map(|x| x.2.as_str())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            w(&out.transcript, &text)?; // the commit point
            written.push(out.transcript.clone());
        }
        let mut i = info.borrow_mut();
        let mut outs = match i.get_str("outputs") {
            Some(Py::List(v)) => v.clone(),
            _ => Vec::new(),
        };
        outs.extend(written.iter().map(|p| s(&p.to_string_lossy())));
        i.insert(s("outputs"), Py::List(outs));
        Ok(())
    }

    /// The same recording was done before as another file: this one gets its own entry in the catalogue
    /// with that one's transcript, speakers, translation and AI notes as its own, and its files next to
    /// it. Nothing is transcribed. Changing one afterwards leaves the other as it is.
    #[expect(clippy::too_many_arguments, reason = "the original's reuse")]
    async fn reuse(
        self: &Rc<Batch>,
        src: &Path,
        out: &Outputs,
        dup: &Dict,
        t0: f64,
        info: &Rc<RefCell<Dict>>,
        lane: i64,
        audio_key: Option<String>,
    ) -> Option<Outcome> {
        let dup_path = get(dup, "path").to_str();
        let dup_name = match get(dup, "name") {
            v if v.truthy() => v.to_str(),
            _ => file_name(Path::new(&dup_path)),
        };
        let how = if audio_key.is_some() {
            "the same sound"
        } else {
            "the same file"
        };
        let status = format!("reused the transcript of {dup_name} ({how}), nothing transcribed");
        self.state()
            .lane(lane, &file_name(src), "reuse", None, None);
        let done: Res<Option<Outcome>> = async {
            let store = self.store().ok_or_else(|| Stop::failed("RuntimeError", "no catalogue"))?;
            if Batch::old_outputs(out) {
                // an earlier go at it, too small to count
                let moved = self.backup(out);
                if !moved.is_empty() {
                    info.borrow_mut().insert(s("backup"), Py::List(moved.iter().map(|m| s(m)).collect()));
                }
            }
            let meta = match info.borrow().get_str("meta") {
                Some(Py::Dict(m)) if !m.is_empty() => Some(m.clone()),
                _ => None,
            };
            let meta = match meta {
                Some(m) => m,
                None => self.metadata(src, None).await?,
            };
            info.borrow_mut().insert(s("meta"), Py::Dict(meta.clone()));
            let path = fusion_config::path::PurePath::new(&resolve(src));
            let key = audio_key.as_deref().map_or(Py::None, s);
            let mid = store.upsert_media(
                &path,
                &dict(get(&meta, "fs")),
                &dict(get(&meta, "info")),
                &get(&meta, "content_key"),
                &get(&meta, "probe"),
                &get(&meta, "archive"),
                &key,
            )?;
            let mut settings = self.cfg.as_dict();
            settings.remove_str("inputs");
            let mut f = Dict::new();
            f.insert(s("kind"), get(dup, "kind"));
            f.insert(s("status"), s(&status));
            f.insert(s("source"), s("reused"));
            f.insert(s("settings"), Py::Dict(settings));
            f.insert(s("timings"), Py::None);
            f.insert(s("outputs"), Py::None);
            f.insert(s("error"), Py::None);
            let run = self.run_id.get().map_or(Py::None, int);
            store.save_result(&int(mid), &run, &f)?;
            let dup_id = fusion_reads::db::i(&get(dup, "id")).unwrap_or(0);
            let n = store.reuse_transcription(dup_id, mid, &key)?;
            self.listening_copy(src, mid, &meta).await;
            self.forget(src); // what an earlier go at it left for resuming
            unlink(&out.partial);
            let length = crate::work::number(&get(&dict(get(&meta, "info")), "duration"));
            if get(dup, "kind").str_value() == Some("no speech") {
                write_atomic(&out.skipped, &format!("no speech in it (the same recording as {dup_path})\n"))
                    .map_err(|e| io(e, &out.skipped))?;
                let mut o = Outcome::new(src, "no speech", format!("no speech: {status}")).timed(now() - t0, 0.0);
                o.reused = true;
                o.media_s = length;
                return Ok(Some(o));
            }
            let rows: Vec<Dict> = store
                .segments(&int(mid))?
                .into_iter()
                .filter(|r| get(r, "text").truthy())
                .collect();
            let (segs, speakers, translations) = rows_to_segs(&rows);
            let r = store
                .with(|db| {
                    db.one(
                        "SELECT language, urdu_share, probe_hits, quality, speech, restore FROM results WHERE media_id = ?",
                        &[int(mid)],
                    )
                })?
                .unwrap_or_default();
            {
                let mut i = info.borrow_mut();
                let mut lang = Dict::new();
                lang.insert(s("label"), get(&r, "language"));
                lang.insert(s("urdu_share"), get(&r, "urdu_share"));
                lang.insert(s("hits"), get(&r, "probe_hits"));
                i.insert(s("language"), Py::Dict(lang));
                for k in ["quality", "speech", "restore"] {
                    let v = get(&r, k);
                    let parsed = if v.truthy() {
                        pycompat::json_loads(&v.to_str()).unwrap_or(Py::None)
                    } else {
                        Py::None
                    };
                    i.insert(s(k), parsed);
                }
            }
            self.write_outputs(src, out, &segs, &speakers, info, None)?;
            let lines: Vec<String> = translations.iter().map(Py::to_str).collect();
            if !segs.is_empty() && translations.iter().all(Py::truthy) {
                // translated there: the same translation here
                write_atomic(&out.translation, &(lines.join("\n") + "\n")).map_err(|e| io(e, &out.translation))?;
                let mut extra = vec![s(&out.translation.to_string_lossy())];
                if self.c.has_output("srt") && size(&out.srt) > 1 {
                    let tsegs: Vec<Seg> = segs.iter().zip(&lines).map(|((a, b, _), l)| (*a, *b, l.clone())).collect();
                    write_atomic(&out.translation_srt, &T::to_srt(&tsegs)).map_err(|e| io(e, &out.translation_srt))?;
                    extra.push(s(&out.translation_srt.to_string_lossy()));
                }
                let mut i = info.borrow_mut();
                let mut outs = match i.get_str("outputs") {
                    Some(Py::List(v)) => v.clone(),
                    _ => Vec::new(),
                };
                outs.extend(extra);
                i.insert(s("outputs"), Py::List(outs));
            }
            unlink(&out.skipped);
            fusion_reads::catalog::write_sidecars(&store, mid)?; // with the names its voices have
            let outs = match info.borrow().get_str("outputs") {
                Some(Py::List(v)) => v.clone(),
                _ => Vec::new(),
            };
            store.set_outputs(&int(mid), &outs)?;
            let done = vec![format!("{status}: {n} line{}", if n != 1 { "s" } else { "" })];
            if self.c.translate && !self.features.off("translate") && self.needs_translation(out) {
                let (b, src2, out2, info2) = (self.clone(), src.to_path_buf(), out.clone(), info.clone());
                self.spawn(async move {
                    b.finish(&src2, &out2, done, t0, 0.0, Some(mid), Some(segs), Some(speakers), Some(info2), Some((true, length)))
                        .await;
                });
                return Ok(None);
            }
            let mut o = Outcome::new(src, "ok", done[0].clone()).timed(now() - t0, 0.0);
            o.reused = true;
            o.media_s = length;
            Ok(Some(o))
        }
        .await;
        match done {
            Ok(o) => o,
            Err(e) => {
                // report it; the file stays as it was
                let f = match e {
                    Stop::Failed(f) => f,
                    other => Fail {
                        kind: "Error".into(),
                        message: format!("{other:?}"),
                        detail: String::new(),
                    },
                };
                let msg = format!("{}: {}", f.kind, f.message);
                log::error!(
                    "{}: reusing the transcript of {dup_path} failed: {msg}",
                    src.display()
                );
                let mut o = Outcome::new(
                    src,
                    "failed",
                    format!("FAILED: reusing the transcript of {dup_path}: {msg}"),
                )
                .timed(now() - t0, 0.0);
                o.trace = f.trace();
                self.record_db(src, &o, info, None, None, None, "run").await;
                Some(o)
            }
        }
    }

    /// A file transcribed before (by pytts, or by anything that left our outputs): put it in the
    /// catalogue if it isn't, and index its voices if they aren't (nothing is re-transcribed). The note
    /// for the status line, and the media seconds processed.
    async fn backfill(self: &Rc<Batch>, src: &Path, out: &Outputs, lane: i64) -> (String, f64) {
        let Some(store) = self.store() else {
            return (String::new(), 0.0);
        };
        let path = resolve(src);
        let row = store.media(&s(&path)).ok().flatten();
        let known = row.as_ref().is_some_and(|r| get(r, "kind").truthy());
        let want_voices = self.backfill_wanted(row.as_ref());
        let want_print = known && self.print_wanted(row.as_ref()).await;
        let row_id = row
            .as_ref()
            .and_then(|r| fusion_reads::db::i(&get(r, "id")));
        let row_key = row.as_ref().map_or(Py::None, |r| get(r, "content_key"));
        if known && !want_voices {
            if want_print {
                let made = self.print_only(src, lane).await;
                if made.is_some() {
                    self.keep_print(row_id, made, row_key).await;
                }
            }
            return (String::new(), 0.0);
        }
        let segs: Vec<Seg> = if known {
            store
                .segments(&row_id.map_or(Py::None, int))
                .map(|rows| rows_to_segs(&rows).0)
                .unwrap_or_default()
        } else if size(&out.srt) > 1 {
            T::parse_srt(&read_lossy(&out.srt))
                .into_iter()
                .map(|(timing, text)| {
                    let (a, b) = T::srt_seconds(&timing);
                    (a, b, text)
                })
                .collect()
        } else if size(&out.transcript) > 1 {
            pycompat::splitlines(&read_lossy(&out.transcript))
                .into_iter()
                .filter(|l| !pycompat::strip(l).is_empty())
                .map(|l| (None, None, l.to_string()))
                .collect()
        } else {
            Vec::new()
        };
        let info = Rc::new(RefCell::new(Dict::new()));
        let mut speakers: Vec<Option<String>> = vec![None; segs.len()];
        let (mut vp, mut audio_s, mut note) = (None, 0.0, String::new());
        if want_voices {
            match self.tempdir() {
                Ok(tmp) => {
                    let mut job = Job::new(src, &tmp.path, lane, info.clone());
                    job.prio = 2;
                    job.prints = want_print;
                    let job = Rc::new(job);
                    let got: Res<Option<Voiceprints>> = async {
                        self.prepare(&job, false).await?;
                        audio_s = job.st.borrow().audio_s;
                        let use_vad = self.c.vad && !self.features.off("vad");
                        job.st.borrow_mut().use_vad = use_vad;
                        if use_vad {
                            // Silero only: voices don't need the music check
                            self.stage(&job, "speech check", None);
                            let prepared = job.st.borrow().prepared.clone().unwrap_or_default();
                            let a = self
                                .cpu_pool
                                .call(job.prio, move |m| {
                                    crate::work::analyse(m, &prepared, false, true)
                                })
                                .await?;
                            job.st.borrow_mut().spans = a.spans;
                        }
                        self.stage(&job, "voiceprints", None);
                        self.voiceprints(&job).await
                    }
                    .await;
                    match got {
                        Ok(v) => vp = v,
                        Err(Stop::Skip(why)) => {
                            info.borrow_mut().insert(s("voice_model"), Py::None);
                            note = format!("no voices ({why})");
                        }
                        Err(Stop::Failed(f)) => self.say(&format!(
                            "{}: voices not indexed ({}: {})",
                            file_name(src),
                            f.kind,
                            f.message
                        )),
                        Err(other) => self.say(&format!(
                            "{}: voices not indexed ({other:?})",
                            file_name(src)
                        )),
                    }
                    drop(job);
                    drop(tmp);
                }
                Err(_) => self.say(&format!(
                    "{}: voices not indexed (no temporary folder)",
                    file_name(src)
                )),
            }
            if let Some(v) = &vp {
                let times: Vec<(Option<f64>, Option<f64>)> =
                    segs.iter().map(|x| (x.0, x.1)).collect();
                speakers = fusion_ml::voice::assign_speakers(&times, &v.turns_s, 2.0);
                if self.c.has_output("dialog") && speakers.iter().any(Option::is_some) {
                    let _ = write_atomic(&out.dialog, &T::to_dialog(&segs, &speakers, None));
                }
                let n = v.labels.iter().collect::<HashSet<_>>().len();
                note = format!(
                    "voices indexed ({n} speaker{})",
                    if n != 1 { "s" } else { "" }
                );
            } else if info.borrow().get_str("voice_model").is_some() && note.is_empty() {
                note = "no voices found".into();
            }
        }
        if !known {
            let texts: Vec<String> = segs.iter().map(|x| x.2.clone()).collect();
            let (label, share, hits) = T::language_probe(&texts);
            let label = fusion_reads::lang::of_transcript(&texts, label);
            {
                let mut i = info.borrow_mut();
                let mut lang = Dict::new();
                lang.insert(s("label"), s(&label));
                lang.insert(s("urdu_share"), Py::Float(round(share, 3)));
                lang.insert(s("hits"), int(hits as i64));
                i.insert(s("language"), Py::Dict(lang));
                let outs: Vec<Py> = out
                    .all()
                    .iter()
                    .filter(|p| p.is_file() && !is_marker(p))
                    .map(|p| s(&p.to_string_lossy()))
                    .collect();
                i.insert(s("outputs"), Py::List(outs));
            }
            let o = Outcome::new(src, "ok", "from existing outputs");
            self.record_db(
                src,
                &o,
                &info,
                Some(&segs),
                Some(&speakers),
                vp.as_ref(),
                "sidecar",
            )
            .await;
            let mid = store.media_id(&s(&path)).ok().flatten();
            if size(&out.translation) > 1
                && !segs.is_empty()
                && let Some(mid) = mid
            {
                let text = read_lossy(&out.translation);
                let lines: Vec<String> = pycompat::splitlines(&text)
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                if lines.len() == segs.len() {
                    let _ = store.save_translation(&int(mid), &lines);
                }
            }
            if note.is_empty() {
                note = "catalogued".into();
            }
        } else if info.borrow().get_str("voice_model").is_some() {
            let id = row_id.unwrap_or(0);
            let saved: Res<()> = (|| {
                if let Some(v) = &vp {
                    self.save_voice(id, v)?;
                    let spk: Vec<Py> = speakers.iter().map(opt_s).collect();
                    store.set_speakers(&int(id), &spk)?;
                    self.voices_indexed.set(self.voices_indexed.get() + 1);
                }
                store.set_voice_model(&int(id), &get(&info.borrow(), "voice_model"))?;
                Ok(())
            })();
            if let Err(Stop::Failed(f)) = saved {
                self.say(&format!(
                    "db: couldn't record the voices of {}: {}: {}",
                    file_name(src),
                    f.kind,
                    f.message
                ));
            }
        }
        if want_print {
            let made = info.borrow_mut().remove_str("_print");
            if made.as_ref().is_some_and(Py::truthy) {
                self.keep_print(row_id, made, row_key).await;
            }
        }
        (note, audio_s)
    }

    /// Translates outside the lanes, so a long translation never holds up the GPU feed.
    #[expect(clippy::too_many_arguments, reason = "the original's finish")]
    async fn finish(
        &self,
        src: &Path,
        out: &Outputs,
        mut done: Vec<String>,
        t0: f64,
        audio_s: f64,
        mid: Option<i64>,
        segs: Option<Vec<Seg>>,
        speakers: Option<Vec<Option<String>>>,
        info: Option<Rc<RefCell<Dict>>>,
        extra: Option<(bool, f64)>,
    ) {
        self.state().translate_waiting += 1;
        let result: Res<Vec<String>> = async {
            let lines = {
                let _held = self.tsem.acquire().await;
                {
                    let mut st = self.state();
                    st.translate_waiting -= 1;
                    st.translate_running += 1;
                }
                let timed = self.c.has_output("srt") && size(&out.srt) > 1;
                let (transcript, translation) = (out.transcript.clone(), out.translation.clone());
                let srt_in = timed.then(|| out.srt.clone());
                let srt_out = self
                    .c
                    .has_output("srt")
                    .then(|| out.translation_srt.clone());
                let got = self
                    .tr_pool
                    .call(0, move |m| {
                        crate::work::translate_file(
                            m,
                            &transcript,
                            &translation,
                            srt_in.as_deref(),
                            srt_out.as_deref(),
                        )
                    })
                    .await;
                self.state().translate_running -= 1;
                got?
            };
            if let Some(store) = self.store() {
                let mid = match mid {
                    Some(m) => Some(m),
                    None => store.media_id(&s(&resolve(src)))?,
                };
                if let Some(mid) = mid {
                    store.save_translation(&int(mid), &lines)?;
                }
            }
            if let Some(segs) = &segs
                && self.c.has_output("json")
                && lines.len() == segs.len()
            {
                let speakers = speakers.clone().unwrap_or_else(|| vec![None; segs.len()]);
                let info = info.clone().unwrap_or_default();
                self.write_outputs(src, out, segs, &speakers, &info, Some(&lines))?;
            }
            Ok(lines)
        }
        .await;
        let outcome = match result {
            Ok(_) => {
                done.push("translated".into());
                let mut o = Outcome::new(src, "ok", done.join(", ")).timed(now() - t0, audio_s);
                if let Some((reused, media_s)) = extra {
                    o.reused = reused;
                    o.media_s = media_s;
                }
                o
            }
            Err(e) => {
                let msg = match e {
                    Stop::Failed(f) => f.text(),
                    other => format!("{other:?}"),
                };
                Outcome::new(src, "failed", format!("FAILED: translate: {msg}"))
                    .timed(now() - t0, audio_s)
            }
        };
        self.record(&outcome);
    }
}

/// A job and its temporary folder are let go together (the folder outlives the job's last use).
fn drop_job(job: Rc<Job>, tmp: super::TempDir<'_>) {
    drop(job);
    drop(tmp);
}

#[cfg(test)]
mod tests {
    use super::{Fail, gone, invalid_source};
    use std::path::Path;

    fn fail(message: &str) -> Fail {
        Fail {
            kind: "ToolError".into(),
            message: message.into(),
            detail: String::new(),
        }
    }

    #[test]
    fn a_broken_file_is_an_invalid_source_and_a_later_step_a_failure() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("fusion-invalid-src-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let empty = dir.join("empty.m4a");
        std::fs::write(&empty, b"")?;
        let full = dir.join("cut.m4a");
        std::fs::write(&full, b"not really audio")?;
        // 0 bytes, or a decode word: the file's own fault
        assert!(invalid_source(&empty, &fail("whatever went wrong")));
        assert!(invalid_source(
            &full,
            &fail("[mov,mp4 @ 0x1] moov atom not found")
        ));
        // a later step, this computer's fault, or no file at all: a failure
        assert!(!invalid_source(&full, &fail("whisper: out of memory")));
        assert!(!invalid_source(
            &full,
            &fail("Error opening input: Permission denied")
        ));
        assert!(!invalid_source(
            &dir.join("gone.m4a"),
            &fail("moov atom not found")
        ));
        assert!(!invalid_source(&dir, &fail("moov atom not found")));
        std::fs::remove_dir_all(&dir)
    }

    #[test]
    fn a_vanished_file_is_skipped_not_failed() {
        let o = gone(Path::new("/m/a.m4a.restored.flac.partial.flac"));
        assert_eq!(o.kind, "skipped");
        assert!(o.status.starts_with("skipped: ") && !o.status.contains("FAILED"));
    }
}
