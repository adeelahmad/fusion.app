//! The batch's stages on one file: what's saved between runs (the probe of a deferred file, the
//! finished pieces of a long one), metadata, prepare (decode, measure, restore, denoise, silence
//! removal, level), the speech check and whisper.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Instant;

use fusion_audio as A;
use fusion_reads::text::Seg;
use pycompat::{Dict, Py};

use super::{Batch, Job, Res, Stop, file_name, fmt, futures_join_all, int, round, s};
use crate::markers::{Partial, Resume, fingerprint};
use crate::outputs::{outputs, unlink, write_atomic};
use crate::tools::ToolError;
use crate::whisper;

/// whisper-cli's progress lines (`progress\s*=\s*(\d+)%`, anywhere in the line).
fn progress_pct(line: &str) -> Option<i32> {
    line.match_indices("progress").find_map(|(at, word)| {
        let rest = line[at + word.len()..].trim_start();
        let rest = rest.strip_prefix('=')?.trim_start();
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if end == 0 || !rest[end..].starts_with('%') {
            return None;
        }
        rest[..end].parse().ok()
    })
}

fn os_message(e: &std::io::Error, path: &Path) -> String {
    fusion_config::path::os_error(e, &path.to_string_lossy()).message
}

/// Whether whisper runs in this program (whisper-rs) or as whisper.cpp's whisper-cli
/// (`PYTTS_WHISPER_ENGINE=program`, which takes every whisper-cli flag in whisper_args).
pub fn program_engine() -> bool {
    fusion_config::brand::var("WHISPER_ENGINE")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("program"))
}

impl Batch {
    // -- deferred-file probes ------------------------------------------------ //
    pub fn defer(&self, src: &Path, resume: Resume) {
        let text = resume.dumps();
        self.resume.borrow_mut().insert(src.to_path_buf(), resume);
        let path = outputs(src).deferred;
        if let Err(e) = write_atomic(&path, &text) {
            self.say(&format!(
                "can't save the probe next to {} ({}); kept for this run only",
                file_name(src),
                os_message(&e, &path)
            ));
        }
    }

    pub fn load_resume(&self, src: &Path) -> Option<Resume> {
        if let Some(r) = self.resume.borrow().get(src) {
            return Some(r.clone());
        }
        if self.c.existing == "overwrite" || self.c.language_probe_seconds == 0.0 {
            return None;
        }
        let marker = outputs(src).deferred;
        if !marker.is_file() {
            return None;
        }
        let r = Resume::load(&marker)?;
        if fingerprint(&self.cfg, src).ok().as_ref() != Some(&r.fingerprint) {
            return None;
        }
        self.resume
            .borrow_mut()
            .insert(src.to_path_buf(), r.clone());
        Some(r)
    }

    pub fn forget(&self, src: &Path) {
        self.resume.borrow_mut().remove(src);
        let out = outputs(src);
        unlink(&out.deferred);
        unlink(&out.partial);
    }

    // -- partial progress ------------------------------------------------------ //
    /// The pieces an earlier (stopped) run finished, if they still fit the file and the settings.
    pub fn load_partial(&self, src: &Path) -> Option<Partial> {
        let path = outputs(src).partial;
        if self.c.existing == "overwrite" || !path.is_file() {
            return None;
        }
        let part = Partial::load(&path)?;
        if fingerprint(&self.cfg, src).ok().as_ref() != Some(&part.fingerprint) {
            return None;
        }
        Some(part)
    }

    pub fn save_partial(&self, src: &Path, part: &Partial) {
        if self.private.borrow().contains(src) {
            return; // voice rules leave parts of it out: nothing of it is written before they're applied
        }
        let path = outputs(src).partial;
        if let Err(e) = write_atomic(&path, &part.dumps()) {
            self.say(&format!(
                "can't save progress next to {} ({})",
                file_name(src),
                os_message(&e, &path)
            ));
        }
    }

    /// What's left of prepared[start:] after the saved pieces, cut at pauses into pieces of about
    /// checkpoint_minutes (all of it in one piece when that's 0).
    pub fn plan_pieces(&self, job: &Job, start: i64, part: &Partial) -> Vec<(i64, i64)> {
        let sr = i64::from(A::SR);
        let (samples, mut spans) = {
            let st = job.st.borrow();
            let spans: Vec<(i64, i64)> = part
                .done
                .iter()
                .map(|(t0, t1, _)| {
                    let a = (st.to_original.inverse(*t0) * sr as f64).round_ties_even() as i64;
                    let b = (st.to_original.inverse(*t1) * sr as f64).round_ties_even() as i64;
                    (a, b)
                })
                .filter(|(a, b)| b > a)
                .collect();
            (st.samples, spans)
        };
        spans.sort_unstable();
        let (mut gaps, mut cur) = (Vec::new(), start);
        for (a, b) in spans {
            if a > cur {
                gaps.push((cur, a));
            }
            cur = cur.max(b);
        }
        if cur < samples {
            gaps.push((cur, samples));
        }
        gaps.retain(|(a, b)| b - a >= sr / 2); // rounding slivers between saved pieces
        let target = (self.c.checkpoint_minutes * 60.0 * sr as f64) as i64;
        if target <= 0 {
            return gaps;
        }
        let mut cuts = job.cut_points();
        cuts.sort_unstable();
        cuts.dedup();
        let mut pieces = Vec::new();
        for (mut a, b) in gaps {
            while (b - a) as f64 > target as f64 * 1.5 {
                let inner: Vec<i64> = cuts
                    .iter()
                    .filter(|&&x| a < x && x < b)
                    .map(|x| x - a)
                    .collect();
                let cut = a + A::choose_split(target, b - a, inner);
                pieces.push((a, cut));
                a = cut;
            }
            pieces.push((a, b));
        }
        pieces
    }

