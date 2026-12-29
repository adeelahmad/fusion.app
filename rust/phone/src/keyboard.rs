//! The keyboard: which keys there are, what each press does to the text, the bar above the keys and the search.
//! The iOS side draws [`Keyboard::rows`] and [`Keyboard::bar`], calls [`Keyboard::press`] and carries out the
//! [`Do`]s it answers.
//!
//! A shortcut becomes its text when a space, Return or a comma follows it; Delete right after puts back what was
//! typed. The search key turns the keys onto a search of the dictionary (on the phone), the archive and the
//! clipboard history (both on the owner's computer).

use fusion_dictionary::typing::Pick;
use fusion_dictionary::writing::Shown;
use fusion_dictionary::{Index, Kind};
use unicode_segmentation::UnicodeSegmentation;

use crate::client::{Clip, Found};
use crate::smart;

mod pen;
pub use pen::{Act, Field, Fix, Order, Panel, Tile, fixes};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Letters,
    Numbers,
    Symbols,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shift {
    #[default]
    Off,
    /// The next letter only.
    Once,
    Lock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Shift,
    Delete,
    Space,
    Return,
    Page(Page),
    /// The system's next keyboard.
    Globe,
    Search,
}

/// A key to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Cap {
    pub key: Key,
    /// What's on it ("" for Shift, Delete, Globe and Search: the platform's own symbols).
    pub label: String,
    /// Its width, a letter being 1.
    pub width: f64,
}

/// What a press asks the platform to do, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Do {
    /// Delete this many characters before the cursor.
    Delete(usize),
    Insert(String),
    NextKeyboard,
    /// Ask Fusion for this, then call [`Keyboard::found`]. Wait a moment first: more may be typed.
    Look(String),
    /// Count a use of this dictionary entry.
    Used(String),
    /// A clip whose text was cut in the list: fetch the whole of it, then insert.
    Clip(String),
    /// Keep this word in the dictionary.
    Add(String),
    /// Have Fusion write this, then call [`Keyboard::written`].
    Write(Order),
    /// Have the app listen, then call [`Keyboard::listening`] with the wish's id, or [`Keyboard::unheard`].
    Listen,
    /// That was all: tell the app.
    Enough(i64),
    /// Keep a prompt as a template of the person's own.
    Keep {
        name: String,
        ask: String,
    },
}

/// Something on the bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chip {
    /// Put this in place of the last `replaces` characters.
    Pick { pick: Pick, replaces: usize },
    /// Add the word to the dictionary.
    Add(String),
    /// Worked out from what was typed: a sum's answer, a date in words, an emoji.
    Smart {
        show: String,
        delete: usize,
        put: String,
    },
}

impl Chip {
    /// An emoji needs little room.
    pub fn small(&self) -> bool {
        matches!(self, Chip::Smart { delete: 0, show, .. } if show.graphemes(true).count() == 1)
    }
}

/// A row of the search's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub pick: Pick,
    /// The clip's text was cut: [`Do::Clip`].
    pub cut: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Remote {
    #[default]
    Quiet,
    Looking,
    /// Why the archive couldn't be searched.
    Failed(String),
}

#[derive(Clone, Debug, Default)]
struct Search {
    query: String,
    far: Vec<Row>,
    remote: Remote,
}

/// A shortcut just expanded, to undo with Delete.
#[derive(Clone, Debug)]
struct Expanded {
    typed: String,
    put: String,
}

impl Expanded {
    /// The text before the cursor still ends with it. iOS may show a keyboard only the last lines of a long text.
    fn just_put(&self, before: &str) -> bool {
        before.ends_with(&self.put)
            || (self.put.contains('\n') && !before.is_empty() && self.put.ends_with(before))
    }
}

#[derive(Debug, Default)]
pub struct Keyboard {
    page: Page,
    shift: Shift,
    search: Option<Search>,
    expanded: Option<Expanded>,
    /// The last press, and when (ms): a second Shift locks, a second space is a full stop.
    last: Option<(Key, i64)>,
    /// What stands in place of the keys, and how many orders were sent.
    stage: Option<pen::Stage>,
    turn: u64,
}

