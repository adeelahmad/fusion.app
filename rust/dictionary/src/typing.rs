//! What a keyboard does with each key: words go through as you type them, and when one may be a dictionary entry
//! it's held (underlined) with suggestions beside it. A word nothing matches is let go at once, so typing feels
//! as it does on any keyboard. `;;` starts a search of the archive and the clipboard history.
//!
//! The keyboard itself (the Mac's input method) turns [`Did`] into calls to the app being typed in.

use crate::entry::Entry;
use crate::index::Index;

/// Typed first, it searches the archive.
pub const SEARCH: &str = ";;";
/// The most suggestions shown.
pub const SHOWN: usize = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    Enter,
    Tab,
    Escape,
    Up,
    Down,
    /// Any other key (an arrow, Cmd+something): the word ends.
    Other,
}

/// Something that can be typed for you.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pick {
    /// What's typed.
    pub text: String,
    /// What the list says beside it: the shortcut, or where it was found.
    pub hint: String,
    /// The dictionary entry it is ("" for one from the archive).
    pub entry: String,
    /// The clip it is ("" for others).
    pub clip: String,
}

impl Pick {
    pub fn of(e: &Entry) -> Pick {
        Pick {
            text: e.text.clone(),
            hint: if e.shortcut.is_empty() {
                e.note.clone()
            } else {
                e.shortcut.clone()
            },
            entry: e.id.clone(),
            ..Pick::default()
        }
    }
}

/// What a key did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Did {
    /// Type this into the app now.
    pub commit: Option<String>,
    /// The key is done with; false: the app gets it too, after `commit`.
    pub handled: bool,
    /// Something was picked: count the use.
    pub picked: Option<Pick>,
    /// Search the archive for this (an empty answer until [`Typing::found`]).
    pub search: Option<String>,
}

#[derive(Debug, Default)]
pub struct Typing {
    held: String,
    picks: Vec<Pick>,
    at: Option<usize>,
    /// Nothing matched this word: the rest of it goes straight through.
    through: bool,
}

/// Letters, digits and marks inside words.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '_') || is_mark(c)
}

/// Combining marks (Urdu's zer and zabar, accents typed apart).
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036f | 0x0610..=0x061a | 0x064b..=0x065f | 0x0670 | 0x200c | 0x200d)
}

impl Typing {
    /// What's held, to show underlined.
    pub fn held(&self) -> &str {
        &self.held
    }

    /// The suggestions to show, and the one picked out.
    pub fn picks(&self) -> (&[Pick], Option<usize>) {
        (&self.picks, self.at)
    }

    /// Searching the archive.
    pub fn searching(&self) -> bool {
        self.held.starts_with(SEARCH)
    }

    /// What the search for `query` found; ignored when something else is typed by now.
    pub fn found(&mut self, query: &str, picks: Vec<Pick>) -> bool {
        if !self.searching() || self.held[SEARCH.len()..].trim() != query {
            return false;
        }
        self.picks = picks;
        self.picks.truncate(SHOWN);
        self.at = (!self.picks.is_empty()).then_some(0);
        true
    }

    /// The app lost the focus or the keyboard changed: what's held is typed as it is.
    pub fn end(&mut self) -> Option<String> {
        self.through = false;
        self.let_go()
    }

    /// Pick suggestion `n` (clicked, or its number).
    pub fn pick(&mut self, n: usize) -> Did {
        let Some(p) = self.picks.get(n).cloned() else {
            return Did {
                handled: true,
                ..Did::default()
            };
        };
        self.let_go();
        Did {
            commit: Some(p.text.clone()),
            handled: true,
            picked: Some(p),
            search: None,
        }
    }

