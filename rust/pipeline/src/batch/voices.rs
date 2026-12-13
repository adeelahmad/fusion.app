//! Who speaks: voiceprints, the voices the catalogue knows, and what collections' voice rules make of
//! a file (transcribe it, leave parts of it out, or only index its voices).

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use fusion_audio as A;
use fusion_reads::py::get_or_none;
use fusion_reads::voicerules;
use pycompat::{Dict, Py};

use super::{Batch, Job, Res, int, round, s};
use crate::work::Voiceprints;

/// Every 2nd window (3 s spacing) goes into the voice index.
pub const STORE_EVERY: usize = 2;

/// `a @ b` of two float32 vectors.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// `c / max(norm(c), 1e-9)` in float32.
fn unit(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter().map(|x| x / n).collect()
}

/// Seconds each speaker talks in a file.
fn talk(vp: &Voiceprints) -> HashMap<String, f64> {
    let mut t: HashMap<String, f64> = HashMap::new();
    for (a, b, lab) in &vp.turns_s {
        *t.entry(lab.clone()).or_default() += (b - a).max(0.0);
    }
    t
}

fn rule_str(r: &Py, k: &str) -> String {
    get_or_none(r, k).to_str()
}

fn rule_voices(r: &Py) -> Vec<i64> {
    match get_or_none(r, "voices") {
        Py::List(v) | Py::Tuple(v) => v.iter().filter_map(fusion_reads::db::i).collect(),
        _ => Vec::new(),
    }
}

/// What of a file is transcribed, by who speaks in it.
pub struct Decision {
    /// The speakers to keep (None: everyone).
    pub keep: Option<HashSet<String>>,
    /// The speakers to leave out.
    pub drop: HashSet<String>,
    /// Why it isn't transcribed at all ("" when it is).
    pub why: String,
}

impl Batch {
    pub fn voices_wanted(&self) -> bool {
        self.c.diarize != "off" && !self.features.off("voice")
    }

    /// Who speaks decides what's transcribed (only_known_voices, or collections' voice rules), and it
    /// can be told: voiceprints work and there's a catalogue of voices.
    pub fn gating(&self) -> bool {
        // (a transcribe rule only matters with only_known_voices; a don't rule always does)
        let leave_out = self
            .voice_rules
            .borrow()
            .iter()
            .any(|r| rule_str(r, "action") == "skip");
        (self.c.only_known_voices || leave_out) && self.voices_wanted() && self.store().is_some()
    }

    /// Voices you've named count as known (known_voices: named), not just those of collections' rules.
    pub fn named_count(&self) -> bool {
        let k = if self.c.known_voices.is_empty() {
            "named"
        } else {
            &self.c.known_voices
        };
        k != "collections"
    }

    /// For each voice the rules name: the file's speakers (labels) that are that voice, by its prints.
    fn rule_hits(
        &self,
        vp: Option<&Voiceprints>,
        min_seconds: f64,
    ) -> Res<HashMap<i64, HashSet<String>>> {
        let mut out: HashMap<i64, HashSet<String>> = HashMap::new();
        let (Some(vp), Some(store)) = (vp, self.store()) else {
            return Ok(out);
        };
        let rules = self.voice_rules.borrow().clone();
        if rules.is_empty() {
            return Ok(out);
        }
        let ids: Vec<i64> = rules.iter().flat_map(rule_voices).collect();
        let voices = store.voice_vectors(&ids)?;
        let talk = talk(vp);
        let sim = self.c.group_sim as f32;
        for (lab, vec) in fusion_ml::voice::centroids(&vp.embs, &vp.labels) {
            if talk.get(&lab).copied().unwrap_or(0.0) < min_seconds {
                continue;
            }
            let c = unit(&vec);
            for (vid, _, vc, members) in &voices {
                if vc.len() != c.len() || dot(vc, &c) < sim {
                    continue;
                }
                let alike: Vec<f32> = members
                    .iter()
                    .filter(|m| m.len() == c.len())
                    .map(|m| dot(m, &c))
                    .collect();
                if (alike.is_empty() || alike.iter().copied().fold(f32::MIN, f32::max) >= sim)
                    && let Some(vid) = fusion_reads::db::i(vid)
                {
                    out.entry(vid).or_default().insert(lab.clone());
                }
            }
        }
        Ok(out)
    }