const DOUBLE_MS: i64 = 400;
/// The most chips on the bar.
const CHIPS: usize = 3;
/// How many words back an entry of several words may start ("sana m" for "Sana Mirza").
const WORDS_BACK: usize = 3;
const NEAR: usize = 5;

/// Marks that ride on the letter before them: one Delete takes both.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036f | 0x0610..=0x061a | 0x064b..=0x065f | 0x0670 | 0x200c | 0x200d | 0xfe0f)
}

/// How many Deletes take `s` away: one takes a letter with its marks, or a whole emoji.
fn deletes(s: &str) -> usize {
    s.graphemes(true).count()
}

/// What's typed since the last space.
fn token(before: &str) -> &str {
    let at = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    &before[at..]
}

/// The last `n` words with the spaces between them; None when there aren't that many on the line.
fn last_words(before: &str, n: usize) -> Option<&str> {
    let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
    if token(line).is_empty() {
        return None;
    }
    let mut at = line.len();
    for i in 0..n {
        let head = if i == 0 {
            line
        } else {
            line[..at].strip_suffix(' ')?
        };
        let t = token(head);
        if t.is_empty() {
            return None;
        }
        at = head.len() - t.len();
    }
    Some(&line[at..])
}

/// A word without the brackets and quotes before it.
fn bare(t: &str) -> &str {
    t.trim_start_matches(['(', '[', '{', '"', '“', '‘', '\''])
}

fn sentence_starts(before: &str) -> bool {
    let t = before.trim_end_matches(' ');
    t.is_empty()
        || t.ends_with('\n')
        || (t.len() < before.len() && t.ends_with(['.', '!', '?', '؟', '۔']))
}

impl Keyboard {
    pub fn shift(&self) -> Shift {
        self.shift
    }

    pub fn page(&self) -> Page {
        self.page
    }

    /// The search's words; None: not searching.
    pub fn searching(&self) -> Option<&str> {
        self.search.as_ref().map(|s| s.query.as_str())
    }

    pub fn remote(&self) -> Remote {
        self.search
            .as_ref()
            .map(|s| s.remote.clone())
            .unwrap_or_default()
    }

    /// The text before the cursor changed (or the field did). `caps`: the field starts sentences with a capital.
    pub fn moved(&mut self, before: &str, caps: bool) {
        if self.shift != Shift::Lock && self.search.is_none() && self.stage.is_none() {
            self.shift = if caps && sentence_starts(before) {
                Shift::Once
            } else {
                Shift::Off
            };
        }
    }

    /// The keys, row by row. `globe`: the system wants a next-keyboard key drawn; `done`: Return's label there.
    pub fn rows(&self, globe: bool, done: &str) -> Vec<Vec<Cap>> {
        let cap = |key, label: &str, width| Cap {
            key,
            label: label.into(),
            width,
        };
        // (every row is ten wide, so the letters stand in line)
        let chars = |s: &str, wide: f64| -> Vec<Cap> {
            s.chars()
                .map(|c| {
                    let up = self.page == Page::Letters && self.shift != Shift::Off;
                    let c = if up { c.to_ascii_uppercase() } else { c };
                    cap(Key::Char(c), &c.to_string(), wide)
                })
                .collect()
        };
        let (a, b, c) = match self.page {
            Page::Letters => ("qwertyuiop", "asdfghjkl", "zxcvbnm"),
            Page::Numbers => ("1234567890", "-/:;()$&@\"", ".,?!'"),
            Page::Symbols => ("[]{}#%^*+=", "_\\|~<>€£¥•", ".,?!'"),
        };
        let side = match self.page {
            Page::Letters => cap(Key::Shift, "", 1.5),
            Page::Numbers => cap(Key::Page(Page::Symbols), "#+=", 1.5),
            Page::Symbols => cap(Key::Page(Page::Numbers), "123", 1.5),
        };
        let mut third = vec![side];
        third.extend(chars(c, if self.page == Page::Letters { 1.0 } else { 1.4 }));
        third.push(cap(Key::Delete, "", 1.5));
        let mut fourth = vec![if self.page == Page::Letters {
            cap(Key::Page(Page::Numbers), "123", 1.5)
        } else {
            cap(Key::Page(Page::Letters), "ABC", 1.5)
        }];
        if globe {
            fourth.push(cap(Key::Globe, "", 1.1));
        }
        fourth.push(cap(Key::Search, "", 1.1));
        fourth.push(cap(Key::Space, "space", if globe { 4.2 } else { 5.3 }));
        let done = if self.search.is_some() {
            "insert"
        } else if self.saying().is_some() {
            "write"
        } else {
            done
        };
        fourth.push(cap(Key::Return, done, 2.1));
        vec![chars(a, 1.0), chars(b, 1.0), third, fourth]
    }

