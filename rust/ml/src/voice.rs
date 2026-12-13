//! voice.py's speakers from voiceprints (the `windows` backend): fixed 3 s windows in the speech, the
//! quiet ones left out, a CAM++ voiceprint each, clustered into speakers (an online pass, k-means,
//! near-identical speakers merged, tiny ones folded into their nearest, a 3-window majority vote), and
//! the windows' middles joined into turns; lines get the speaker they overlap most.
//! (pyannote, the other backend, is PyTorch: it stays with the original.)

use std::collections::HashMap;

use crate::Result;
use crate::campplus::Embedder;

pub const SR: usize = 16000;
pub const WIN_S: f64 = 3.0;
pub const HOP_S: f64 = 1.5;
pub const MIN_WIN_S: f64 = 1.0;
pub const CLUSTER_SIM: f32 = 0.5;
pub const MERGE_SIM: f32 = 0.6;
pub const MIN_SHARE: f64 = 0.03;
pub const MIN_RMS_DB: f64 = -50.0;
pub const MODEL_ID: &str = "wespeaker-voxceleb-campplus";

/// `voice_windows(spans, total)`: 3 s windows (1.5 s hop) inside each speech span; a 1-3 s span is one.
pub fn voice_windows(spans: Option<&[(usize, usize)]>, total: usize) -> Vec<(usize, usize)> {
    let (win, hop, min_len) = (
        (WIN_S * SR as f64) as usize,
        (HOP_S * SR as f64) as usize,
        (MIN_WIN_S * SR as f64) as usize,
    );
    let whole = [(0, total)];
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &(a, b) in spans.unwrap_or(&whole) {
        let b = b.min(total);
        if b < a || b - a < min_len {
            continue;
        }
        if b - a <= win {
            out.push((a, b));
            continue;
        }
        let mut s = a;
        while s + win <= b {
            out.push((s, s + win));
            s += hop;
        }
        if out.last().is_some_and(|l| b - l.1 >= hop / 2) {
            out.push((b - win, b));
        }
    }
    out
}

/// Loud enough to carry a voice: `10 log10(mean(seg²) + 1e-12) > MIN_RMS_DB`.
pub fn loud_enough(seg: &[f32]) -> bool {
    if seg.is_empty() {
        return false;
    }
    let ms = seg
        .iter()
        .map(|v| f64::from(*v) * f64::from(*v))
        .sum::<f64>()
        / seg.len() as f64;
    10.0 * (ms + 1e-12).log10() > MIN_RMS_DB
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum::<f64>() as f32
}

/// `_norm(v)`.
fn norm(v: &[f32]) -> Vec<f32> {
    let n = f64::from(dot(v, v).sqrt()).max(1e-9);
    v.iter().map(|x| (f64::from(*x) / n) as f32).collect()
}

/// `_centroids(E, labels)`: each label's normalised mean, the labels renumbered 0.. in sorted order.
fn centroids_of(e: &[Vec<f32>], labels: &[usize]) -> (Vec<Vec<f32>>, Vec<usize>) {
    let mut keys: Vec<usize> = labels.to_vec();
    keys.sort_unstable();
    keys.dedup();
    let dim = e.first().map_or(0, Vec::len);
    let mut c = Vec::with_capacity(keys.len());
    for &k in &keys {
        let mut sum = vec![0.0f32; dim];
        let mut n = 0u32;
        for (row, &l) in e.iter().zip(labels) {
            if l == k {
                for (s, v) in sum.iter_mut().zip(row) {
                    *s += *v;
                }
                n += 1;
            }
        }
        let mean: Vec<f32> = sum.iter().map(|s| s / n as f32).collect();
        c.push(norm(&mean));
    }
    let remap: HashMap<usize, usize> = keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
    let relabeled = labels.iter().map(|l| remap[l]).collect();
    (c, relabeled)
}

fn argmax(v: &[f32]) -> usize {
    let mut best = 0;
    for (i, x) in v.iter().enumerate() {
        if *x > v[best] {
            best = i;
        }
    }
    best
}

/// `cluster(E)`: speakers from time-ordered window voiceprints, numbered by first appearance.
pub fn cluster(e: &[Vec<f32>]) -> Vec<usize> {
    cluster_with(e, CLUSTER_SIM, MERGE_SIM, MIN_SHARE)
}