    /// What of a file is transcribed, by who speaks in it. `decided`: an earlier run already chose to
    /// transcribe it (resuming), so only the leaving out still applies.
    pub fn voice_decision(
        &self,
        vp: Option<&Voiceprints>,
        decided: bool,
        info: &mut Dict,
    ) -> Res<Decision> {
        let hits = self.rule_hits(vp, 2.0)?; // a couple of seconds is enough to leave someone out ...
        let store = self.store();
        let names: HashMap<i64, String> = match (&store, hits.is_empty()) {
            (Some(st), false) => st
                .voice_vectors(&hits.keys().copied().collect::<Vec<_>>())?
                .into_iter()
                .filter_map(|(vid, name, _, _)| Some((fusion_reads::db::i(&vid)?, name.to_str())))
                .collect(),
            _ => HashMap::new(),
        };
        let talk = vp.map(talk).unwrap_or_default();
        let rules = self.voice_rules.borrow().clone();
        let matched = |action: &str, scope: &str| -> Vec<(Py, HashSet<String>, Vec<String>)> {
            let mut out = Vec::new();
            for r in &rules {
                if rule_str(r, "action") != action || rule_str(r, "scope") != scope {
                    continue;
                }
                let vids = rule_voices(r);
                let mut labs: HashSet<String> = vids
                    .iter()
                    .filter_map(|v| hits.get(v))
                    .flatten()
                    .cloned()
                    .collect();
                if action == "transcribe" {
                    // ... to make a recording transcribed, as for named voices: 4 s
                    labs.retain(|l| talk.get(l).copied().unwrap_or(0.0) >= 4.0);
                }
                if !labs.is_empty() {
                    let mut who: Vec<String> = vids
                        .iter()
                        .filter(|v| hits.get(v).is_some_and(|h| !h.is_disjoint(&labs)))
                        .filter_map(|v| names.get(v).cloned())
                        .collect();
                    who.sort();
                    who.dedup();
                    out.push((r.clone(), labs, who));
                }
            }
            out
        };
        let skip_file = matched("skip", "file");
        if let Some((r, _, who)) = skip_file.first() {
            let mut d = Dict::new();
            d.insert(s("skipped"), s(&voicerules::describe(r)));
            d.insert(s("voices"), Py::List(who.iter().map(|w| s(w)).collect()));
            info.insert(s("voice_rules"), Py::Dict(d));
            return Ok(Decision {
                keep: None,
                drop: HashSet::new(),
                why: format!(
                    "{} speaks in it, and {}",
                    who.join(", "),
                    voicerules::describe(r)
                ),
            });
        }
        let parts_skip = matched("skip", "parts");
        let drop: HashSet<String> = parts_skip
            .iter()
            .flat_map(|(_, labs, _)| labs.iter().cloned())
            .collect();
        let mut applied: Vec<String> = parts_skip
            .iter()
            .map(|(r, _, _)| voicerules::describe(r))
            .collect();
        let mut keep = None;
        if self.c.only_known_voices && !decided {
            let known = if self.named_count() {
                self.known_voices(vp, 4.0)?
            } else {
                Vec::new()
            };
            let whole = matched("transcribe", "file");
            let parts = matched("transcribe", "parts");
            let sorted = |names: Vec<String>| {
                let mut v = names;
                v.sort();
                v.dedup();
                Py::List(v.iter().map(|n| s(n)).collect())
            };
            if !known.is_empty() || !whole.is_empty() {
                let mut all = known.clone();
                all.extend(whole.iter().flat_map(|(_, _, who)| who.iter().cloned()));
                info.insert(s("known_voices"), sorted(all));
            } else if !parts.is_empty() {
                let k: HashSet<String> = parts
                    .iter()
                    .flat_map(|(_, labs, _)| labs.iter().cloned())
                    .filter(|l| !drop.contains(l))
                    .collect();
                keep = Some(k);
                applied.extend(parts.iter().map(|(r, _, _)| voicerules::describe(r)));
                info.insert(
                    s("known_voices"),
                    sorted(
                        parts
                            .iter()
                            .flat_map(|(_, _, who)| who.iter().cloned())
                            .collect(),
                    ),
                );
            } else {
                return Ok(Decision {
                    keep: None,
                    drop: HashSet::new(),
                    why: if vp.is_some() {
                        "no known voice speaks in it"
                    } else {
                        "no voices found"
                    }
                    .into(),
                });
            }
        }
        if !applied.is_empty() {
            let mut d = Dict::new();
            d.insert(
                s("applied"),
                Py::List(applied.iter().map(|a| s(a)).collect()),
            );
            info.insert(s("voice_rules"), Py::Dict(d));
        }
        Ok(Decision {
            keep,
            drop,
            why: String::new(),
        })
    }

    /// Named voices (not "Unknown N") that speak in a file, by its voiceprints. Same test as grouping:
    /// alike enough to the voice and to one of its speakers.
    pub fn known_voices(&self, vp: Option<&Voiceprints>, min_seconds: f64) -> Res<Vec<String>> {
        let (Some(vp), Some(store)) = (vp, self.store()) else {
            return Ok(Vec::new());
        };
        let named = store.named_voice_vectors()?;
        if named.is_empty() {
            return Ok(Vec::new());
        }
        let talk = talk(vp);
        let sim = self.c.group_sim as f32;
        let mut found: Vec<String> = Vec::new();
        for (lab, vec) in fusion_ml::voice::centroids(&vp.embs, &vp.labels) {
            if talk.get(&lab).copied().unwrap_or(0.0) < min_seconds {
                continue; // a few words aren't enough to say who it is
            }
            let c = unit(&vec);
            for (name, vc, members) in &named {
                if vc.len() != c.len() || dot(vc, &c) < sim {
                    continue;
                }
                let alike: Vec<f32> = members
                    .iter()
                    .filter(|m| m.len() == c.len())
                    .map(|m| dot(m, &c))
                    .collect();
                if alike.is_empty() || alike.iter().copied().fold(f32::MIN, f32::max) >= sim {
                    found.push(name.to_str());
                }
            }
        }
        found.sort();
        found.dedup();
        Ok(found)
    }