    /// `all`: the pencil's templates, for when the keys say what it should do.
    pub fn press(
        &mut self,
        key: Key,
        field: Field<'_>,
        index: &Index,
        all: &Shown,
        now: i64,
    ) -> Vec<Do> {
        let before = field.before;
        let twice = self
            .last
            .is_some_and(|(k, at)| k == key && (0..DOUBLE_MS).contains(&(now - at)));
        self.last = Some((key, now));
        match key {
            Key::Page(p) => {
                self.page = p;
                return Vec::new();
            }
            Key::Shift => {
                self.shift = match self.shift {
                    _ if twice => Shift::Lock,
                    Shift::Off => Shift::Once,
                    _ => Shift::Off,
                };
                return Vec::new();
            }
            Key::Globe => return vec![Do::NextKeyboard],
            Key::Search => {
                self.page = Page::Letters;
                self.shift = Shift::Off;
                self.expanded = None;
                self.stage = None;
                self.search = match self.search {
                    Some(_) => None,
                    None => Some(Search::default()),
                };
                return Vec::new();
            }
            _ => {}
        }
        if self.search.is_some() {
            return self.search_key(key, index);
        }
        if self.stage.is_some() {
            return self.say_key(key, field, all);
        }
        let undo = self.expanded.take();
        let mut out = Vec::new();
        match key {
            Key::Char(c) => {
                if [',', '.', '!', '?'].contains(&c)
                    && let Some(done) = self.expand(before, &c.to_string(), index)
                {
                    return done;
                }
                out.push(Do::Insert(c.to_string()));
                if self.shift == Shift::Once {
                    self.shift = Shift::Off;
                }
            }
            Key::Space => {
                if self.page != Page::Letters {
                    self.page = Page::Letters;
                }
                let words = before.strip_suffix(' ').unwrap_or(before);
                if twice && before.ends_with(' ') && words.ends_with(char::is_alphanumeric) {
                    // (a third space starts afresh)
                    self.last = None;
                    return vec![Do::Delete(1), Do::Insert(". ".into())];
                }
                if let Some(done) = self.expand(before, " ", index) {
                    return done;
                }
                out.push(Do::Insert(" ".into()));
            }
            Key::Return => {
                // the shortcut's text, and no line break: Return may send, and what's sent should be seen first
                if let Some(done) = self.expand(before, "", index) {
                    return done;
                }
                out.push(Do::Insert("\n".into()));
            }
            Key::Delete => match undo.filter(|e| e.just_put(before)) {
                Some(e) => {
                    out.push(Do::Delete(deletes(&e.put)));
                    out.push(Do::Insert(e.typed));
                }
                None => out.push(Do::Delete(1)),
            },
            _ => {}
        }
        out
    }

    /// The shortcut before the cursor becomes its text, with `end` after it.
    fn expand(&mut self, before: &str, end: &str, index: &Index) -> Option<Vec<Do>> {
        let whole = token(before);
        let (typed, e) = [whole, bare(whole)]
            .into_iter()
            .find_map(|t| index.expand(t).map(|e| (t, e)))?;
        if e.text == typed {
            return None;
        }
        let put = format!("{}{end}", e.text);
        self.expanded = Some(Expanded {
            typed: typed.to_string(),
            put: put.clone(),
        });
        Some(vec![
            Do::Delete(deletes(typed)),
            Do::Insert(put),
            Do::Used(e.id.clone()),
        ])
    }