pub fn cluster_with(e: &[Vec<f32>], sim: f32, merge: f32, min_share: f64) -> Vec<usize> {
    let n = e.len();
    if n == 0 {
        return Vec::new();
    }
    let mut cents: Vec<Vec<f32>> = vec![e[0].clone()];
    let mut counts: Vec<f32> = vec![1.0];
    let mut labels = vec![0usize; n];
    for i in 1..n {
        let s: Vec<f32> = cents.iter().map(|c| dot(c, &e[i])).collect();
        let j = argmax(&s);
        if s[j] >= sim {
            labels[i] = j;
            let grown: Vec<f32> = cents[j]
                .iter()
                .zip(&e[i])
                .map(|(c, x)| c * counts[j] + x)
                .collect();
            cents[j] = norm(&grown);
            counts[j] += 1.0;
        } else {
            cents.push(e[i].clone());
            counts.push(1.0);
            labels[i] = cents.len() - 1;
        }
    }
    let (mut c, mut labels) = centroids_of(e, &labels);
    for _ in 0..5 {
        let nearest: Vec<usize> = e
            .iter()
            .map(|row| argmax(&c.iter().map(|k| dot(row, k)).collect::<Vec<f32>>()))
            .collect();
        (c, labels) = centroids_of(e, &nearest);
    }
    while c.len() > 1 {
        let k = c.len();
        let (mut bi, mut bj, mut best) = (0, 0, f32::NEG_INFINITY);
        for i in 0..k {
            for j in 0..k {
                let s = if i == j { -1.0 } else { dot(&c[i], &c[j]) };
                if s > best {
                    (bi, bj, best) = (i, j, s);
                }
            }
        }
        if best < merge {
            break;
        }
        for l in labels.iter_mut() {
            if *l == bj {
                *l = bi;
            }
        }
        (c, labels) = centroids_of(e, &labels);
    }
    let mut counts = vec![0usize; c.len()];
    for &l in &labels {
        counts[l] += 1;
    }
    let floor = (min_share * n as f64).max(2.0);
    let small: Vec<bool> = counts.iter().map(|&k| (k as f64) < floor).collect();
    if small.iter().any(|s| *s) && small.iter().any(|s| !*s) {
        let big: Vec<usize> = (0..c.len()).filter(|&i| !small[i]).collect();
        for i in 0..n {
            if small[labels[i]] {
                let s: Vec<f32> = big.iter().map(|&b| dot(&c[b], &e[i])).collect();
                labels[i] = big[argmax(&s)];
            }
        }
        (c, labels) = centroids_of(e, &labels);
    }
    let _ = c;
    if n >= 3 {
        let mut sm = labels.clone();
        for i in 1..n - 1 {
            if labels[i - 1] == labels[i + 1] && labels[i + 1] != labels[i] {
                sm[i] = labels[i - 1];
            }
        }
        labels = sm;
    }
    let mut order: Vec<usize> = Vec::new();
    for &l in &labels {
        if !order.contains(&l) {
            order.push(l);
        }
    }
    labels
        .iter()
        .map(|l| order.iter().position(|o| o == l).unwrap_or(0))
        .collect()
}

/// `turns_from_windows(windows, labels)`: each window owns the middle hop of itself (a span's edges at
/// its ends); same-label neighbours less than 0.3 s apart are one turn.
pub fn turns_from_windows(windows: &[(usize, usize)], labels: &[usize]) -> Vec<(i64, i64, usize)> {
    let (hop, gap) = ((HOP_S * SR as f64) as i64, (0.3 * SR as f64) as i64);
    let mut out: Vec<(i64, i64, usize)> = Vec::new();
    for (i, (&(a, b), &lab)) in windows.iter().zip(labels).enumerate() {
        let (a, b) = (a as i64, b as i64);
        let c = (a + b).div_euclid(2);
        let s = if i == 0 || windows[i - 1].1 as i64 <= a {
            a
        } else {
            a.max(c - hop / 2)
        };
        let e = if i + 1 == windows.len() || windows[i + 1].0 as i64 >= b {
            b
        } else {
            b.min(c + hop / 2)
        };
        match out.last_mut() {
            Some(last) if last.2 == lab && s - last.1 <= gap => last.1 = last.1.max(e),
            _ => out.push((s, e, lab)),
        }
    }
    out
}

/// `assign_speakers(segs, turns, reach)`: each line's speaker, the one its time overlaps most, else the
/// nearest turn within `reach` seconds.
pub fn assign_speakers(
    segs: &[(Option<f64>, Option<f64>)],
    turns: &[(f64, f64, String)],
    reach: f64,
) -> Vec<Option<String>> {
    segs.iter()
        .map(|&(s, e)| {
            let (Some(s), Some(e)) = (s, e) else {
                return None;
            };
            if turns.is_empty() {
                return None;
            }
            let mut overlap: Vec<(String, f64)> = Vec::new();
            for (ts, te, lab) in turns {
                let o = e.min(*te) - s.max(*ts);
                if o > 0.0 {
                    match overlap.iter_mut().find(|(l, _)| l == lab) {
                        Some(x) => x.1 += o,
                        None => overlap.push((lab.clone(), o)),
                    }
                }
            }
            if !overlap.is_empty() {
                let mut best = &overlap[0];
                for x in &overlap[1..] {
                    if x.1 > best.1 {
                        best = x;
                    }
                }
                return Some(best.0.clone());
            }
            let mid = (s + e) / 2.0;
            let (dist, lab) = turns
                .iter()
                .map(|(ts, te, lab)| ((mid - ts).abs().min((mid - te).abs()), lab))
                .min_by(|a, b| {
                    a.0.partial_cmp(&b.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.1.cmp(b.1))
                })?;
            (dist <= reach).then(|| lab.clone())
        })
        .collect()
}