    /// Transcribes pieces (up to one per GPU slot at a time); each finished piece is saved. When
    /// stopping, pieces already on the GPU finish and are kept; the rest don't start.
    pub async fn run_pieces(
        &self,
        job: &Job,
        pieces: &[(i64, i64)],
        part: &RefCell<Partial>,
        save: bool,
    ) -> Res<()> {
        let workers = fusion_reads::db::i(
            self.eff_now
                .borrow()
                .get_str("workers")
                .unwrap_or(&Py::None),
        )
        .filter(|w| *w != 0)
        .unwrap_or(self.c.workers)
        .max(1);
        let gate = crate::sched::Resizable::new(workers);
        let failed = Cell::new(false);
        let one = |i: usize, a: i64, b: i64| {
            let (gate, failed) = (&gate, &failed);
            async move {
                let _held = gate.acquire().await;
                if failed.get() {
                    return Ok(());
                }
                // stopping: a saved file stops between pieces; an unsaved one already on the GPU finishes
                if self.stopping.get() && (save || !job.st.borrow().on_gpu) {
                    let done = !part.borrow().done.is_empty();
                    return Err(Stop::Abandoned(if save && done {
                        "stopped part-way; progress saved".into()
                    } else {
                        String::new()
                    }));
                }
                let segs = match self.whisper(job, a, b, &format!("p{i}"), save).await {
                    Ok(segs) => segs,
                    Err(Stop::Abandoned(why)) => return Err(Stop::Abandoned(why)),
                    Err(e) => {
                        failed.set(true);
                        return Err(e);
                    }
                };
                let sr = f64::from(A::SR);
                let (t0, t1) = {
                    let st = job.st.borrow();
                    (
                        st.to_original.call(a as f64 / sr, false),
                        st.to_original.call(b as f64 / sr, true),
                    )
                };
                part.borrow_mut()
                    .done
                    .push((round(t0, 3), round(t1, 3), segs));
                job.st.borrow_mut().done_samples += b - a;
                if save {
                    let doubts = job.info.borrow().get_str(DOUBTS).cloned();
                    if let Some(d) = doubts {
                        part.borrow_mut().info.insert(s(DOUBTS), d);
                    }
                    self.save_partial(&job.src, &part.borrow());
                }
                Ok(())
            }
        };
        let results =
            futures_join_all(pieces.iter().enumerate().map(|(i, &(a, b))| one(i, a, b))).await;
        let errors: Vec<Stop> = results.into_iter().filter_map(Result::err).collect();
        if let Some(real) = errors.iter().find(|e| !matches!(e, Stop::Abandoned(_))) {
            return Err(real.clone());
        }
        if let Some(first) = errors.into_iter().next() {
            if save && !part.borrow().done.is_empty() {
                self.partial_saved.set(self.partial_saved.get() + 1);
            }
            return Err(first);
        }
        Ok(())
    }

    // -- metadata ------------------------------------------------------------- //
    /// ffprobe (or ffmpeg -i) of the file, filesystem facts, .whisper archive metadata, content key.
    pub async fn metadata(&self, src: &Path, media: Option<&Path>) -> Res<Dict> {
        let mut meta = Dict::new();
        let mut fs = A::fs_info(src)?;
        let archive = A::archive_meta(src)?.map_or(Py::None, Py::Dict);
        // everything else the filesystem says (inode, owner, flags, extended attributes...): kept, never in the way
        match fusion_reads::fsmeta::capture(&src.to_string_lossy()) {
            Ok(deep) => fs.insert(s("deep"), deep),
            Err(e) => log::debug!("fs metadata of {}: {}", src.display(), e.message),
        }
        let size =
            fusion_reads::db::i(fs.get_str("size").unwrap_or(&Py::None)).map(|n| n.max(0) as u64);
        meta.insert(s("fs"), Py::Dict(fs));
        meta.insert(s("archive"), archive);
        let target = media.unwrap_or(src).to_string_lossy().into_owned();
        let mut probe = Py::None;
        if let Some(cmd) = A::probe_cmd(&target, &self.c.ffmpeg_path)
            && let Ok((out, _)) = self.run_tool(&cmd, None).await
        {
            let doc = pycompat::json_loads(if out.is_empty() { "{}" } else { &out });
            if let Ok(doc) = doc
                && let Ok(info) = A::media_info(&doc)
            {
                meta.insert(s("info"), Py::Dict(info));
                probe = doc;
            }
        }
        if matches!(probe, Py::None) {
            let cmd: Vec<String> = [
                self.ffmpeg_bin(),
                "-hide_banner".into(),
                "-nostdin".into(),
                "-i".into(),
                target,
            ]
            .into_iter()
            .collect();
            // ffmpeg -i always "fails" without an output; its stderr is the report
            if let Err(e) = self.run_tool(&cmd, None).await
                && let Ok(info) = A::media_info_from_ffmpeg(&e.stderr)
            {
                meta.insert(s("info"), Py::Dict(info));
            }
        }
        meta.insert(s("probe"), probe);
        if meta.get_str("info").is_none() {
            meta.insert(s("info"), Py::Dict(Dict::new()));
        }
        let path = src.to_path_buf();
        let key = tokio::task::spawn_blocking(move || A::content_key(&path, size))
            .await
            .map_err(|e| Stop::failed("RuntimeError", e.to_string()))??;
        meta.insert(s("content_key"), s(&key));
        Ok(meta)
    }