    /// The bar above the keys while typing. `system`: completions the platform's own dictionary offers. `day_first`:
    /// how dates are written where the person is.
    pub fn bar(
        &self,
        before: &str,
        index: &Index,
        system: &[String],
        day_first: bool,
    ) -> Vec<Chip> {
        if self.search.is_some() || self.stage.is_some() {
            return Vec::new();
        }
        let smart: Vec<Chip> = smart::offers(before, day_first)
            .into_iter()
            .take(CHIPS)
            .map(|o| Chip::Smart {
                delete: deletes(&o.over),
                put: format!("{} ", o.text),
                show: o.text.trim_start().into(),
            })
            .collect();
        if !smart.is_empty() {
            return smart;
        }
        let space = if before.ends_with(' ') { "" } else { " " };
        let emoji = smart::emoji(before).iter().map(|e| Chip::Smart {
            show: (*e).into(),
            delete: 0,
            put: format!("{space}{e} "),
        });
        let mut out = self.words(before, index, system);
        if smart::emoji(before).len() > 1 {
            // (room for them: a word fewer)
            out.truncate(CHIPS - 1);
        }
        out.extend(emoji);
        out
    }

    fn words(&self, before: &str, index: &Index, system: &[String]) -> Vec<Chip> {
        let mut out: Vec<Chip> = Vec::new();
        let mut put = |pick: Pick, typed: &str| {
            let there = out
                .iter()
                .any(|c| matches!(c, Chip::Pick { pick: p, .. } if p.text == pick.text));
            if !there && pick.text != typed && out.len() < CHIPS {
                out.push(Chip::Pick {
                    pick,
                    replaces: deletes(typed),
                });
            }
        };
        // the longest stretch first: "sana m" says more than "m"
        for n in (2..=WORDS_BACK).rev() {
            if let Some(t) = last_words(before, n).map(bare) {
                let low = t.to_lowercase();
                for e in index.suggest(t, CHIPS) {
                    if e.text.to_lowercase().starts_with(&low) {
                        put(Pick::of(e), t);
                    }
                }
            }
        }
        let whole = token(before);
        let word = bare(whole);
        for t in [whole, word] {
            for e in index.suggest(t, CHIPS) {
                put(Pick::of(e), t);
            }
        }
        for s in system {
            let pick = Pick {
                text: s.clone(),
                ..Pick::default()
            };
            put(pick, word);
        }
        let word = word.trim_end_matches(|c: char| !c.is_alphanumeric() && !is_mark(c));
        let known = |t: &str| {
            index
                .suggest(t, CHIPS)
                .iter()
                .any(|e| e.text.eq_ignore_ascii_case(t) || e.shortcut.eq_ignore_ascii_case(t))
        };
        if out.len() < CHIPS
            && word.chars().filter(|c| c.is_alphabetic()).count() >= 3
            && !known(word)
        {
            out.push(Chip::Add(word.to_string()));
        }
        out
    }

    /// A chip was tapped.
    pub fn tap(&mut self, chip: &Chip) -> Vec<Do> {
        self.expanded = None;
        self.last = None;
        match chip {
            Chip::Add(w) => vec![Do::Add(w.clone())],
            Chip::Smart { delete, put, .. } => {
                let mut out = Vec::new();
                if *delete > 0 {
                    out.push(Do::Delete(*delete));
                }
                out.push(Do::Insert(put.clone()));
                out
            }
            Chip::Pick { pick, replaces } => {
                let mut out = Vec::new();
                if *replaces > 0 {
                    out.push(Do::Delete(*replaces));
                }
                // a word is followed by the next one; a snippet stands as it is
                let after = if pick.text.contains('\n') || pick.text.ends_with(['.', '!', '?']) {
                    ""
                } else {
                    " "
                };
                out.push(Do::Insert(format!("{}{after}", pick.text)));
                if !pick.entry.is_empty() {
                    out.push(Do::Used(pick.entry.clone()));
                }
                out
            }
        }
    }