/// `centroids(embs, labels)`: each speaker's normalised mean voiceprint, in first-appearance order.
pub fn centroids(e: &[Vec<f32>], labels: &[String]) -> Vec<(String, Vec<f32>)> {
    let mut out: Vec<(String, Vec<f32>)> = Vec::new();
    let dim = e.first().map_or(0, Vec::len);
    for lab in labels {
        if out.iter().any(|(l, _)| l == lab) {
            continue;
        }
        let mut sum = vec![0.0f32; dim];
        let mut n = 0u32;
        for (row, l) in e.iter().zip(labels) {
            if l == lab {
                for (s, v) in sum.iter_mut().zip(row) {
                    *s += *v;
                }
                n += 1;
            }
        }
        let mean: Vec<f32> = sum.iter().map(|s| s / n as f32).collect();
        out.push((lab.clone(), norm(&mean)));
    }
    out
}

/// `voiceprint(...)` with the windows backend: the windows kept, their labels ("S1", ...), the turns
/// and the voiceprints.
pub struct Voices {
    pub windows: Vec<(usize, usize)>,
    pub labels: Vec<String>,
    pub turns: Vec<(i64, i64, String)>,
    pub embs: Vec<Vec<f32>>,
}

pub fn voiceprint(
    audio: &[f32],
    spans: Option<&[(usize, usize)]>,
    embedder: &mut Embedder,
) -> Result<Voices> {
    let windows: Vec<(usize, usize)> = voice_windows(spans, audio.len())
        .into_iter()
        .filter(|&(a, b)| loud_enough(&audio[a..b.min(audio.len())]))
        .collect();
    if windows.is_empty() {
        return Ok(Voices {
            windows,
            labels: Vec::new(),
            turns: Vec::new(),
            embs: Vec::new(),
        });
    }
    let clips: Vec<&[f32]> = windows.iter().map(|&(a, b)| &audio[a..b]).collect();
    let embs = embedder.embed(&clips, 32)?;
    let labels = cluster(&embs);
    let turns = turns_from_windows(&windows, &labels)
        .into_iter()
        .map(|(a, b, l)| (a, b, format!("S{}", l + 1)))
        .collect();
    Ok(Voices {
        labels: labels.iter().map(|l| format!("S{}", l + 1)).collect(),
        windows,
        turns,
        embs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_and_turns() {
        assert_eq!(voice_windows(Some(&[(0, 8000)]), 100_000), vec![]);
        assert_eq!(
            voice_windows(Some(&[(0, 40_000)]), 100_000),
            vec![(0, 40_000)]
        );
        assert_eq!(
            voice_windows(Some(&[(0, 80_000)]), 100_000),
            vec![(0, 48_000), (24_000, 72_000)]
        );
        assert_eq!(
            voice_windows(Some(&[(0, 90_000)]), 100_000),
            vec![(0, 48_000), (24_000, 72_000), (42_000, 90_000)]
        );
        let w = voice_windows(None, 100_000);
        assert_eq!(w.first(), Some(&(0, 48_000)));
        let t = turns_from_windows(
            &[(0, 48_000), (24_000, 72_000), (48_000, 96_000)],
            &[0, 0, 1],
        );
        assert_eq!(t, vec![(0, 60_000, 0), (60_000, 96_000, 1)]);
        let a = assign_speakers(
            &[
                (Some(0.0), Some(2.0)),
                (Some(10.0), Some(11.0)),
                (None, Some(1.0)),
            ],
            &[(0.0, 3.0, "S1".into()), (8.5, 9.0, "S2".into())],
            2.0,
        );
        assert_eq!(a, vec![Some("S1".into()), Some("S2".into()), None]);
    }

    #[test]
    fn two_voices_are_two_speakers() {
        let a: Vec<f32> = norm(
            &(0..8)
                .map(|i| if i < 4 { 1.0 } else { 0.1 })
                .collect::<Vec<f32>>(),
        );
        let b: Vec<f32> = norm(
            &(0..8)
                .map(|i| if i < 4 { 0.1 } else { 1.0 })
                .collect::<Vec<f32>>(),
        );
        let e = vec![
            a.clone(),
            a.clone(),
            b.clone(),
            b.clone(),
            b.clone(),
            a.clone(),
            a,
        ];
        assert_eq!(cluster(&e), vec![0, 0, 1, 1, 1, 0, 0]);
    }
}
