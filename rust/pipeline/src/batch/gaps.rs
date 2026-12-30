//! `--fill-gaps` (ADR-133): transcribe only what a recording's lines don't cover yet and merge the
//! new lines in among the old ones. For recordings voice rules transcribed in part (only known
//! voices, or some voices left out): the rest is transcribed now, whoever speaks in it, and the lines
//! already there, with their corrections, stay as they are.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use fusion_audio as A;
use fusion_reads::gaps::{self as G, NewLine};
use fusion_reads::text::{self as T, Seg};
use pycompat::{Dict, Py};

use super::{Batch, Job, Outcome, Res, Stop, file_name, int, resolve, s};
use crate::work::Voiceprints;

/// What the catalogue already has of a recording.
#[derive(Default)]
pub struct Have {
    pub media_id: i64,
    /// Its lines' times (seconds on the media's clock).
    pub covered: Vec<(f64, f64)>,
    /// Its speaker turns (seconds, label), when its voices were indexed.
    pub turns: Vec<(f64, f64, String)>,
}

/// The label "already transcribed" spans get when they're muted.
const HAVE: &str = "\u{0}have";

impl Batch {
    /// The recording's lines and turns in the catalogue. Filling gaps needs it in the catalogue.
    pub fn have(&self, src: &Path) -> Res<Have> {
        let Some(store) = self.store() else {
            return Err(Stop::failed(
                "ValueError",
                "transcribing the rest needs the catalogue (db: on)",
            ));
        };
        let row = fusion_reads::db::one(
            &store,
            "SELECT id FROM media WHERE path = ?",
            &[s(&resolve(src))],
        )?;
        let Some(media_id) = row.and_then(|r| fusion_reads::db::i(fusion_reads::db::at(&r, "id")))
        else {
            return Err(Stop::failed(
                "LookupError",
                "this recording isn't in the catalogue yet: transcribe it first",
            ));
        };
        Ok(Have {
            media_id,
            covered: G::covered(&store, media_id)?,
            turns: G::turns(&store, media_id)?,
        })
    }

    /// Silence what the recording's lines already cover, so whisper hears only the rest. The
    /// prepared file is a copy of its own (never the recording itself).
    pub async fn mute_covered(&self, job: &Job, tmp: &Path, have: &Have) -> Res<()> {
        if have.covered.is_empty() {
            return Ok(());
        }
        let mut prepared = job.st.borrow().prepared.clone().unwrap_or_default();
        if !prepared.starts_with(tmp) {
            let copy = tmp.join("fill.wav");
            std::fs::copy(&prepared, &copy).map_err(|e| {
                Stop::from(fusion_config::path::os_error(
                    &e,
                    &prepared.to_string_lossy(),
                ))
            })?;
            prepared = copy;
            job.st.borrow_mut().prepared = Some(prepared.clone());
        }
        let sr = f64::from(A::SR);
        let turns: Vec<(i64, i64, String)> = {
            let st = job.st.borrow();
            have.covered
                .iter()
                .map(|(a, b)| {
                    (
                        (st.to_original.inverse(*a) * sr).round() as i64,
                        (st.to_original.inverse(*b) * sr).round() as i64,
                        HAVE.to_string(),
                    )
                })
                .filter(|(a, b, _)| b > a)
                .collect()
        };
        let drop: std::collections::HashSet<String> = [HAVE.to_string()].into_iter().collect();
        self.cpu_pool
            .call(job.prio, move |_| {
                crate::work::mute(&prepared, &turns, None, &drop)
            })
            .await?;
        Ok(())
    }