    fn search_key(&mut self, key: Key, index: &Index) -> Vec<Do> {
        let Some(s) = self.search.as_mut() else {
            return Vec::new();
        };
        match key {
            Key::Char(c) => s.query.push(c),
            Key::Space if !s.query.is_empty() && !s.query.ends_with(' ') => s.query.push(' '),
            Key::Space => return Vec::new(),
            Key::Delete => while s.query.pop().is_some_and(is_mark) {},
            Key::Return => {
                return match self.rows_found(index, &[]).first() {
                    Some(r) => self.choose(&r.clone()),
                    None => Vec::new(),
                };
            }
            _ => return Vec::new(),
        }
        if self.shift == Shift::Once {
            self.shift = Shift::Off;
        }
        // the last answer is for other words
        s.far.clear();
        let q = s.query.trim().to_string();
        if q.is_empty() {
            s.remote = Remote::Quiet;
            return Vec::new();
        }
        s.remote = Remote::Looking;
        vec![Do::Look(q)]
    }

    /// The list under the search's words: the dictionary's, then Fusion's answer. With no words yet, what was used
    /// most and the newest clips (`clips`, the ones kept on the phone).
    pub fn rows_found(&self, index: &Index, clips: &[Clip]) -> Vec<Row> {
        let Some(s) = &self.search else {
            return Vec::new();
        };
        let q = s.query.trim();
        if q.is_empty() {
            return clips.iter().map(row_of_clip).collect();
        }
        let near = index.suggest(q, NEAR).into_iter().map(|e| Row {
            pick: Pick::of(e),
            cut: false,
        });
        let mut out: Vec<Row> = Vec::new();
        for r in near.chain(s.far.iter().cloned()) {
            if !out.iter().any(|o| o.pick.text == r.pick.text) {
                out.push(r);
            }
        }
        out
    }

    /// Fusion's answer for `query`; dropped when other words are there by now.
    pub fn found(&mut self, query: &str, answer: Result<(Vec<Found>, Vec<Clip>), String>) -> bool {
        let Some(s) = self.search.as_mut().filter(|s| s.query.trim() == query) else {
            return false;
        };
        match answer {
            Ok((found, clips)) => {
                s.remote = Remote::Quiet;
                s.far = found
                    .into_iter()
                    .filter(|f| !f.text.trim().is_empty())
                    .map(|f| Row {
                        pick: Pick {
                            text: f.text,
                            hint: f.title,
                            ..Pick::default()
                        },
                        cut: false,
                    })
                    .chain(clips.iter().filter(|c| !c.text.is_empty()).map(row_of_clip))
                    .collect();
            }
            Err(why) => s.remote = Remote::Failed(why),
        }
        true
    }

    /// A row of the list was tapped: the search closes and the text goes in.
    pub fn choose(&mut self, row: &Row) -> Vec<Do> {
        self.search = None;
        self.shift = Shift::Off;
        if row.cut {
            return vec![Do::Clip(row.pick.clip.clone())];
        }
        let mut out = vec![Do::Insert(row.pick.text.clone())];
        if !row.pick.entry.is_empty() {
            out.push(Do::Used(row.pick.entry.clone()));
        }
        out
    }
}

fn row_of_clip(c: &Clip) -> Row {
    Row {
        pick: Pick {
            text: c.text.clone(),
            hint: if c.app_name.is_empty() {
                "Copied".into()
            } else {
                format!("Copied in {}", c.app_name)
            },
            clip: c.id.clone(),
            ..Pick::default()
        },
        cut: c.cut,
    }
}