    fn info_set(&self, job: &Job, key: &str, v: Py) {
        job.info.borrow_mut().insert(s(key), v);
    }

    // -- stages ---------------------------------------------------------------- //
    /// Decode -> measure -> (restore) -> denoise -> adaptive silence removal -> level -> the prepared
    /// file. Intermediate WAVs are deleted as soon as they're consumed.
    pub async fn prepare(&self, job: &Job, restore: bool) -> Res<()> {
        let (c, src, tmp) = (&self.c, job.src.clone(), job.tmp.clone());
        let mut media = src.clone();
        if pycompat::lower(fusion_config::path::PurePath::new(&src.to_string_lossy()).suffix())
            == ".whisper"
        {
            let (s2, t2) = (src.clone(), tmp.clone());
            // (archives can be large)
            media = tokio::task::spawn_blocking(move || A::extract_whisper_audio(&s2, &t2))
                .await
                .map_err(|e| Stop::failed("RuntimeError", e.to_string()))??;
        }
        if self.store().is_some() && job.info.borrow().get_str("meta").is_none() {
            self.stage(job, "metadata", None);
            let meta = self.metadata(&src, Some(&media)).await?;
            self.info_set(job, "meta", Py::Dict(meta));
        }
        let mut raw = tmp.join("raw.wav");
        self.stage(job, "decode", None);
        let t = Instant::now();
        let decoded = self.decode(job, &media, &raw).await;
        job.timed("decode", t.elapsed().as_secs_f64());
        decoded?;
        let frames = A::frames(&raw)?;
        job.st.borrow_mut().audio_s = frames as f64 / f64::from(A::SR);
        if job.dedup {
            self.same_sound(job, &raw).await?;
        }
        if job.prints {
            // what it sounds like, for parts of it heard before (and of it, later)
            self.stage(job, "print", None);
            let t = Instant::now();
            let r = raw.clone();
            let made = self
                .cpu_pool
                .call(job.prio, move |_| crate::work::print_wav(&r))
                .await;
            job.timed("print", t.elapsed().as_secs_f64());
            match made {
                Ok(made) => self.info_set(job, "_print", made),
                Err(Stop::Failed(f)) => {
                    log::debug!("{}: not printed: {}", job.src.display(), f.message)
                }
                Err(other) => return Err(other),
            }
        }
        self.stage(job, "measure", None);
        let t = Instant::now();
        let r = raw.clone();
        let q = self.cpu_pool.call(job.prio, move |_| A::quality(&r)).await;
        job.timed("quality", t.elapsed().as_secs_f64());
        let q = q?;
        self.info_set(job, "quality", Py::Dict(q.clone()));
        let ready: Vec<String> = self
            .features
            .restore
            .iter()
            .filter(|(_, why)| why.is_empty())
            .map(|(k, _)| k.clone())
            .collect();
        let steps = match A::plan_steps(&c.enhance, &Py::Dict(q.clone()), &ready, &c.denoiser) {
            Ok(steps) => steps,
            Err(e) => {
                self.say(&e.message);
                Vec::new()
            }
        };
        if restore && (!steps.is_empty() || c.save_restored) {
            raw = self.restore(job, &media, &raw, &steps, &q).await?;
        }
        if media != src {
            unlink(&media);
        }
        if !c.prepare {
            let frames = A::frames(&raw)?;
            let mut st = job.st.borrow_mut();
            st.prepared = Some(raw);
            st.samples = frames as i64;
            return Ok(());
        }
        let (den, enh, prepared) = (
            tmp.join("den.wav"),
            tmp.join("enh.wav"),
            tmp.join("prepared.wav"),
        );
        self.stage(job, "denoise", None);
        let t = Instant::now();
        let done = self.chain(job, &raw, &den, &enh, &prepared).await;
        job.timed("prepare", t.elapsed().as_secs_f64());
        let (ranges, speech) = done?;
        let sr = f64::from(A::SR);
        let samples: i64 = ranges.iter().map(|(a, b)| b - a).sum();
        let mut junctions = Vec::new();
        let mut acc = 0;
        for (a, b) in &ranges {
            acc += b - a;
            junctions.push(acc);
        }
        junctions.pop();
        let audio_s = {
            let mut st = job.st.borrow_mut();
            st.prepared = Some(prepared);
            st.samples = samples;
            st.to_original =
                A::TimeMap::new(ranges.iter().map(|&(a, b)| (a as f64 / sr, b as f64 / sr)));
            st.junctions = junctions;
            st.audio_s
        };
        let mut sp = speech;
        sp.insert(s("kept_s"), Py::Float(round(samples as f64 / sr, 2)));
        sp.insert(s("media_s"), Py::Float(round(audio_s, 2)));
        // (in the original's order)
        let order = [
            "noise_floor_db",
            "silence_threshold_db",
            "kept_s",
            "media_s",
            "speech_db",
            "lift",
            "silence",
            "light_filter",
        ];
        let mut ordered = Dict::new();
        for k in order {
            if let Some(v) = sp.get_str(k) {
                ordered.insert(s(k), v.clone());
            }
        }
        self.info_set(job, "speech", Py::Dict(ordered));
        Ok(())
    }