    /// Speaker turns + voiceprints for the whole prepared file, mapped to the media clock.
    pub async fn voiceprints(&self, job: &Job) -> Res<Option<Voiceprints>> {
        let (prepared, spans) = {
            let st = job.st.borrow();
            (
                st.prepared.clone().unwrap_or_default(),
                if st.use_vad { st.spans.clone() } else { None },
            )
        };
        let t = Instant::now();
        let mut vp = self
            .cpu_pool
            .call(job.prio.max(1), move |m| {
                crate::work::voiceprint(m, &prepared, spans.as_deref())
            })
            .await?;
        job.timed("voiceprints", t.elapsed().as_secs_f64());
        job.info.borrow_mut().insert(s("voice_model"), s(&vp.model)); // indexed (even when no voice was found): not redone
        if !vp.note.is_empty() {
            self.say(&format!("{}: {}", job.name(), vp.note));
        }
        if vp.windows.is_empty() {
            return Ok(None);
        }
        let sr = f64::from(A::SR);
        let st = job.st.borrow();
        let m = &st.to_original;
        vp.windows_s = vp
            .windows
            .iter()
            .map(|&(a, b)| {
                (
                    round(m.call(a as f64 / sr, false), 3),
                    round(m.call(b as f64 / sr, true), 3),
                )
            })
            .collect();
        vp.turns_s = vp
            .turns
            .iter()
            .map(|(a, b, lab)| {
                (
                    round(m.call(*a as f64 / sr, false), 3),
                    round(m.call(*b as f64 / sr, true), 3),
                    lab.clone(),
                )
            })
            .collect();
        Ok(Some(vp))
    }

    pub fn save_voice(&self, mid: i64, vp: &Voiceprints) -> Res<()> {
        let Some(store) = self.store() else {
            return Ok(());
        };
        let floats = |v: &[f32]| Py::List(v.iter().map(|x| Py::Float(f64::from(*x))).collect());
        let mut per: HashMap<String, (f64, i64)> = HashMap::new();
        for (a, b, lab) in &vp.turns_s {
            let p = per.entry(lab.clone()).or_default();
            p.0 += (b - a).max(0.0);
            p.1 += 1;
        }
        let mut speakers = Dict::new();
        for (lab, vec) in fusion_ml::voice::centroids(&vp.embs, &vp.labels) {
            let (secs, turns) = per.get(&lab).copied().unwrap_or((0.0, 0));
            let mut row = Dict::new();
            row.insert(s("seconds"), Py::Float(round(secs, 1)));
            row.insert(s("turns"), int(turns));
            row.insert(s("centroid"), floats(&vec));
            speakers.insert(s(&lab), Py::Dict(row));
        }
        let mut count: HashMap<&str, usize> = HashMap::new();
        let mut windows = Vec::new();
        for (((a, b), lab), emb) in vp.windows_s.iter().zip(&vp.labels).zip(&vp.embs) {
            let n = count.entry(lab.as_str()).or_default();
            *n += 1;
            if (*n - 1).is_multiple_of(STORE_EVERY) {
                windows.push(Py::Tuple(vec![
                    Py::Float(*a),
                    Py::Float(*b),
                    s(lab),
                    floats(emb),
                ]));
            }
        }
        let turns: Vec<Py> = vp
            .turns_s
            .iter()
            .map(|(a, b, lab)| Py::Tuple(vec![Py::Float(*a), Py::Float(*b), s(lab)]))
            .collect();
        store.save_voice(&int(mid), &s(&vp.model), &speakers, &windows, &turns)?;
        self.group(Some(mid));
        Ok(())
    }

    /// Same person across files -> one voice (an existing one, or a new "Unknown N").
    pub fn group(&self, media_id: Option<i64>) {
        let Some(store) = self.store() else {
            return;
        };
        if !self.c.group_voices {
            return;
        }
        match store.group_speakers(media_id, self.c.group_sim, 8.0, false) {
            Ok(got) => {
                let mut g = self.grouping.borrow_mut();
                for k in ["linked", "new"] {
                    let n = got.get_str(k).and_then(fusion_reads::db::i).unwrap_or(0);
                    match g.iter_mut().find(|(x, _)| x == k) {
                        Some(e) => e.1 += n,
                        None => g.push((k.to_string(), n)),
                    }
                }
            }
            Err(e) => self.say(&format!(
                "db: couldn't group voices: {}: {}",
                e.kind, e.message
            )),
        }
    }
}