/// The kind a new entry is: one line of a few words is a word, anything longer a snippet.
pub fn kind_of(text: &str) -> Kind {
    if text.contains('\n') || text.split_whitespace().count() > 4 {
        Kind::Snippet
    } else {
        Kind::Word
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fusion_dictionary::Entry;

    fn index() -> Index {
        let entry = |id: &str, kind, text: &str, shortcut: &str| Entry {
            shortcut: shortcut.into(),
            ..Entry::new(id, kind, text, 1)
        };
        Index::new(&[
            entry("w", Kind::Word, "Sana Mirza", ""),
            entry("p", Kind::Word, "Postgres", ""),
            entry("a", Kind::Snippet, "12 Example Street", ";addr"),
        ])
    }

    /// A text field with the keyboard on it.
    #[derive(Default)]
    struct Typed {
        k: Keyboard,
        text: String,
        now: i64,
        other: Vec<Do>,
    }

    impl Typed {
        fn run(&mut self, done: Vec<Do>) {
            for d in done {
                match d {
                    Do::Delete(n) => {
                        let keep = self.text.graphemes(true).count() - n;
                        self.text = self.text.graphemes(true).take(keep).collect();
                    }
                    Do::Insert(s) => self.text.push_str(&s),
                    d => self.other.push(d),
                }
                self.k.moved(&self.text.clone(), true);
            }
        }
        fn key(&mut self, k: Key) {
            self.now += 1000;
            let field = Field {
                before: &self.text,
                selected: "",
            };
            let d = self
                .k
                .press(k, field, &index(), &Shown::default(), self.now);
            self.run(d);
        }
        fn quick(&mut self, k: Key) {
            self.now -= 900;
            self.key(k);
        }
        fn write(&mut self, s: &str) {
            for c in s.chars() {
                self.key(match c {
                    ' ' => Key::Space,
                    '\n' => Key::Return,
                    c => Key::Char(c),
                });
            }
        }
        fn chips(&self) -> Vec<Chip> {
            self.k.bar(&self.text, &index(), &[], true)
        }
    }

    #[test]
    fn a_shortcut_expands_and_delete_takes_it_back() {
        let mut f = Typed::default();
        f.write("to ;addr ");
        assert_eq!(f.text, "to 12 Example Street ");
        assert_eq!(f.other, [Do::Used("a".into())]);
        f.key(Key::Delete);
        assert_eq!(f.text, "to ;addr");
        f.key(Key::Delete);
        assert_eq!(f.text, "to ;add");
        let mut f = Typed::default();
        f.write("(;ADDR, ok");
        assert_eq!(f.text, "(12 Example Street, ok");
        let mut f = Typed::default();
        f.write(";addr\n");
        assert_eq!(
            f.text, "12 Example Street",
            "Return doesn't send unseen text"
        );
        f.write("\n");
        assert_eq!(f.text, "12 Example Street\n");
    }

    #[test]
    fn the_bar_offers_entries_and_new_words() {
        let mut f = Typed::default();
        f.write("I met sana m");
        let c = f.chips();
        assert!(
            matches!(&c[0], Chip::Pick { pick, replaces: 6 } if pick.text == "Sana Mirza"),
            "{c:?}"
        );
        let d = f.k.tap(&c[0]);
        f.run(d);
        assert_eq!(f.text, "I met Sana Mirza ");
        assert!(f.chips().is_empty(), "nothing typed since the space");
        f.write("Kubernetes,");
        assert_eq!(f.chips(), [Chip::Add("Kubernetes".into())]);
        f.write(" postgres");
        assert!(
            matches!(&f.chips()[..], [Chip::Pick { pick, .. }] if pick.text == "Postgres"),
            "its spelling, and not to be added again"
        );
        let c =
            f.k.bar("hel", &index(), &["hello".into(), "help".into()], true);
        assert_eq!(c.len(), 3);
    }

    #[test]
    fn the_bar_works_things_out() {
        let mut f = Typed::default();
        f.write("so 12+30");
        let c = f.chips();
        let d = f.k.tap(&c[0]);
        f.run(d);
        assert_eq!(f.text, "so 42 ");
        f.write("on 4/5");
        let c = f.chips();
        assert!(
            matches!(&c[0], Chip::Smart { show, .. } if show == "4 May"),
            "{c:?}"
        );
        let d = f.k.tap(&c[0]);
        f.run(d);
        assert_eq!(f.text, "so 42 on 4 May ");
        f.write("happy");
        let c = f.chips();
        assert_eq!(c.iter().filter(|c| c.small()).count(), 3);
        let d = f.k.tap(c.last().unwrap());
        f.run(d);
        assert_eq!(f.text, "so 42 on 4 May happy 🥳 ");
    }

    #[test]
    fn shift_and_spaces_as_on_any_iphone_keyboard() {
        let mut f = Typed::default();
        f.k.moved("", true);
        assert_eq!(f.k.shift(), Shift::Once);
        assert_eq!(f.k.rows(true, "return")[0][0].label, "Q");
        f.write("Ok");
        assert_eq!(f.k.shift(), Shift::Off);
        f.key(Key::Space);
        f.quick(Key::Space);
        assert_eq!(f.text, "Ok. ");
        assert_eq!(f.k.shift(), Shift::Once);
        f.key(Key::Shift);
        assert_eq!(f.k.shift(), Shift::Off);
        f.key(Key::Shift);
        f.quick(Key::Shift);
        assert_eq!(f.k.shift(), Shift::Lock);
        f.write("AB");
        assert_eq!(f.k.shift(), Shift::Lock);
        f.key(Key::Page(Page::Numbers));
        f.key(Key::Space);
        assert_eq!(f.k.page(), Page::Letters);
        for globe in [true, false] {
            for r in f.k.rows(globe, "return") {
                let w: f64 = r.iter().map(|c| c.width).sum();
                assert!((8.9..=10.01).contains(&w), "{w}");
            }
        }
    }

    #[test]
    fn the_search_lists_near_then_far_and_drops_late_answers() {
        let mut f = Typed::default();
        f.write("See ");
        f.key(Key::Search);
        f.write("pos");
        assert_eq!(f.text, "See ", "the keys write the search");
        assert_eq!(f.other.last(), Some(&Do::Look("pos".into())));
        assert_eq!(f.k.remote(), Remote::Looking);
        let hit = Found {
            text: "The post office closes at 5.".into(),
            title: "Call".into(),
            ..Found::default()
        };
        let clip = Clip {
            id: "c1".into(),
            text: "position…".into(),
            cut: true,
            ..Clip::default()
        };
        assert!(!f.k.found("po", Ok((vec![hit.clone()], vec![]))));
        assert!(f.k.found("pos", Ok((vec![hit], vec![clip]))));
        let rows = f.k.rows_found(&index(), &[]);
        let texts: Vec<&str> = rows.iter().map(|r| r.pick.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Postgres", "The post office closes at 5.", "position…"]
        );
        let mut again = Keyboard {
            search: f.k.search.clone(),
            ..Keyboard::default()
        };
        assert_eq!(again.choose(&rows[2]), [Do::Clip("c1".into())]);
        let d = f.k.choose(&rows[1]);
        f.run(d);
        assert_eq!(f.text, "See The post office closes at 5.");
        assert!(f.k.searching().is_none());
    }

    #[test]
    fn the_search_works_offline() {
        let mut f = Typed::default();
        f.key(Key::Search);
        f.write("sana");
        f.k.found("sana", Err("Your Fusion can't be reached.".into()));
        assert!(matches!(f.k.remote(), Remote::Failed(_)));
        f.key(Key::Return);
        assert_eq!(f.text, "Sana Mirza");
    }

    #[test]
    fn urdu_letters_and_their_marks_go_together() {
        assert_eq!(deletes("زِندگی"), 5);
        assert_eq!(token("یہ اردو"), "اردو");
        assert_eq!(last_words("a b c", 2), Some("b c"));
        assert_eq!(last_words("a b ", 2), None);
        assert_eq!(last_words("a\nb", 2), None);
        assert_eq!(kind_of("Sana Mirza"), Kind::Word);
        assert_eq!(kind_of("Dear all,\nthanks"), Kind::Snippet);
    }
}