    /// The decode to 16 kHz mono, with another way in when ffmpeg won't open the file.
    async fn decode(&self, job: &Job, media: &Path, raw: &Path) -> Res<()> {
        let sr = A::SR.to_string();
        let (m, r) = (
            media.to_string_lossy().into_owned(),
            raw.to_string_lossy().into_owned(),
        );
        let Err(e) = self
            .ffmpeg(&[
                "-v",
                "error",
                "-i",
                &m,
                "-vn",
                "-ar",
                &sr,
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
                &r,
            ])
            .await
        else {
            return Ok(());
        };
        if A::no_audio(&e.stderr) {
            return Err(Stop::Skip("no audio stream".into()));
        }
        if !A::unreadable(&e.stderr) {
            return Err(e.into());
        }
        // ffmpeg won't open it: see what it is (by its bytes) and try another way in
        let (ui, name, path, tmp, setting) = (
            self.ui.clone(),
            job.name(),
            media.to_path_buf(),
            job.tmp.clone(),
            self.c.ffmpeg_path.clone(),
        );
        let rescued = tokio::task::spawn_blocking(move || {
            A::rescue(&path, &tmp, &setting, &|m: &str| {
                ui.log(&format!("{name}: {m}"))
            })
        })
        .await
        .map_err(|e| Stop::failed("RuntimeError", e.to_string()))??;
        let Some(args) = rescued.args else {
            return Err(ToolError {
                message: format!("can't read it: {}", rescued.what),
                stderr: e.stderr,
            }
            .into());
        };
        self.say(&format!(
            "{}: {}; read it that way",
            job.name(),
            rescued.what
        ));
        let mut read_as = Dict::new();
        read_as.insert(s("what"), s(&rescued.what));
        read_as.insert(s("options"), Py::List(args.iter().map(|a| s(a)).collect()));
        self.info_set(job, "read_as", Py::Dict(read_as));
        let readable = rescued.file.to_string_lossy().into_owned();
        let mut cmd: Vec<&str> = vec!["-v", "error"];
        cmd.extend(args.iter().map(String::as_str));
        cmd.extend([
            "-i",
            &readable,
            "-vn",
            "-ar",
            &sr,
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            &r,
        ]);
        match self.ffmpeg(&cmd).await {
            // read another way, it still has no sound: a damaged or recovered fragment, not a recording
            Err(e) if A::no_audio(&e.stderr) || e.stderr.contains("received no packets") => {
                Err(Stop::Skip("no audio stream".into()))
            }
            got => got.map(|_| ()).map_err(Into::into),
        }
    }

    /// Denoise -> measure the noise and the speech -> cut the pauses -> lift quiet voices -> the
    /// prepared file. The sample ranges kept, and the speech facts.
    async fn chain(
        &self,
        job: &Job,
        raw: &Path,
        den: &Path,
        enh: &Path,
        prepared: &Path,
    ) -> Res<(Vec<(i64, i64)>, Dict)> {
        let c = &self.c;
        let p = |x: &Path| x.to_string_lossy().into_owned();
        let light_off = if c.denoise.is_empty() {
            false
        } else {
            c.denoise == "off"
        };
        if light_off {
            // (as decoded: the light filter left out)
            std::fs::rename(raw, den)?;
        } else {
            self.ffmpeg(&[
                "-v",
                "error",
                "-i",
                &p(raw),
                "-af",
                A::DENOISE,
                "-c:a",
                "pcm_s16le",
                &p(den),
            ])
            .await?;
            unlink(raw);
        }
        let (stdout, _) = self
            .ffmpeg(&["-i", &p(den), "-af", A::ASTATS, "-f", "null", "-"])
            .await?;
        let Some(floor) = A::noise_floor_from_astats(&stdout)? else {
            return Err(Stop::Skip("decodes to digital silence".into()));
        };
        let speech = A::speech_level_from_astats(&stdout)?;
        // how far quiet voices are lifted, and how eagerly pauses are cut (auto: by how close the speech is
        // to the room's noise - whispers and far voices get a strong lift and only long pauses cut)
        let mut lift = pycompat::lower(if c.level.is_empty() { "auto" } else { &c.level });
        if lift == "auto" {
            lift = A::auto_lift(Some(floor), speech).to_string();
        }
        let mut cut = pycompat::lower(if c.silence.is_empty() {
            "auto"
        } else {
            &c.silence
        });
        if cut == "auto" {
            cut = if matches!(lift.as_str(), "strong" | "whisper") {
                "gentle"
            } else {
                "normal"
            }
            .into();
        }
        let total = A::duration(den)?;
        let mut thresh = Py::None;
        let spans = if cut == "off" {
            vec![(0.0, total)]
        } else {
            let (margin, shortest) = A::silence(&cut);
            let t = A::silence_threshold(floor, margin);
            thresh = t.to_py();
            self.stage(job, "silence", None);
            let filter = A::silencedetect_filter(t, shortest);
            let (_, stderr) = self
                .ffmpeg(&["-i", &p(den), "-af", &filter, "-f", "null", "-"])
                .await?;
            let spans = A::speech_segments_from_silencedetect(&stderr, total)?;
            if spans.is_empty() {
                return Err(Stop::Skip(format!(
                    "nothing above silence threshold ({:.1} dB)",
                    t.to_f64()
                )));
            }
            spans
        };
        self.stage(job, "level", None);
        match A::level_filter(&lift) {
            Some(chain) => {
                self.ffmpeg(&[
                    "-v",
                    "error",
                    "-i",
                    &p(den),
                    "-af",
                    &chain,
                    "-c:a",
                    "pcm_s16le",
                    &p(enh),
                ])
                .await?;
                unlink(den);
            }
            None => std::fs::rename(den, enh)?,
        }
        let (e2, p2) = (enh.to_path_buf(), prepared.to_path_buf());
        let ranges = self
            .cpu_pool
            .call(job.prio, move |_| A::cut_spans(&e2, &spans, &p2))
            .await?;
        unlink(enh);
        let mut sp = Dict::new();
        sp.insert(s("noise_floor_db"), Py::Float(floor));
        sp.insert(s("silence_threshold_db"), thresh);
        sp.insert(s("speech_db"), speech.map_or(Py::None, Py::Float));
        sp.insert(s("lift"), s(&lift));
        sp.insert(s("silence"), s(&cut));
        if light_off {
            sp.insert(s("light_filter"), Py::Bool(false));
        }
        Ok((ranges, sp))
    }

