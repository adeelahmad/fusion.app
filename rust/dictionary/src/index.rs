use crate::entry::{Entry, Kind};

struct Item {
    entry: Entry,
    shortcut: String,
    /// The text's start in lower case: what typing is matched against.
    text: String,
    note: String,
}

/// The entries in memory, for suggestions as you type.
#[derive(Default)]
pub struct Index {
    items: Vec<Item>,
}

/// How much of a snippet is matched by its words.
const HEAD: usize = 200;

impl Index {
    /// An index of the entries that aren't deleted.
    pub fn new(entries: &[Entry]) -> Index {
        let mut items: Vec<Item> = entries
            .iter()
            .filter(|e| !e.deleted && !e.text.is_empty())
            .map(|e| Item {
                shortcut: e.shortcut.to_lowercase(),
                text: e.text.chars().take(HEAD).collect::<String>().to_lowercase(),
                note: e.note.to_lowercase(),
                entry: e.clone(),
            })
            .collect();
        // the order within a rank: used most, then edited last, then the shorter, then by id (the same everywhere)
        items.sort_by(|a, b| {
            let (x, y) = (&a.entry, &b.entry);
            (y.uses.cmp(&x.uses))
                .then(y.updated.cmp(&x.updated))
                .then(x.text.len().cmp(&y.text.len()))
                .then(x.id.cmp(&y.id))
        });
        Index { items }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The entries `typed` may mean, the likeliest first: its shortcut, a shortcut or a text starting so, a word
    /// in the text or the note starting so, then a word one letter off (four letters or more).
    pub fn suggest(&self, typed: &str, limit: usize) -> Vec<&Entry> {
        let q = typed.trim().to_lowercase();
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let near = q.chars().count() >= 4;
        let mut found: Vec<(u8, &Entry)> = self
            .items
            .iter()
            .filter_map(|i| Some((rank(i, &q, near)?, &i.entry)))
            .collect();
        found.sort_by_key(|(r, _)| *r); // (stable: the index's order within a rank)
        let mut out: Vec<&Entry> = Vec::new();
        for (_, e) in found {
            if !out.iter().any(|o| o.text == e.text) {
                out.push(e);
            }
            if out.len() == limit {
                break;
            }
        }
        out
    }

    /// The first `limit` of them: used most, then edited last.
    pub fn most_used(&self, limit: usize) -> Vec<&Entry> {
        self.items.iter().take(limit).map(|i| &i.entry).collect()
    }

    /// A shortcut or a text starts so (`typed` in lower case).
    pub(crate) fn starts(&self, typed: &str) -> bool {
        self.items
            .iter()
            .any(|i| i.shortcut.starts_with(typed) || i.text.starts_with(typed))
    }

    /// The entry whose shortcut this is (the one edited last, when two have it). Capitals don't matter.
    pub fn expand(&self, shortcut: &str) -> Option<&Entry> {
        let q = shortcut.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        self.items
            .iter()
            .filter(|i| i.shortcut == q)
            .map(|i| &i.entry)
            .max_by(|a, b| a.updated.cmp(&b.updated).then(a.id.cmp(&b.id)))
    }
}

fn rank(i: &Item, q: &str, near: bool) -> Option<u8> {
    if i.shortcut == q {
        return Some(0);
    }
    if !i.shortcut.is_empty() && i.shortcut.starts_with(q) {
        return Some(1);
    }
    if i.text.starts_with(q) {
        return Some(2);
    }
    let starts = |t: &str| {
        t.match_indices(q).any(|(at, _)| {
            !t[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        })
    };
    if starts(&i.text) {
        return Some(3);
    }
    if starts(&i.note) {
        return Some(4);
    }
    (near && i.entry.kind == Kind::Word && i.text.split(' ').any(|w| one_off(w, q))).then_some(5)
}

/// One letter added, left out, changed or swapped with its neighbour.
fn one_off(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (a, b) = if a.len() > b.len() { (b, a) } else { (a, b) };
    if b.len() - a.len() > 1 {
        return false;
    }
    let at = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if a.len() < b.len() {
        return a[at..] == b[at + 1..];
    }
    at == a.len()
        || a[at + 1..] == b[at + 1..]
        || (at + 1 < a.len()
            && a[at] == b[at + 1]
            && a[at + 1] == b[at]
            && a[at + 2..] == b[at + 2..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, kind: Kind, text: &str, shortcut: &str, uses: u64) -> Entry {
        Entry {
            shortcut: shortcut.into(),
            uses,
            ..Entry::new(id, kind, text, 1)
        }
    }

    fn texts<'a>(i: &'a Index, q: &str) -> Vec<&'a str> {
        i.suggest(q, 9).iter().map(|e| e.text.as_str()).collect()
    }

    #[test]
    fn ranked_by_how_it_matches_then_by_use() {
        let i = Index::new(&[
            entry("1", Kind::Word, "Sana Mirza", "", 0),
            entry("2", Kind::Word, "Mirpur", "", 0),
            entry("3", Kind::Word, "Mirza", "", 7),
            entry("4", Kind::Snippet, "Kind regards,\nAlex", "mir", 0),
            entry("5", Kind::Snippet, "Best,\nAlex", "mirror", 0),
        ]);
        assert_eq!(
            texts(&i, "MIR"),
            [
                "Kind regards,\nAlex",
                "Best,\nAlex",
                "Mirza",
                "Mirpur",
                "Sana Mirza"
            ]
        );
        assert_eq!(i.suggest("mir", 2).len(), 2);
        assert!(i.suggest(" ", 5).is_empty());
        // inside a word isn't a match
        assert!(texts(&i, "irz").is_empty());
    }

    #[test]
    fn a_word_one_letter_off_is_found_last() {
        let i = Index::new(&[entry("1", Kind::Word, "Faraz", "", 0)]);
        for q in ["faras", "farraz", "fraz", "afraz", "faaraz"] {
            assert_eq!(texts(&i, q), ["Faraz"], "{q}");
        }
        for q in ["frz", "farooq", "fzrza"] {
            assert!(texts(&i, q).is_empty(), "{q}");
        }
        let ur = Index::new(&[entry("1", Kind::Word, "فراز", "", 0)]);
        assert_eq!(texts(&ur, "فرا"), ["فراز"]);
    }

    #[test]
    fn a_shortcut_two_have_is_the_one_edited_last() {
        let mut new = entry("a", Kind::Snippet, "new", ";a", 0);
        new.updated = 5;
        let mut gone = entry("c", Kind::Snippet, "gone", ";a", 0);
        gone.updated = 9;
        gone.deleted = true;
        let i = Index::new(&[new, entry("b", Kind::Snippet, "old", ";A", 9), gone]);
        assert_eq!(i.expand(";A").map(|e| e.text.as_str()), Some("new"));
        assert!(i.expand("").is_none());
        assert_eq!(i.len(), 2);
    }
}