    pub fn key(&mut self, key: Key, index: &Index) -> Did {
        let held = || Did {
            handled: true,
            ..Did::default()
        };
        if self.held.is_empty() {
            return match key {
                Key::Char(c) => self.first(c, index),
                Key::Backspace => Did::default(),
                _ => {
                    self.through = false;
                    Did::default()
                }
            };
        }
        match key {
            Key::Up | Key::Down if !self.picks.is_empty() => {
                let n = self.picks.len();
                self.at = Some(match (self.at, key) {
                    (None, Key::Down) => 0,
                    (None, _) => n - 1,
                    (Some(i), Key::Down) => (i + 1) % n,
                    (Some(i), _) => (i + n - 1) % n,
                });
                held()
            }
            Key::Tab if !self.picks.is_empty() => self.pick(self.at.unwrap_or(0)),
            Key::Enter if self.at.is_some() => self.pick(self.at.unwrap_or(0)),
            // `;;` with nothing after it, or a sign (`for (;;)`), isn't a search
            Key::Enter | Key::Tab if self.held == SEARCH => Did {
                commit: self.let_go(),
                handled: false,
                ..Did::default()
            },
            Key::Char(c) if self.held == SEARCH && !in_word(c) => {
                let mut text = self.let_go().unwrap_or_default();
                text.push(c);
                Did {
                    commit: Some(text),
                    handled: true,
                    ..Did::default()
                }
            }
            Key::Char(';') if self.held == ";" => {
                self.held.push(';');
                self.look(index)
            }
            // a search still looking (or that found nothing) doesn't send the message being written
            Key::Enter | Key::Tab if self.searching() => held(),
            Key::Escape => {
                // as typed, and no more suggestions for this word
                self.through = !self.searching();
                Did {
                    commit: self.let_go(),
                    handled: true,
                    ..Did::default()
                }
            }
            Key::Backspace => {
                self.held.pop();
                self.look(index)
            }
            // an arrow was used to look through the list: a number picks from it
            Key::Char(c @ '1'..='9')
                if self.at.is_some()
                    && !self.searching()
                    && (c as usize - '1' as usize) < self.picks.len() =>
            {
                self.pick(c as usize - '1' as usize)
            }
            Key::Char(c) if self.searching() || in_word(c) || self.leads_on(c, index) => {
                self.held.push(c);
                self.look(index)
            }
            Key::Char(c) => {
                // the word ended: a snippet's shortcut becomes its text
                if let Some(p) = index.expand(&self.held).map(Pick::of) {
                    self.let_go();
                    let text = format!("{}{c}", p.text);
                    return Did {
                        commit: Some(text),
                        handled: true,
                        picked: Some(p),
                        search: None,
                    };
                }
                let mut text = self.let_go().unwrap_or_default();
                text.push(c);
                Did {
                    commit: Some(text),
                    handled: true,
                    ..Did::default()
                }
            }
            _ => Did {
                commit: self.let_go(),
                handled: false,
                ..Did::default()
            },
        }
    }

    fn first(&mut self, c: char, index: &Index) -> Did {
        let starts = c == ';' || in_word(c) || self.leads_on(c, index);
        if !starts {
            self.through = false;
            return Did::default();
        }
        if self.through {
            return Did::default();
        }
        self.held.push(c);
        self.look(index)
    }

    /// `c` after what's held is still the start of a shortcut or an entry ("@work", "Sana M", "C++").
    fn leads_on(&self, c: char, index: &Index) -> bool {
        if c.is_control() {
            return false;
        }
        let mut next = self.held.clone();
        next.push(c);
        let next = next.to_lowercase();
        if c == ' ' && index.expand(&self.held).is_some() {
            return false;
        }
        index.starts(&next)
    }

    /// Suggestions for what's held now, or let it go when there are none.
    fn look(&mut self, index: &Index) -> Did {
        self.at = None;
        if self.searching() {
            self.picks.clear();
            return Did {
                handled: true,
                search: Some(self.held[SEARCH.len()..].trim().to_string()),
                ..Did::default()
            };
        }
        self.picks = index
            .suggest(&self.held, SHOWN)
            .into_iter()
            // the word as it stands isn't worth suggesting
            .filter(|e| e.text != self.held)
            .map(Pick::of)
            .collect();
        if self.held.is_empty() || self.held == ";" || !self.picks.is_empty() {
            return Did {
                handled: true,
                ..Did::default()
            };
        }
        self.through = true;
        Did {
            commit: self.let_go(),
            handled: true,
            ..Did::default()
        }
    }