    /// Decoded: the same sound done before as another file (re-tagged, in another container) -> Reuse;
    /// being transcribed in another lane right now -> Park. Its key is kept with it either way.
    pub async fn same_sound(&self, job: &Job, raw: &Path) -> Res<()> {
        let r = raw.to_path_buf();
        let key = match tokio::task::spawn_blocking(move || A::audio_key(&r)).await {
            Ok(Ok(key)) => key,
            Ok(Err(e)) => {
                log::debug!("{}: no sound key: {}", job.src.display(), e.message);
                return Ok(());
            }
            Err(e) => {
                log::debug!("{}: no sound key: {e}", job.src.display());
                return Ok(());
            }
        };
        self.info_set(job, "audio_key", s(&key));
        self.hold(&job.src, &key)?; // from here on another copy waits for this one
        if let Some(store) = self.store()
            && let Some(dup) = store.same_sound(&s(&key), &s(&super::resolve(&job.src)))?
        {
            return Err(Stop::Reuse {
                dup,
                audio_key: Some(key),
            });
        }
        Ok(())
    }

    /// Repairs the recording before the ASR chain: DSP steps (ffmpeg) then model steps (a worker),
    /// sample-aligned throughout. The 16 kHz input for the rest of prepare.
    async fn restore(
        &self,
        job: &Job,
        media: &Path,
        raw: &Path,
        steps: &[String],
        q: &Dict,
    ) -> Res<PathBuf> {
        let (c, tmp) = (&self.c, job.tmp.clone());
        let p = |x: &Path| x.to_string_lossy().into_owned();
        let names: Vec<&str> = steps
            .iter()
            .map(|x| x.split(':').next().unwrap_or(""))
            .collect();
        let hi_rate = c.save_restored
            || names
                .iter()
                .any(|n| matches!(*n, "isolate" | "lavasr" | "vocals" | "audiosep"));
        let mut src_wav = raw.to_path_buf();
        self.stage(job, "restore", None);
        let t = Instant::now();
        let result: Res<PathBuf> = async {
            if hi_rate {
                // work from a 48 kHz decode so the listening copy keeps the full band
                src_wav = tmp.join("rin.wav");
                self.ffmpeg(&[
                    "-v",
                    "error",
                    "-i",
                    &p(media),
                    "-vn",
                    "-ar",
                    "48000",
                    "-ac",
                    "1",
                    "-c:a",
                    "pcm_s16le",
                    &p(&src_wav),
                ])
                .await?;
            }
            if let Some(flt) = A::dsp_filter(steps, &Py::Dict(q.clone()))? {
                let dsp = tmp.join("rdsp.wav");
                self.ffmpeg(&[
                    "-v",
                    "error",
                    "-i",
                    &p(&src_wav),
                    "-af",
                    &flt,
                    "-c:a",
                    "pcm_s16le",
                    &p(&dsp),
                ])
                .await?;
                if src_wav != raw {
                    unlink(&src_wav);
                }
                src_wav = dsp;
            }
            let model_steps = A::model_steps(steps);
            let mut report = Dict::new();
            report.insert(s("steps"), Py::List(steps.iter().map(|x| s(x)).collect()));
            if !model_steps.is_empty() {
                let out = tmp.join("rmodel.wav");
                let num = |k: &str| q.get_str(k).cloned().unwrap_or(Py::None);
                let o = A::restore::Options {
                    device: c.device.clone(),
                    cache: crate::work::cache_dir(),
                    audiosep_dir: c.audiosep_dir.clone(),
                    bandwidth_hz: fusion_reads::db::i(&num("bandwidth_hz")),
                    threads: c.threads.max(1) as usize,
                    hum_hz: match num("hum_hz") {
                        Py::None => None,
                        v => Some(crate::work::number(&v)),
                    },
                };
                let (i2, o2) = (src_wav.clone(), out.clone());
                let got = self
                    .cpu_pool
                    .call(job.prio, move |_| {
                        A::restore::run_steps(&i2, &o2, &model_steps, &o)
                    })
                    .await?;
                for (k, v) in got.iter() {
                    report.insert(k.clone(), v.clone());
                }
                if src_wav != raw {
                    unlink(&src_wav);
                }
                src_wav = out;
            }
            report.insert(s("steps"), Py::List(steps.iter().map(|x| s(x)).collect()));
            let rate = report
                .get_str("sample_rate")
                .filter(|v| v.truthy())
                .map_or_else(|| "48000".to_string(), Py::to_str);
            self.info_set(job, "restore", Py::Dict(report));
            if c.save_restored {
                let dest = outputs(&job.src).restored;
                // `<name>.restored.flac.partial`: not a media name, so a watched folder never
                // picks the half-written copy up as a new recording
                let partial = format!("{}.partial", p(&dest));
                let made = self
                    .ffmpeg(&[
                        "-v",
                        "error",
                        "-i",
                        &p(&src_wav),
                        "-af",
                        "loudnorm=I=-18:TP=-1.5:LRA=11",
                        "-ar",
                        &rate,
                        "-c:a",
                        "flac",
                        "-f",
                        "flac",
                        &partial,
                    ])
                    .await;
                if let Err(e) = made {
                    unlink(Path::new(&partial));
                    return Err(e.into());
                }
                std::fs::rename(&partial, &dest)?;
                let mut info = job.info.borrow_mut();
                let mut outs = match info.get_str("outputs") {
                    Some(Py::List(v)) => v.clone(),
                    _ => Vec::new(),
                };
                outs.push(s(&p(&dest)));
                info.insert(s("outputs"), Py::List(outs));
            }
            if src_wav == raw {
                return Ok(raw.to_path_buf());
            }
            let out16 = tmp.join("raw16.wav");
            let sr = A::SR.to_string();
            self.ffmpeg(&[
                "-v",
                "error",
                "-i",
                &p(&src_wav),
                "-ar",
                &sr,
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
                &p(&out16),
            ])
            .await?;
            unlink(&src_wav);
            unlink(raw);
            Ok(out16)
        }
        .await;
        job.timed("restore", t.elapsed().as_secs_f64());
        result
    }