    /// Merge the new lines into the catalogue's transcript, mark the recording filled in and rewrite
    /// the files next to it. Voiceprints made now (only when it had none) are kept too.
    pub fn merge_gaps(
        &self,
        src: &Path,
        segs: &[Seg],
        speakers: &[Option<String>],
        vp: Option<&Voiceprints>,
        info: &Rc<RefCell<Dict>>,
    ) -> Res<i64> {
        let have = self.have(src)?;
        let Some(store) = self.store() else {
            return Ok(0);
        };
        if let Some(vp) = vp {
            self.save_voice(have.media_id, vp)?;
            self.voices_indexed.set(self.voices_indexed.get() + 1);
        }
        let lines: Vec<NewLine> = segs
            .iter()
            .zip(speakers.iter().chain(std::iter::repeat(&None)))
            .filter_map(|((a, b, text), sp)| {
                Some(NewLine {
                    t0: (*a)?,
                    t1: (*b)?,
                    text: text.clone(),
                    speaker: sp.clone(),
                    language: T::segment_language(text).map(str::to_string),
                })
            })
            .collect();
        let lines = G::only_new(&have.covered, lines);
        let added = G::merge(&store, have.media_id, &lines)?;
        if added > 0 {
            self.keep_doubts(&store, src, have.media_id, info, true);
        }
        G::mark_filled(&store, have.media_id, added)?;
        fusion_reads::catalog::touch(&store, have.media_id, None)?;
        fusion_reads::db::commit(&store)?;
        if added > 0 {
            match fusion_reads::catalog::write_sidecars(&store, have.media_id) {
                Ok(written) => {
                    info.borrow_mut().insert(
                        s("outputs"),
                        Py::List(written.iter().map(|w| s(w)).collect()),
                    );
                }
                Err(e) => self.say(&format!(
                    "{}: lines added, but the files next to it weren't rewritten ({})",
                    file_name(src),
                    e.message
                )),
            }
        }
        info.borrow_mut().insert(s("lines_added"), int(added));
        Ok(added)
    }

    /// The outcome of filling in a recording.
    pub fn filled(src: &Path, added: i64, audio_s: f64) -> Outcome {
        Outcome::new(
            src,
            "ok",
            if added == 0 {
                "transcribed the rest: nothing new was said in the parts left out".to_string()
            } else {
                format!(
                    "transcribed the rest: {added} new line{} merged in, the lines already there kept",
                    if added == 1 { "" } else { "s" }
                )
            },
        )
        .timed(0.0, audio_s)
    }
}

/// The new lines' speakers from the turns the catalogue keeps.
pub fn speakers_from_turns(segs: &[Seg], turns: &[(f64, f64, String)]) -> Vec<Option<String>> {
    let times: Vec<(Option<f64>, Option<f64>)> = segs.iter().map(|x| (x.0, x.1)).collect();
    fusion_ml::voice::assign_speakers(&times, turns, 2.0)
}

/// A file the gaps of which weren't filled: what happened, and the catalogue left as it was.
pub fn not_filled(src: &Path, e: Stop) -> Outcome {
    match e {
        Stop::Skip(why) => Outcome::new(
            src,
            "skipped",
            format!("transcribed the rest: nothing to add ({why})"),
        ),
        Stop::Failed(f) => {
            let mut o = Outcome::new(
                src,
                "failed",
                format!("FAILED to transcribe the rest: {}", f.text()),
            );
            o.trace = f.trace();
            o
        }
        Stop::Abandoned(_) => Outcome::new(src, "not run", "not run"),
        other => Outcome::new(
            src,
            "skipped",
            format!("transcribed the rest: nothing to add ({other:?})"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_lines_get_the_kept_turns_speakers() {
        let segs: Vec<Seg> = vec![
            (Some(1.0), Some(3.0), "a".into()),
            (Some(11.0), Some(14.0), "b".into()),
        ];
        let turns = vec![(0.0, 5.0, "S1".to_string()), (10.0, 15.0, "S2".to_string())];
        assert_eq!(
            speakers_from_turns(&segs, &turns),
            [Some("S1".to_string()), Some("S2".to_string())]
        );
    }

    #[test]
    fn a_fill_that_fails_or_finds_nothing_says_so_and_records_nothing() {
        let src = Path::new("/m/a.m4a");
        let o = not_filled(src, Stop::Skip("no speech".into()));
        assert_eq!(o.kind, "skipped");
        assert!(o.status.contains("nothing to add"), "{}", o.status);
        let o = not_filled(src, Stop::failed("RuntimeError", "whisper broke"));
        assert_eq!(o.kind, "failed");
        assert!(o.status.contains("whisper broke"), "{}", o.status);
        let o = Batch::filled(src, 3, 60.0);
        assert!(o.status.contains("3 new lines"), "{}", o.status);
    }
}
