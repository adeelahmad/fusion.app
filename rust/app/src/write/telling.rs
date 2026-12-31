//! Which sentences of a text say most of what it's about: those closest to the whole, no two alike. By the search's
//! model, on this computer.

use std::path::Path;

use fusion_steps::decide::embedded;

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(x, y)| f64::from(x * y)).sum()
}

/// The places of the most telling ones, best first. What leaves somebody something to do tells more.
fn order(v: &[Vec<f32>], todo: &[f64]) -> Vec<usize> {
    let width = v.first().map_or(0, Vec::len);
    let mut middle = vec![0f32; width];
    for x in v {
        middle.iter_mut().zip(x).for_each(|(m, x)| *m += x);
    }
    let n = dot(&middle, &middle).sqrt().max(1e-9) as f32;
    middle.iter_mut().for_each(|m| *m /= n);
    let mut left: Vec<usize> = (0..v.len()).collect();
    let mut out: Vec<usize> = Vec::new();
    while !left.is_empty() {
        let worth = |i: usize| {
            let like = out.iter().map(|j| dot(&v[i], &v[*j])).fold(0.0, f64::max);
            dot(&v[i], &middle) + 0.3 * todo.get(i).copied().unwrap_or_default() - 0.5 * like
        };
        let best = (0..left.len())
            .max_by(|a, b| worth(left[*a]).total_cmp(&worth(left[*b])))
            .unwrap_or_default();
        out.push(left.remove(best));
    }
    out
}

/// Whether a sentence needs the one before it to be understood: "She needs a green jumper for it."
fn leans(s: &str) -> bool {
    let w: Vec<String> = s
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    let first = w.first().map_or("", String::as_str);
    let last = w.last().map_or("", String::as_str);
    [
        "he", "she", "it", "they", "his", "her", "their", "its", "this", "that", "these", "those",
    ]
    .contains(&first)
        || ["it", "them", "then", "that", "there"].contains(&last)
        || s.starts_with("Next one")
}

/// The places of those that fit in `most` letters, by `order`: the first sentence always, since it says what the rest is
/// about, and with one that leans on the one before it, that one too.
fn picked(sentences: &[String], order: &[usize], most: usize) -> Vec<usize> {
    let long = |i: usize| sentences[i].chars().count();
    let mut out: Vec<usize> = Vec::new();
    let mut room = most;
    for i in std::iter::once(0).chain(order.iter().copied()) {
        if i >= sentences.len() || out.contains(&i) {
            continue;
        }
        let mut both = vec![i];
        let mut at = i;
        while at > 0 && leans(&sentences[at]) {
            at -= 1;
            if !out.contains(&at) {
                both.push(at);
            }
        }
        let n: usize = both.iter().map(|i| long(*i)).sum();
        if out.is_empty() || n <= room {
            room = room.saturating_sub(n);
            out.extend(both);
        }
    }
    out.sort_unstable();
    out
}

/// `sentences` in as many letters as `most`, the least telling left out: their places, in order.
pub fn fit(cache: &Path, sentences: &[String], most: usize) -> Result<Vec<usize>, String> {
    let v = embedded(cache, sentences).map_err(|e| e.0)?;
    let todo = super::todo::likely(cache, sentences)?;
    Ok(picked(sentences, &order(&v, &todo), most))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_telling_ones_come_first_and_alike_ones_last() {
        let v = vec![vec![1.0, 0.0], vec![1.0, 0.0], vec![0.6, 0.8]];
        let o = order(&v, &[0.0; 3]);
        assert_eq!(o.len(), 3);
        // the second of two that say the same comes last
        assert!(matches!(o[2], 0 | 1) && o[..2].contains(&2), "{o:?}");
        assert_eq!(order(&v, &[0.0, 1.0, 0.0])[0], 1);
    }

    #[test]
    fn what_a_sentence_leans_on_comes_with_it() {
        let s = [
            "Parents' evening for Molly.",
            "The play is on 12 March.",
            "She needs a jumper for it.",
            "Oscar sits beside her now.",
        ]
        .map(str::to_string);
        assert_eq!(picked(&s, &[2, 3, 1, 0], 80), [0, 1, 2]);
        assert_eq!(picked(&s, &[2, 3, 1, 0], 54), [0, 3]);
        assert_eq!(picked(&s, &[3], 5), [0]);
    }
}