    /// inaVAMOS + Silero in one worker visit: skip music, and decide whether to trust Silero.
    pub async fn speech_check(&self, job: &Job) -> Res<()> {
        let classify = self.c.classify && !self.features.off("classify");
        let vad = self.c.vad && !self.features.off("vad");
        job.st.borrow_mut().use_vad = vad;
        if !(classify || vad) {
            return Ok(());
        }
        self.stage(job, "speech check", None);
        let prepared = job.st.borrow().prepared.clone().unwrap_or_default();
        let t = Instant::now();
        let got = self
            .cpu_pool
            .call(0, move |m| {
                crate::work::analyse(m, &prepared, classify, vad)
            })
            .await;
        job.timed("speech_check", t.elapsed().as_secs_f64());
        let a = got?;
        job.st.borrow_mut().spans = a.spans.clone();
        let mut info = job.info.borrow_mut();
        let mut sp = match info.get_str("speech") {
            Some(Py::Dict(d)) => d.clone(),
            _ => Dict::new(),
        };
        sp.insert(s("category"), a.category.as_deref().map_or(Py::None, s));
        sp.insert(s("inavamos_speech_s"), Py::Float(round(a.ina_speech_s, 1)));
        if a.cmp.get_str("sampled").is_some_and(Py::truthy) {
            sp.insert(
                s("inavamos_checked_s"),
                a.cmp.get_str("sample_s").cloned().unwrap_or(Py::None),
            );
        }
        let mut result = Ok(());
        if classify {
            if a.category.as_deref() == Some("music_likely") {
                result = Err(Stop::Skip("music only (inaVAMOS)".into()));
            } else {
                let cmp = |k: &str| a.cmp.get_str(k).map_or(0.0, crate::work::number);
                if vad
                    && cmp("ina_cmp") > 0.0
                    && let Some(spans) = &a.spans
                {
                    // Silero misses quiet/far-field speech (max prob < 0.5). When it keeps under half of
                    // what inaVAMOS calls speech, the detectors disagree: keep the audio rather than drop speech.
                    let silero =
                        spans.iter().map(|(a, b)| b - a).sum::<i64>() as f64 / f64::from(A::SR);
                    sp.insert(s("silero_speech_s"), Py::Float(round(silero, 1)));
                    if cmp("silero_cmp") < super::VAD_AGREEMENT_MIN * cmp("ina_cmp") {
                        let mut st = job.st.borrow_mut();
                        st.use_vad = false;
                        st.note = format!(
                            "vad off: silero {silero:.0}s vs inaVAMOS {:.0}s",
                            a.ina_speech_s
                        );
                    }
                }
            }
        }
        if result.is_ok() {
            sp.insert(s("use_vad"), Py::Bool(job.st.borrow().use_vad));
        }
        info.insert(s("speech"), Py::Dict(sp));
        result
    }

    /// Whether Silero, asked about the whole file, heard next to no speech in it (false when it wasn't asked).
    fn hardly_any_speech(&self, job: &Job) -> bool {
        let st = job.st.borrow();
        !st.use_vad
            && st.spans.as_deref().is_some_and(|spans| {
                let heard = spans.iter().map(|(a, b)| b - a).sum::<i64>() as f64;
                heard / f64::from(A::SR) < super::HARDLY_ANY_SPEECH_S
            })
    }

