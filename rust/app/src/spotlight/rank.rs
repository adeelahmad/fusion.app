//! How well a name answers what's typed: the whole of it, its beginning, its words' beginnings, a word inside, or the
//! same with a letter wrong.

use fusion_reads::words::norm;

/// At least this, and a name is one the person may have meant.
pub const ENOUGH: f64 = 40.0;

fn words(text: &str) -> Vec<String> {
    norm(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// What's typed, ready to compare with many names.
#[derive(Debug, Clone)]
pub struct Typed {
    whole: String,
    words: Vec<String>,
}

impl Typed {
    pub fn new(q: &str) -> Typed {
        let words = words(q);
        Typed {
            whole: words.join(" "),
            words,
        }
    }

    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// 0 (not it) to 100 (that name exactly).
    pub fn score(&self, name: &str) -> f64 {
        if self.words.is_empty() {
            return 0.0;
        }
        let of = words(name);
        let all = of.join(" ");
        if all == self.whole {
            return 100.0;
        }
        // of two names that begin the same, the shorter is nearer
        let longer =
            (all.chars().count() as f64 - self.whole.chars().count() as f64).clamp(0.0, 40.0) * 0.2;
        let each =
            |f: &dyn Fn(&str, &str) -> bool| self.words.iter().all(|w| of.iter().any(|x| f(x, w)));
        let best = if all.starts_with(&self.whole) {
            92.0
        } else if all.contains(&format!(" {}", self.whole)) {
            84.0
        } else if each(&|x, w| x.starts_with(w)) {
            76.0
        } else if each(&|x, w| w.chars().count() > 2 && x.contains(w)) {
            58.0
        } else if each(&|x, w| x.starts_with(w) || near(x, w)) {
            55.0
        } else {
            return 0.0;
        };
        best - longer
    }
}

/// `typed` is `name` (or its beginning, while it's being typed) with a letter or two wrong, missing, extra or swapped.
fn near(name: &str, typed: &str) -> bool {
    let t: Vec<char> = typed.chars().collect();
    let allowed = match t.len() {
        0..=3 => return false,
        4..=7 => 1,
        _ => 2,
    };
    let n: Vec<char> = name.chars().collect();
    // people get the first letter right: without this, every short word is near another
    if n.first() != t.first() {
        return false;
    }
    if n.len() + allowed < t.len() {
        return false;
    }
    // distances from `typed` to every beginning of `name`
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=n.len()).collect();
    for i in 1..=t.len() {
        let mut row = vec![i];
        for j in 1..=n.len() {
            let mut d = (last[j] + 1)
                .min(row[j - 1] + 1)
                .min(last[j - 1] + usize::from(t[i - 1] != n[j - 1]));
            if i > 1 && j > 1 && t[i - 1] == n[j - 2] && t[i - 2] == n[j - 1] {
                d = d.min(before[j - 2] + 1);
            }
            row.push(d);
        }
        before = std::mem::replace(&mut last, row);
    }
    last.iter().any(|d| *d <= allowed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearer_names_score_higher() {
        let t = Typed::new("same");
        assert_eq!(t.score("Same"), 100.0);
        assert!(t.score("Same or not?") > t.score("Is it the same voice"));
        assert!(t.score("Is it the same voice") > ENOUGH);
        assert_eq!(t.score("Duplicates"), 0.0);
        let t = Typed::new("wat fol");
        assert!(t.score("Watched folders") > 70.0);
        assert_eq!(Typed::new("  ").score("Anything"), 0.0);
        assert!(Typed::new("José").score("jose maria") > 80.0);
        assert!(Typed::new("علی").score("علی احمد") > 80.0);
    }

    #[test]
    fn a_wrong_letter_still_finds_it() {
        for (typed, name) in [
            ("dupliactes", "Duplicates"),
            ("dulicates", "Duplicates"),
            ("wacthed", "Watched folders"),
            ("sandbx", "Sandboxes"),
            ("worflows", "Workflows"),
        ] {
            let s = Typed::new(typed).score(name);
            assert!((ENOUGH..60.0).contains(&s), "{typed} {name} {s}");
        }
        assert_eq!(
            Typed::new("cat").score("Cut"),
            0.0,
            "three letters are taken as typed"
        );
        assert_eq!(Typed::new("budget").score("Gadgets"), 0.0);
    }
}
