//! Parts heard before (pipeline.py's reuse_parts and the prints around it): what transcribed recordings
//! sound like is kept in the prints' index beside the catalogue (rust/prints), and a new recording's
//! stretches that are the same sound as part of one transcribed before take that one's lines instead
//! of going through whisper.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use fusion_audio as A;
use fusion_config::PyError;
use fusion_prints::{Print, Prints, class_name};
use fusion_reads::text::Seg;
use pycompat::{Dict, Py};

use super::{Batch, Job, Res, Stop, file_name, fmt, int, resolve, round, s};
use crate::markers::Partial;
use crate::work::number;

fn get(d: &Dict, k: &str) -> Py {
    d.get_str(k).cloned().unwrap_or(Py::None)
}

/// `asyncio.to_thread(fn)`: the prints' file and SQLite work off the batch's thread.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> fusion_config::Result<T> + Send + 'static,
) -> fusion_config::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(PyError::new("RuntimeError", e.to_string())))
}

/// Python's `max(a, b)`: the first unless the second is greater.
fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's `min(a, b)`: the first unless the second is less.
fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

impl Batch {
    pub fn prints(&self) -> Option<Arc<Prints>> {
        self.prints.borrow().clone()
    }

    /// Prints of recordings no longer in the catalogue go (their ids could be another recording's later).
    pub async fn tidy_prints(&self) {
        let (Some(prints), Some(store)) = (self.prints(), self.store()) else {
            return;
        };
        let done: fusion_config::Result<()> = async {
            let p = prints.clone();
            let have = blocking(move || p.ids()).await?;
            let mut gone = Vec::new();
            for part in have.chunks(500) {
                let q = vec!["?"; part.len()].join(",");
                let params: Vec<Py> = part.iter().map(|&i| int(i)).collect();
                let rows = store.with(|db| {
                    db.dicts(&format!("SELECT id FROM media WHERE id IN ({q})"), &params)
                })?;
                let found: HashSet<i64> = rows
                    .iter()
                    .filter_map(|r| fusion_reads::db::i(&get(r, "id")))
                    .collect();
                gone.extend(
                    part.iter()
                        .copied()
                        .filter(|i| !found.contains(i))
                        .collect::<BTreeSet<_>>(),
                );
            }
            if !gone.is_empty() {
                let p = prints.clone();
                blocking(move || p.forget(&gone)).await?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = done {
            self.say(&format!(
                "prints: {}: {} (parts heard before aren't looked for in this run)",
                class_name(&e),
                e.message
            ));
            *self.prints.borrow_mut() = None;
        }
    }

    /// The run's end: a merge under way stops at its next slice (dropped, nothing lost), given a minute.
    pub async fn close_prints(&self) {
        let Some(prints) = self.prints() else {
            return;
        };
        prints.stopping.store(true, Ordering::SeqCst);
        let merging = self.compacting.borrow_mut().take();
        if let Some(task) = merging {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(60), task).await;
        }
        prints.close();
    }

    /// Stretches of this recording that are the same sound as part of one transcribed before
    /// (prints.find): that one's lines there are this one's (moved to its times), as pieces already
    /// done; whisper gets the rest. A stretch's lines are those well inside it, from the pause before
    /// the first to the pause after the last.
    pub async fn reuse_parts(&self, job: &Job, part: &RefCell<Partial>) -> Res<()> {
        let (Some(store), Some(prints)) = (self.store(), self.prints()) else {
            return Ok(());
        };
        let me = store.media_id(&s(&resolve(&job.src)))?;
        let made = job
            .info
            .borrow()
            .get_str("_print")
            .cloned()
            .unwrap_or(Py::None);
        let exclude: Vec<i64> = me.filter(|m| *m != 0).into_iter().collect();
        let p = prints.clone();
        let found =
            blocking(move || fusion_prints::find(&p, &Print::from_py(&made)?, &exclude)).await;
        let found = match found {
            Ok(found) => found,
            Err(e) => {
                // a damaged prints file costs this, not the transcript
                self.say(&format!(
                    "{}: couldn't look for parts heard before ({}: {})",
                    job.name(),
                    class_name(&e),
                    e.message
                ));
                return Ok(());
            }
        };
        let mut used: Vec<Dict> = Vec::new();
        // a stretch starts at its first landmark: lines from a little after it (its end reaches past its
        // last landmark already: prints.find adds the landmarks' reach)
        let margin = 0.4;
        for f in found {
            let mid = f.media_id;
            let row = store.with(|db| {
                db.one(
                    "SELECT m.name, m.content_key, r.kind FROM media m JOIN results r ON r.media_id = m.id WHERE m.id = ?",
                    &[int(mid)],
                )
            })?;
            let p = prints.clone();
            let kept = blocking(move || p.get(mid)).await?;
            let row = match (row, kept) {
                (Some(row), Some(kept)) => {
                    let (a, b) = (get(&row, "content_key"), get(&kept, "content_key"));
                    (!(a.truthy() && b.truthy() && a != b)).then_some(row)
                }
                _ => None,
            };
            let Some(row) = row else {
                // a recording the catalogue no longer has
                let p = prints.clone();
                blocking(move || p.forget(&[mid])).await?;
                continue;
            };
            if get(&row, "kind").str_value() != Some("ok") {
                continue;
            }
            let segs: Vec<(f64, f64, String)> = store
                .segments(&int(mid))?
                .iter()
                .filter_map(|r| {
                    let (t0, t1, text) = (get(r, "t0"), get(r, "t1"), get(r, "text"));
                    if !text.truthy() || matches!(t0, Py::None) || matches!(t1, Py::None) {
                        return None;
                    }
                    Some((number(&t0), number(&t1), text.to_str()))
                })
                .collect();
            let (there0, there1) = (f.start + f.shift, f.end + f.shift);
            let inside: Vec<usize> = segs
                .iter()
                .enumerate()
                .filter(|(_, r)| r.0 >= there0 + margin && r.1 <= there1)
                .map(|(i, _)| i)
                .collect();
            let (Some(&i0), Some(&i1)) = (inside.first(), inside.last()) else {
                continue;
            };
            let (first, last) = (segs[i0].0, segs[i1].1);
            let lo = if i0 > 0 && segs[i0 - 1].1 <= first {
                (segs[i0 - 1].1 + first) / 2.0
            } else {
                first - 0.2
            };
            let hi = if i1 + 1 < segs.len() && segs[i1 + 1].0 >= last {
                (last + segs[i1 + 1].0) / 2.0
            } else {
                last + 0.2
            };
            let (lo, hi) = (
                py_max(py_max(lo, there0), first - 1.0),
                py_min(py_min(hi, there1), last + 1.0),
            );
            let audio_s = job.st.borrow().audio_s;
            let a = py_max(0.0, lo - f.shift);
            let z = py_min(
                if audio_s != 0.0 {
                    audio_s
                } else {
                    hi - f.shift
                },
                hi - f.shift,
            );
            if z - a < 1.0
                || part
                    .borrow()
                    .done
                    .iter()
                    .any(|(d0, d1, _)| !(z <= *d0 || a >= *d1))
            {
                continue;
            }
            let lines: Vec<Seg> = segs[i0..=i1]
                .iter()
                .map(|(t0, t1, text)| {
                    (
                        Some(round(t0 - f.shift, 3)),
                        Some(round(t1 - f.shift, 3)),
                        text.clone(),
                    )
                })
                .collect();
            let n = lines.len() as i64;
            part.borrow_mut()
                .done
                .push((round(a, 3), round(z, 3), lines));
            let mut u = Dict::new();
            u.insert(s("media_id"), int(mid));
            u.insert(s("name"), get(&row, "name"));
            u.insert(s("start"), Py::Float(round(a, 2)));
            u.insert(s("end"), Py::Float(round(z, 2)));
            u.insert(s("at"), Py::Float(round(lo, 2)));
            u.insert(s("lines"), int(n));
            used.push(u);
        }
        if used.is_empty() {
            return Ok(());
        }
        part.borrow_mut()
            .done
            .sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
        let secs = round(
            used.iter().fold(0.0, |sum, u| {
                sum + (number(&get(u, "end")) - number(&get(u, "start")))
            }),
            1,
        );
        let mut names: Vec<String> = Vec::new();
        for u in &used {
            let name = get(u, "name").to_str();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        {
            let mut i = job.info.borrow_mut();
            i.insert(
                s("reused_parts"),
                Py::List(used.into_iter().map(Py::Dict).collect()),
            );
            i.insert(s("reused_s"), Py::Float(secs));
        }
        self.say(&format!(
            "{}: {} of it heard before in {}: those lines are taken from there",
            job.name(),
            fmt(secs),
            names.join(", ")
        ));
        Ok(())
    }

    /// The print of a recording just transcribed (`made`, the job's `_print`), kept for finding parts of
    /// it in others later; the index's runs merged in the background when that's due.
    pub async fn keep_print(self: &Rc<Batch>, mid: Option<i64>, made: Option<Py>, key: Py) {
        let (Some(made), Some(mid), Some(prints)) = (made.filter(Py::truthy), mid, self.prints())
        else {
            return;
        };
        let p = prints.clone();
        let saved = blocking(move || p.save(mid, &key, &Print::from_py(&made)?)).await;
        let due = match saved {
            Err(e) => Err(e),
            Ok(_) if self.compacting.borrow().is_some() => Ok(false),
            Ok(_) => {
                let p = prints.clone();
                blocking(move || p.due()).await
            }
        };
        match due {
            Ok(true) => self.compact_prints(prints),
            Ok(false) => {}
            Err(e) => self.say(&format!(
                "prints: couldn't keep the print of #{mid} ({}: {})",
                class_name(&e),
                e.message
            )),
        }
    }

    /// Merge the index's runs in the background (a thread; the lanes don't wait for it).
    fn compact_prints(self: &Rc<Batch>, prints: Arc<Prints>) {
        let b = self.clone();
        let task = tokio::task::spawn_local(async move {
            match blocking(move || prints.compact(false)).await {
                Err(e) if e.kind != "Stopped" => b.say(&format!(
                    "prints: merging the index failed ({}: {}); it's tried again later",
                    class_name(&e),
                    e.message
                )),
                _ => {}
            }
            *b.compacting.borrow_mut() = None;
        });
        *self.compacting.borrow_mut() = Some(task);
    }

    /// A file transcribed before has no print yet (transcribed by an older pytts, or the prints were
    /// deleted).
    pub async fn print_wanted(&self, row: Option<&Dict>) -> bool {
        let (Some(prints), Some(row)) = (self.prints(), row) else {
            return false;
        };
        if get(row, "kind").str_value() != Some("ok") || get(row, "reused_from").truthy() {
            return false;
        }
        let Some(id) = fusion_reads::db::i(&get(row, "id")) else {
            return false;
        };
        blocking(move || prints.has(id)).await.is_ok_and(|has| !has)
    }

    /// Decode a file and print its sound, nothing else (a file transcribed before): its `_print`, or
    /// None (a file that won't decode now: no print, nothing else changes).
    pub async fn print_only(&self, src: &Path, lane: i64) -> Option<Py> {
        let tmp = match self.tempdir() {
            Ok(tmp) => tmp,
            Err(e) => {
                log::debug!("{}: not printed: {e:?}", src.display());
                return None;
            }
        };
        let got: Res<Py> = async {
            let mut media = src.to_path_buf();
            if pycompat::lower(fusion_config::path::PurePath::new(&src.to_string_lossy()).suffix())
                == ".whisper"
            {
                let (s2, t2) = (src.to_path_buf(), tmp.path.clone());
                media = tokio::task::spawn_blocking(move || A::extract_whisper_audio(&s2, &t2))
                    .await
                    .map_err(|e| Stop::failed("RuntimeError", e.to_string()))??;
            }
            let raw = tmp.path.join("raw.wav");
            self.state()
                .lane(lane, &file_name(src), "print", None, None);
            let (m, r) = (
                media.to_string_lossy().into_owned(),
                raw.to_string_lossy().into_owned(),
            );
            let sr = A::SR.to_string();
            self.ffmpeg(&[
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
            .await?;
            self.cpu_pool
                .call(2, move |_| crate::work::print_wav(&raw))
                .await
        }
        .await;
        drop(tmp);
        match got {
            Ok(made) => Some(made),
            Err(e) => {
                log::debug!("{}: not printed: {e:?}", src.display());
                None
            }
        }
    }
}