    /// How much of a file's prepared audio is transcribed, counting pieces still on the GPU.
    pub fn file_fraction(job: &Job) -> f64 {
        let st = job.st.borrow();
        if st.samples == 0 {
            return 0.0;
        }
        let live: f64 = st.running.values().map(|(f, n)| f * *n as f64).sum();
        ((st.done_samples as f64 + live) / st.samples as f64).min(1.0)
    }

    /// Transcribes prepared[start:end) (samples), keeping only VAD speech when the job uses it. The
    /// segments, timed on the original media (None times if whisper gave none).
    pub async fn whisper(
        &self,
        job: &Job,
        start: i64,
        end: i64,
        tag: &str,
        stoppable: bool,
    ) -> Res<Vec<Seg>> {
        let (pieces, prepared) = {
            let st = job.st.borrow();
            let spans = if st.use_vad {
                st.spans.as_deref()
            } else {
                None
            };
            (
                A::speech_pieces(spans, start, end),
                st.prepared.clone().unwrap_or_default(),
            )
        };
        if pieces.is_empty() {
            return Ok(Vec::new());
        }
        let c = &self.c;
        // (whisper-cli runs one model file, and `light` is several)
        let program = program_engine() && !crate::light::is(Path::new(&c.model));
        let speech = job.tmp.join(format!("{tag}.speech.wav"));
        let base = job.tmp.join(format!("{tag}.out"));
        let o = whisper::Opts {
            model: PathBuf::from(&c.model),
            language: c.language.clone(),
            threads: c.threads.max(1) as i32,
            beam_size: c.beam_size.max(1) as i32,
            with_context: c.with_context,
            extra: shlex::split(&c.whisper_args).unwrap_or_default(),
        };
        // the audio whisper hears: the pieces back to back (a file for whisper-cli, samples for whisper-rs)
        let (pr, sp, ps) = (prepared.clone(), speech.clone(), pieces.clone());
        let samples: Vec<f32> = if program {
            self.cpu_pool
                .call(job.prio, move |_| A::write_pieces(&pr, &sp, &ps))
                .await?;
            Vec::new()
        } else {
            self.cpu_pool
                .call(job.prio, move |_| read_pieces(&pr, &ps))
                .await?
        };
        let label = if tag != "head" {
            "whisper"
        } else {
            "whisper probe"
        };
        let piece = tag.starts_with('p');
        self.checkpoint(job)?;
        if job.st.borrow().running.is_empty() {
            let frac = piece.then(|| Batch::file_fraction(job));
            self.stage(job, &format!("{label} (queued)"), frac);
        }
        let held = self.gpu.acquire().await;
        self.checkpoint(job)?;
        if stoppable && self.stopping.get() {
            // a queued piece of a checkpointed file: it waits for the next run
            return Err(Stop::Abandoned("stopped part-way; progress saved".into()));
        }
        job.st.borrow_mut().on_gpu = true;
        let span = end - start;
        let progress = |pct: i32| {
            let frac = f64::from(pct.min(100)) / 100.0;
            if piece {
                job.st
                    .borrow_mut()
                    .running
                    .insert(tag.to_string(), (frac, span));
                self.stage(job, label, Some(Batch::file_fraction(job)));
            } else {
                self.stage(job, label, Some(frac));
            }
        };
        progress(0);
        let t = Instant::now();
        let ran: Res<Vec<Seg>> = if program {
            let cmd = whisper::program_cmd(&c.whisper_bin, &o, &base, &speech);
            let mut on_line = |line: &str| {
                if let Some(pct) = progress_pct(line) {
                    progress(pct);
                }
            };
            match self.run_tool(&cmd, Some(&mut on_line)).await {
                Ok(_) => fusion_reads::text::read_whisper_output(&base.to_string_lossy())
                    .map_err(Stop::from),
                Err(e) => Err(e.into()),
            }
        } else {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<i32>();
            let noise = self.hardly_any_speech(job);
            let mut task = tokio::task::spawn_blocking(move || {
                whisper::with_doubts(|| {
                    let (heard, sure) = whisper::with_sureness(|| {
                        whisper::transcribe(
                            &o,
                            &samples,
                            move |pct| {
                                let _ = tx.send(pct);
                            },
                            None,
                        )
                    });
                    heard.map(|h| if noise { sure_lines(h, &sure) } else { h })
                })
            });
            loop {
                tokio::select! {
                    Some(pct) = rx.recv() => progress(pct),
                    done = &mut task => {
                        break match done {
                            Ok((Ok(segs), doubts)) => {
                                add_doubts(&mut job.info.borrow_mut(), &doubts);
                                Ok(segs)
                            }
                            Ok((Err(e), _)) => Err(Stop::failed("RuntimeError", e)),
                            Err(e) => Err(Stop::failed("RuntimeError", format!("whisper crashed ({e})"))),
                        };
                    }
                }
            }
        };
        let dt = t.elapsed().as_secs_f64();
        self.gpu_busy_s.set(self.gpu_busy_s.get() + dt);
        job.st.borrow_mut().running.remove(tag);
        drop(held);
        let raw = ran?;
        {
            let mut info = job.info.borrow_mut();
            let mut timings = match info.get_str("timings") {
                Some(Py::Dict(d)) => d.clone(),
                _ => Dict::new(),
            };
            if piece {
                let w = timings.get_str("whisper").map_or(0.0, crate::work::number);
                timings.insert(s("whisper"), Py::Float(round(w + dt, 2)));
                let n = timings
                    .get_str("whisper_pieces")
                    .and_then(fusion_reads::db::i)
                    .unwrap_or(0);
                timings.insert(s("whisper_pieces"), int(n + 1));
            } else {
                timings.insert(s(&format!("whisper_{tag}")), Py::Float(round(dt, 2)));
            }
            info.insert(s("timings"), Py::Dict(timings));
        }
        unlink(&speech);
        let sr = f64::from(A::SR);
        let to_prepared =
            A::TimeMap::new(pieces.iter().map(|&(a, b)| (a as f64 / sr, b as f64 / sr)));
        let st = job.st.borrow();
        let clock = |t: Option<f64>, end: bool| {
            t.map(|t| round(st.to_original.call(to_prepared.call(t, end), end), 3))
        };
        Ok(raw
            .into_iter()
            .map(|(a, b, text)| (clock(a, false), clock(b, true), text))
            .collect())
    }