    fn let_go(&mut self) -> Option<String> {
        self.picks.clear();
        self.at = None;
        let t = std::mem::take(&mut self.held);
        (!t.is_empty()).then_some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::Kind;

    fn index() -> Index {
        let entry = |id: &str, kind, text: &str, shortcut: &str| Entry {
            shortcut: shortcut.into(),
            ..Entry::new(id, kind, text, 1)
        };
        Index::new(&[
            entry("w", Kind::Word, "Sana Mirza", ""),
            entry("p", Kind::Word, "Postgres", ""),
            entry("a", Kind::Snippet, "12 Example Street", ";addr"),
            entry("m", Kind::Snippet, "alex@example.com", "@me"),
        ])
    }

    /// What an app would show after these keys (`⌫ ⏎ ⇥ ⎋ ↓` as themselves).
    fn typed(keys: &str) -> String {
        let (i, mut t, mut app) = (index(), Typing::default(), String::new());
        for c in keys.chars() {
            let k = match c {
                '⌫' => Key::Backspace,
                '⏎' => Key::Enter,
                '⇥' => Key::Tab,
                '⎋' => Key::Escape,
                '↓' => Key::Down,
                c => Key::Char(c),
            };
            let d = t.key(k, &i);
            app.push_str(d.commit.as_deref().unwrap_or(""));
            if !d.handled {
                match c {
                    '⌫' => drop(app.pop()),
                    '⏎' => app.push('\n'),
                    '⇥' => app.push('\t'),
                    '⎋' | '↓' => {}
                    c => app.push(c),
                }
            }
        }
        app + &t.end().unwrap_or_default()
    }

    #[test]
    fn ordinary_typing_comes_out_as_typed() {
        for text in [
            "Hello, it's a plain sentence.",
            "for (;;) { x; }",
            "a;b; c ;d",
            "posting at 9:30 - sand, sanity",
            "یہ اردو ہے",
            "me@example.com @ @m",
            ";; ",
            "esac ;;\n",
        ] {
            assert_eq!(typed(text), text);
        }
        assert_eq!(typed(";;⏎x"), ";;\nx");
        assert_eq!(typed("sax⌫nd⏎x"), "sand\nx");
        assert_eq!(typed("po⌫⌫⌫b"), "b");
    }

    #[test]
    fn suggestions_are_picked_with_tab_arrows_and_numbers() {
        assert_eq!(typed("I use pos⇥."), "I use Postgres.");
        assert_eq!(typed("sana m⇥"), "Sana Mirza");
        assert_eq!(typed("pos↓⏎"), "Postgres");
        assert_eq!(typed("pos↓1"), "Postgres");
        // Enter alone never picks
        assert_eq!(typed("pos⏎"), "pos\n");
        assert_eq!(typed("pos⎋t⇥"), "post\t");
    }

    #[test]
    fn a_shortcut_becomes_its_text_when_the_word_ends() {
        assert_eq!(typed("to ;addr, please"), "to 12 Example Street, please");
        assert_eq!(typed("@me "), "alex@example.com ");
        assert_eq!(typed(";add ress"), ";add ress");
    }

    #[test]
    fn two_semicolons_search_and_late_answers_are_dropped() {
        let (i, mut t) = (index(), Typing::default());
        t.key(Key::Char(';'), &i);
        t.key(Key::Char(';'), &i);
        let mut last = Did::default();
        for c in "the lease".chars() {
            last = t.key(Key::Char(c), &i);
        }
        assert_eq!(last.search.as_deref(), Some("the lease"));
        let hit = |s: &str| Pick {
            text: s.into(),
            ..Pick::default()
        };
        assert!(!t.found("the", vec![hit("old")]));
        assert!(t.key(Key::Enter, &i).handled); // nothing yet: Enter waits
        assert!(t.found("the lease", vec![hit("The lease ends in May."), hit("b")]));
        assert_eq!(t.picks().1, Some(0));
        let d = t.key(Key::Enter, &i);
        assert_eq!(d.commit.as_deref(), Some("The lease ends in May."));
        assert!(t.held().is_empty());
    }
}