    /// What's said in a stopped run's message: how much of it was done before.
    pub fn resumed_note(part: &Partial) -> String {
        format!(
            "resuming, {} of it done in an earlier run",
            fmt(part.seconds())
        )
    }
}

/// The prepared samples of these ranges, back to back, as floats (whisper-cli reads the 16-bit file
/// `write_pieces` makes the same way: x / 32768).
fn read_pieces(prepared: &Path, pieces: &[(i64, i64)]) -> fusion_config::Result<Vec<f32>> {
    let mut f = A::sound::SoundFile::open(prepared)?;
    let ch = usize::from(f.info.channels.max(1));
    let mut out = Vec::new();
    for &(a, b) in pieces {
        f.seek(a.max(0) as u64)?;
        let block = f.read_i16(b - a)?;
        if ch == 1 {
            out.extend(block.iter().map(|x| f32::from(*x) / 32768.0));
        } else {
            out.extend(block.chunks(ch).map(|fr| {
                let mean = fr.iter().map(|x| f64::from(*x)).sum::<f64>() / ch as f64;
                f32::from(mean as i16) / 32768.0
            }));
        }
    }
    Ok(out)
}

/// The lines Whisper was sure enough of over a noise, and said once: what it makes up comes again and again. All of them when it didn't say how sure it was of each.
fn sure_lines(heard: Vec<Seg>, sure: &[f32]) -> Vec<Seg> {
    if heard.len() != sure.len() {
        return heard;
    }
    let key = |l: &Seg| fusion_reads::text::normalise_key(&l.2);
    let mut times: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for l in &heard {
        *times.entry(key(l)).or_default() += 1;
    }
    heard
        .into_iter()
        .zip(sure)
        .filter(|(l, p)| **p >= super::SURE_OVER_NOISE && times.get(&key(l)) == Some(&1))
        .map(|(line, _)| line)
        .collect()
}

/// The words a piece wasn't sure of, in the file's `info` until they're saved ([`DOUBTS`]).
fn add_doubts(info: &mut Dict, doubts: &[fusion_reads::unsure::Unsure]) {
    let mut all = match info.remove_str(DOUBTS) {
        Some(Py::List(v)) => v,
        _ => Vec::new(),
    };
    all.extend(doubts.iter().map(fusion_reads::unsure::Unsure::to_py));
    info.insert(s(DOUBTS), Py::List(all));
}

/// Taken out of the file's `info`: None when nothing was heard by Fusion's own Whisper this time.
pub(super) fn take_doubts(info: &mut Dict) -> Option<Vec<fusion_reads::unsure::Unsure>> {
    match info.remove_str(DOUBTS)? {
        Py::List(v) => Some(
            v.iter()
                .filter_map(fusion_reads::unsure::Unsure::from_py)
                .collect(),
        ),
        _ => None,
    }
}

/// Where they wait in `info`.
pub(super) const DOUBTS: &str = "_unsure";

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn over_noise_only_sure_lines_are_kept() {
        let l = |t: &str| (Some(0.0), Some(1.0), t.to_string());
        let heard = vec![l("I'm going to go."), l("Mind the step.")];
        assert_eq!(
            sure_lines(heard.clone(), &[0.4, 0.8]),
            [l("Mind the step.")]
        );
        assert_eq!(sure_lines(heard.clone(), &[0.4]), heard);
        let again = vec![l("So, let's go."), l("So let's go")];
        assert!(sure_lines(again, &[0.8, 0.9]).is_empty());
    }

    #[test]
    fn whisper_cli_progress_lines() {
        assert_eq!(
            progress_pct("whisper_print_progress_callback: progress =  45%"),
            Some(45)
        );
        assert_eq!(progress_pct("progress=100%"), Some(100));
        assert_eq!(progress_pct("no progress here"), None);
        assert_eq!(progress_pct("progress = x%"), None);
    }

    #[test]
    fn rc_is_fine_for_the_shared_job() {
        // (the stages share a job through references on one thread)
        let info = Rc::new(RefCell::new(Dict::new()));
        let job = Job::new(Path::new("a.wav"), Path::new("/tmp"), 1, info);
        job.timed("decode", 1.234);
        assert_eq!(
            pycompat::json_dumps(&Py::Dict(job.info.borrow().clone()), false).unwrap(),
            r#"{"timings": {"decode": 1.23}}"#
        );
    }
}
