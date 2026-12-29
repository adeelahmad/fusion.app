//! What stands in place of the keys: the pencil's menu, what the AI wrote with the text (ADR-174), and the Fusion
//! button's fixes, words and clips. The iOS side draws [`Keyboard::panel`], calls [`Keyboard::pick`] with what was
//! tapped and [`Keyboard::written`] when Fusion answers.
//!
//! Nothing the AI wrote goes into the text by itself: it's shown, and goes in when it's tapped.

use fusion_dictionary::Index;
use fusion_dictionary::typing::Pick;
use fusion_dictionary::writing::{Group, MAX_NAME, MAX_TEXT, Shown};
use unicode_segmentation::UnicodeSegmentation;

use super::{Do, Expanded, Keyboard, Page, Row, Shift, deletes, is_mark, row_of_clip};
use crate::client::Clip;
use crate::dictate::{Heard, Said, heard};

/// What's in the text field around the cursor, as far as the system shows it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Field<'a> {
    pub before: &'a str,
    pub selected: &'a str,
}

/// What Fusion is asked to write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Order {
    /// Given back with the answer: one for an earlier order is dropped.
    pub turn: u64,
    /// A template's id, or "" with the person's own words in `ask`.
    pub id: String,
    pub ask: String,
    /// What it's called while it's being done.
    pub name: String,
    pub text: String,
}

/// A misspelled word before the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub wrong: String,
    pub right: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    /// The Fusion button's fixes, words and clips.
    Help,
    /// The pencil's menu.
    Menu,
    /// The keys write what the person wants.
    Say(String),
    Working(Order),
    Done {
        order: Order,
        text: String,
        by: String,
        /// Said under it: it couldn't go in, or was kept.
        note: String,
    },
    Failed(Order, String),
    /// The app listens: the wish's id (0: not asked yet).
    Hear(i64, Heard),
}

/// What a tap in a panel does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Template(String),
    /// Say what you want, with the keys.
    Say,
    /// Put what was written in place of the text.
    Use,
    /// Put it after the text.
    After,
    Again,
    Menu,
    /// Keep the words asked for as a template.
    Keep,
    Close,
    Fix(Fix),
    FixAll(Vec<Fix>),
    /// Put this at the cursor.
    Put(Row),
    Search,
    /// Have the app listen.
    Listen,
    /// Everything is said: put it in.
    Enough,
}

/// Something to tap in a panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub label: String,
    pub act: Act,
    /// What a tap on the pencil does, or the button to press next.
    pub main: bool,
}

/// What to draw in place of the keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Panel {
    pub title: String,
    /// Read, not tapped: what was written, or why it wasn't.
    pub text: String,
    /// Under it, small.
    pub note: String,
    pub busy: bool,
    /// Tiles under a heading ("": none).
    pub groups: Vec<(String, Vec<Tile>)>,
    /// Along the bottom.
    pub buttons: Vec<Tile>,
}

fn tile(label: &str, act: Act) -> Tile {
    Tile {
        label: label.into(),
        act,
        main: false,
    }
}

fn main(label: &str, act: Act) -> Tile {
    Tile {
        main: true,
        ..tile(label, act)
    }
}

/// The words put in place of the end of the text, with no more taken away than changed.
fn swap(old: &str, new: &str) -> Vec<Do> {
    let same: usize = old
        .graphemes(true)
        .zip(new.graphemes(true))
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum();
    let (gone, put) = (&old[same..], &new[same..]);
    let mut out = Vec::new();
    if !gone.is_empty() {
        out.push(Do::Delete(deletes(gone)));
    }
    if !put.is_empty() {
        out.push(Do::Insert(put.into()));
    }
    out
}

/// The end of a text that's too long for the model, from the start of a word.
fn end_of(text: &str) -> &str {
    let n = text.chars().count();
    if n <= MAX_TEXT {
        return text;
    }
    let cut = text.char_indices().nth(n - MAX_TEXT).map_or(0, |(i, _)| i);
    let rest = &text[cut..];
    rest.find(char::is_whitespace).map_or(rest, |i| &rest[i..])
}

/// A line's worth of a longer text.
fn brief(s: &str, most: usize) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let cut: String = line.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}

fn part_of_word(c: char) -> bool {
    c.is_alphanumeric() || is_mark(c) || matches!(c, '\'' | '’')
}

/// The finished words before the cursor, with where each starts; the one being typed isn't finished.
fn words(before: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut at = None;
    for (i, c) in before.char_indices() {
        match (part_of_word(c), at) {
            (true, None) => at = Some(i),
            (false, Some(a)) => {
                out.push((a, &before[a..i]));
                at = None;
            }
            _ => {}
        }
    }
    out
}

/// The misspelled words before the cursor. `spell`: the platform's own dictionary (offline): None for a word it knows,
/// else its guesses, best first. Names, the owner's words, codes and links are left alone, and so is a text that isn't
/// in the dictionary's language at all.
pub fn fixes(
    before: &str,
    index: &Index,
    spell: &mut dyn FnMut(&str) -> Option<Vec<String>>,
) -> Vec<Fix> {
    let mut out: Vec<Fix> = Vec::new();
    let (mut read, mut wrong) = (0, 0);
    for (at, w) in words(before) {
        let bare = w.trim_matches(['\'', '’']);
        let around = &before[..at];
        // part of a link, an address, a tag or a file's name
        let inside = around.ends_with(['@', '#', '/', '.', '_', '-', ';'])
            || before[at + w.len()..].starts_with(['@', '/', '_', '-'])
            || (before[at + w.len()..].starts_with('.')
                && before[at + w.len() + 1..].starts_with(char::is_alphanumeric));
        let mut letters = bare.chars();
        let first = letters.next().unwrap_or(' ');
        let starts = super::sentence_starts(around);
        if inside
            || bare.chars().count() < 2
            || bare.chars().any(char::is_numeric)
            || letters.any(char::is_uppercase)
            || (first.is_uppercase() && !starts)
        {
            continue;
        }
        read += 1;
        let Some(guesses) = spell(bare) else { continue };
        let known = index.suggest(bare, 3).iter().any(|e| {
            e.text
                .to_lowercase()
                .split(' ')
                .any(|t| t == bare.to_lowercase())
        });
        if known {
            continue;
        }
        wrong += 1;
        if let Some(right) = best(bare, guesses)
            && !out.iter().any(|f| f.wrong == bare)
        {
            out.push(Fix {
                wrong: bare.into(),
                right,
            });
        }
    }
    if read >= 4 && wrong * 5 > read * 2 {
        return Vec::new();
    }
    // the latest first
    out.reverse();
    out
}

/// The guess to put in: two letters that changed places, the commonest slip, over the one iOS gives first ("raedy" is
/// "ready", not "reedy").
fn best(wrong: &str, guesses: Vec<String>) -> Option<String> {
    let mut all: Vec<_> = guesses.into_iter().filter(|g| g != wrong).collect();
    let at = all.iter().position(|g| swapped(wrong, g)).unwrap_or(0);
    (at < all.len()).then(|| all.swap_remove(at))
}

/// The same letters, with two beside each other the other way round.
fn swapped(a: &str, b: &str) -> bool {
    let of = |w: &str| w.to_lowercase().chars().collect::<Vec<_>>();
    let (mut a, b) = (of(a), of(b));
    let Some(n) = a.iter().zip(&b).position(|(x, y)| x != y) else {
        return false;
    };
    if n + 1 >= a.len() {
        return false;
    }
    a.swap(n, n + 1);
    a == b
}

/// The text with each of these put right.
fn put_right(before: &str, fixes: &[Fix]) -> String {
    let mut out = String::new();
    let mut done = 0;
    for (at, w) in words(before) {
        let bare = w.trim_matches(['\'', '’']);
        let Some(f) = fixes.iter().find(|f| f.wrong == bare) else {
            continue;
        };
        let at = at + w.find(bare).unwrap_or(0);
        out.push_str(&before[done..at]);
        out.push_str(&f.right);
        done = at + bare.len();
    }
    out.push_str(&before[done..]);
    out
}

impl Keyboard {
    /// The Fusion button's panel is open.
    pub fn helping(&self) -> bool {
        self.stage == Some(Stage::Help)
    }

    /// Something stands in place of the keys (or the keys write what the pencil should do).
    pub fn writing(&self) -> bool {
        self.stage.is_some()
    }

    /// What the person is asking for so far; None: the keys type into the text.
    pub fn saying(&self) -> Option<&str> {
        match &self.stage {
            Some(Stage::Say(s)) => Some(s),
            _ => None,
        }
    }

    /// The Fusion button.
    pub fn help(&mut self) {
        let open = self.stage == Some(Stage::Help);
        self.close();
        if !open {
            self.stage = Some(Stage::Help);
        }
    }

    pub(super) fn close(&mut self) {
        self.stage = None;
        self.search = None;
        self.page = Page::Letters;
        self.shift = Shift::Off;
        self.last = None;
    }

    /// The keyboard came up again, maybe in another text: what belongs to the old one goes.
    pub fn reopened(&mut self, field: Field<'_>) {
        let stays = match &self.stage {
            Some(Stage::Working(o) | Stage::Done { order: o, .. }) => {
                !o.text.is_empty()
                    && (field.before.trim_end().ends_with(&o.text)
                        || field.selected.trim() == o.text)
            }
            // (it comes back from the app that listened, often as another field)
            Some(Stage::Hear(..)) => true,
            _ => false,
        };
        if !stays {
            self.close();
        }
    }

    /// The pencil: with something open, back to the keys. A tap does what `all.tap` says at once; `held`, or with nothing to work on, it lists what it can do.
    pub fn pencil(&mut self, held: bool, field: Field<'_>, all: &Shown) -> Vec<Do> {
        let open = self.stage.is_some();
        self.close();
        if open && !held {
            return Vec::new();
        }
        self.expanded = None;
        if held || text_of(field).is_empty() {
            self.stage = Some(Stage::Menu);
            return Vec::new();
        }
        self.start(&all.tap, "", field, all)
    }

    fn start(&mut self, id: &str, ask: &str, field: Field<'_>, all: &Shown) -> Vec<Do> {
        self.turn += 1;
        let name = all
            .get(id)
            .map_or_else(|| brief(ask, 60), |t| t.name.clone());
        let order = Order {
            turn: self.turn,
            id: id.into(),
            ask: ask.into(),
            name,
            text: text_of(field).into(),
        };
        self.send(order)
    }

    fn send(&mut self, order: Order) -> Vec<Do> {
        self.stage = Some(Stage::Working(order.clone()));
        vec![Do::Write(order)]
    }

    /// The order that's being written now; 0: none, so what's still running can stop.
    pub fn waits_for(&self) -> u64 {
        match &self.stage {
            Some(Stage::Working(o)) => o.turn,
            _ => 0,
        }
    }

    /// Fusion's answer to the order of this `turn`: the text and which model wrote it. False: it isn't wanted now.
    pub fn written(&mut self, turn: u64, answer: Result<(String, String), String>) -> bool {
        let order = match &self.stage {
            Some(Stage::Working(o)) if o.turn == turn => o.clone(),
            _ => return false,
        };
        self.stage = Some(match answer {
            Ok((text, by)) => Stage::Done {
                order,
                text,
                by,
                note: String::new(),
            },
            Err(why) => Stage::Failed(order, why),
        });
        true
    }

    /// The microphone.
    pub fn listen(&mut self) -> Vec<Do> {
        self.close();
        self.expanded = None;
        self.stage = Some(Stage::Hear(0, Heard::Opening { slow: false }));
        vec![Do::Listen]
    }

    /// The app was asked to listen, now or before this keyboard was made afresh.
    pub fn listening(&mut self, id: i64) {
        self.close();
        self.stage = Some(Stage::Hear(id, Heard::Opening { slow: false }));
    }

    pub fn unheard(&mut self, why: &str) {
        self.stage = Some(Stage::Hear(0, Heard::Nothing(why.into())));
    }

    /// The wish whose words are waited for; 0: none.
    pub fn hearing(&self) -> i64 {
        match &self.stage {
            Some(Stage::Hear(_, Heard::Nothing(_))) => 0,
            Some(Stage::Hear(id, _)) => *id,
            _ => 0,
        }
    }

    /// Several times a second while [`Keyboard::hearing`]: what the app heard. All of it goes in at the cursor.
    pub fn heard(&mut self, said: Option<&Said>, before: &str, now: i64) -> Vec<Do> {
        let Some(Stage::Hear(id, was)) = &mut self.stage else {
            return Vec::new();
        };
        match (heard(*id, said, now), &was) {
            (Heard::All(words), _) => {
                self.close();
                let apart = before.is_empty()
                    || before.ends_with(char::is_whitespace)
                    || before.ends_with(['(', '[', '“', '"', '‘']);
                let put = if apart { words } else { format!(" {words}") };
                self.remember("", &put);
                return vec![Do::Insert(put)];
            }
            // (it's enough already: the app hasn't read that yet)
            (Heard::So(so), Heard::Finishing(_)) => *was = Heard::Finishing(so),
            (now, _) => *was = now,
        }
        Vec::new()
    }

    /// What to draw in place of the keys. None: the keys. `fixes`, `clips`: for the Fusion button's panel.
    pub fn panel(
        &self,
        field: Field<'_>,
        all: &Shown,
        fixes: &[Fix],
        index: &Index,
        clips: &[Clip],
    ) -> Option<Panel> {
        Some(match self.stage.as_ref()? {
            Stage::Say(_) => return None,
            Stage::Help => help_panel(field, fixes, index, clips),
            Stage::Menu => menu_panel(field, all),
            Stage::Working(o) => Panel {
                title: format!("{}…", o.name),
                busy: true,
                buttons: vec![tile("Stop", Act::Close)],
                ..Panel::default()
            },
            Stage::Done {
                order,
                text,
                by,
                note,
            } => {
                let same = *text == order.text;
                let own = order.id.is_empty();
                let mut buttons = vec![tile("Close", Act::Close), tile("Try again", Act::Again)];
                if own && note != KEPT {
                    buttons.push(tile("Keep prompt", Act::Keep));
                } else if !own {
                    buttons.push(tile("Tones", Act::Menu));
                }
                if own && !order.text.is_empty() {
                    buttons.push(tile("Add after", Act::After));
                }
                if !same {
                    buttons.push(main("Use it", Act::Use));
                }
                let by = if by.is_empty() {
                    String::new()
                } else {
                    format!("Written by {by}")
                };
                Panel {
                    title: order.name.clone(),
                    text: text.clone(),
                    note: match (note.is_empty(), same) {
                        (false, _) => note.clone(),
                        (_, true) => "Nothing to change.".into(),
                        _ => by,
                    },
                    buttons,
                    ..Panel::default()
                }
            }
            Stage::Hear(_, h) => hear_panel(h),
            Stage::Failed(o, why) => Panel {
                title: o.name.clone(),
                text: why.clone(),
                buttons: vec![
                    tile("Close", Act::Close),
                    tile("Tones", Act::Menu),
                    main("Try again", Act::Again),
                ],
                ..Panel::default()
            },
        })
    }

    /// Something in the panel was tapped.
    pub fn pick(&mut self, act: &Act, field: Field<'_>, all: &Shown) -> Vec<Do> {
        self.last = None;
        match act {
            Act::Close => self.close(),
            Act::Menu => self.stage = Some(Stage::Menu),
            Act::Say => {
                self.stage = Some(Stage::Say(String::new()));
                self.page = Page::Letters;
                self.shift = Shift::Once;
            }
            Act::Template(id) => return self.start(id, "", field, all),
            Act::Again => {
                if let Some(Stage::Done { order, .. } | Stage::Failed(order, _)) = &self.stage {
                    let (id, ask) = (order.id.clone(), order.ask.clone());
                    return self.start(&id, &ask, field, all);
                }
            }
            Act::Keep => {
                if let Some(Stage::Done { order, note, .. }) = &mut self.stage {
                    *note = KEPT.into();
                    return vec![Do::Keep {
                        name: brief(&order.ask, MAX_NAME),
                        ask: order.ask.clone(),
                    }];
                }
            }
            Act::Use | Act::After => return self.put(*act == Act::After, field),
            Act::Fix(f) => return self.right(std::slice::from_ref(f), field),
            Act::FixAll(f) => return self.right(f, field),
            Act::Put(row) => {
                self.close();
                return self.choose(row);
            }
            Act::Listen => return self.listen(),
            Act::Enough => {
                if let Some(Stage::Hear(id, h)) = &mut self.stage
                    && let Heard::So(so) = h
                {
                    *h = Heard::Finishing(so.clone());
                    return vec![Do::Enough(*id)];
                }
            }
            Act::Search => {
                self.close();
                self.search = Some(super::Search::default());
            }
        }
        Vec::new()
    }

    /// Say what became of [`Do::Keep`] when it didn't work.
    pub fn not_kept(&mut self, why: &str) {
        if let Some(Stage::Done { note, .. }) = &mut self.stage {
            *note = why.into();
        }
    }

    /// Put misspelled words right; the panel stays for the next.
    fn right(&mut self, fixes: &[Fix], field: Field<'_>) -> Vec<Do> {
        let new = put_right(field.before, fixes);
        if new == field.before {
            return Vec::new();
        }
        self.remember(field.before, &new);
        swap(field.before, &new)
    }

    /// Delete, pressed next, puts `old` back.
    fn remember(&mut self, old: &str, new: &str) {
        let same: usize = old
            .graphemes(true)
            .zip(new.graphemes(true))
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len())
            .sum();
        self.expanded = (new.len() > same).then(|| Expanded {
            typed: old[same..].into(),
            put: new[same..].into(),
        });
    }

    fn put(&mut self, after: bool, field: Field<'_>) -> Vec<Do> {
        let Some(Stage::Done {
            order, text, note, ..
        }) = &mut self.stage
        else {
            return Vec::new();
        };
        let (old, new) = (order.text.clone(), text.clone());
        let selected = field.selected.trim();
        let tail = field.before.trim_end();
        let (does, was, now) = if !selected.is_empty() && selected == old {
            // (what's inserted takes a selection's place, so its own spaces go back in)
            let at = field.selected.find(selected).unwrap_or(0);
            let (lead, trail) = (
                &field.selected[..at],
                &field.selected[at + selected.len()..],
            );
            let now = if after {
                format!("{}\n\n{new}", field.selected)
            } else {
                format!("{lead}{new}{trail}")
            };
            (
                vec![Do::Insert(now.clone())],
                field.selected.to_string(),
                now,
            )
        } else if !field.selected.is_empty() {
            *note = MOVED.into();
            return Vec::new();
        } else if old.is_empty() {
            (vec![Do::Insert(new.clone())], String::new(), new)
        } else if tail.ends_with(&old) {
            let from = tail.len() - old.len();
            let was = &field.before[from..];
            let now = if after {
                format!("{old}\n\n{new}")
            } else {
                format!("{new}{}", &was[old.len()..])
            };
            (swap(was, &now), was.to_string(), now)
        } else {
            *note = MOVED.into();
            return Vec::new();
        };
        self.close();
        self.remember(&was, &now);
        does
    }

    /// A key while the person says what they want.
    pub(super) fn say_key(&mut self, key: super::Key, field: Field<'_>, all: &Shown) -> Vec<Do> {
        use super::Key;
        let Some(Stage::Say(s)) = &mut self.stage else {
            return Vec::new();
        };
        match key {
            Key::Char(c) => s.push(c),
            Key::Space if !s.is_empty() && !s.ends_with(' ') => s.push(' '),
            Key::Delete => while s.pop().is_some_and(is_mark) {},
            Key::Return => {
                let ask = s.trim().to_string();
                if ask.is_empty() {
                    self.stage = Some(Stage::Menu);
                    return Vec::new();
                }
                self.page = Page::Letters;
                return self.start("", &ask, field, all);
            }
            _ => {}
        }
        if key == Key::Space {
            self.page = Page::Letters;
        }
        if self.shift == Shift::Once {
            self.shift = Shift::Off;
        }
        Vec::new()
    }
}

const KEPT: &str = "Kept as a template of yours.";
const MOVED: &str = "Your text has changed since. Tap Try again.";

/// What the pencil works on: the selection, else what's before the cursor.
fn text_of(field: Field<'_>) -> &str {
    let t = if field.selected.trim().is_empty() {
        field.before
    } else {
        field.selected
    };
    end_of(t).trim()
}

fn menu_panel(field: Field<'_>, all: &Shown) -> Panel {
    let say = || tile("Say what you want…", Act::Say);
    let text = text_of(field);
    if text.is_empty() {
        return Panel {
            title: "Write with AI".into(),
            text: "Type something first to change its tone, or say what to write.".into(),
            buttons: vec![
                tile("Close", Act::Close),
                main("Say what to write…", Act::Say),
            ],
            ..Panel::default()
        };
    }
    let mut groups = vec![(String::new(), vec![say()])];
    for g in Group::ALL {
        let of: Vec<Tile> = all
            .items
            .iter()
            .filter(|t| t.group == g && (!t.hidden || t.id == all.tap))
            .map(|t| Tile {
                label: t.name.clone(),
                act: Act::Template(t.id.clone()),
                main: t.id == all.tap,
            })
            .collect();
        if !of.is_empty() {
            groups.push((g.title().into(), of));
        }
    }
    Panel {
        title: format!("“{}”", brief(text, 40)),
        groups,
        ..Panel::default()
    }
}

fn hear_panel(h: &Heard) -> Panel {
    let cancel = || tile("Cancel", Act::Close);
    match h {
        Heard::Opening { slow } => Panel {
            title: "Opening Fusion…".into(),
            text: if *slow {
                "Open the Fusion app yourself. It listens as soon as it's open.".into()
            } else {
                "Fusion listens, because iOS gives keyboards no microphone. Then come back here."
                    .into()
            },
            busy: !slow,
            buttons: vec![cancel()],
            ..Panel::default()
        },
        Heard::So(so) => Panel {
            title: "Listening…".into(),
            text: if so.is_empty() {
                "Say what you want to write.".into()
            } else {
                latest(so)
            },
            buttons: vec![cancel(), main("Done", Act::Enough)],
            ..Panel::default()
        },
        // (All is put in, not shown)
        Heard::Finishing(so) | Heard::All(so) => Panel {
            title: "Working out the last words…".into(),
            text: latest(so),
            busy: so.is_empty(),
            buttons: vec![cancel()],
            ..Panel::default()
        },
        Heard::Nothing(why) => Panel {
            title: "Dictation".into(),
            text: why.clone(),
            buttons: vec![tile("Close", Act::Close), main("Try again", Act::Listen)],
            ..Panel::default()
        },
    }
}

/// The last words of what's being said: what fits.
fn latest(s: &str) -> String {
    const MOST: usize = 180;
    let n = s.chars().count();
    if n <= MOST {
        return s.into();
    }
    let cut = s.char_indices().nth(n - MOST).map_or(0, |(i, _)| i);
    let rest = &s[cut..];
    let rest = rest.find(char::is_whitespace).map_or(rest, |i| &rest[i..]);
    format!("…{}", rest.trim_start())
}

const WORDS: usize = 8;
const CLIPS: usize = 6;

fn help_panel(field: Field<'_>, fixes: &[Fix], index: &Index, clips: &[Clip]) -> Panel {
    let mut groups = Vec::new();
    let mut spelling: Vec<Tile> = fixes
        .iter()
        .map(|f| tile(&format!("{} → {}", f.wrong, f.right), Act::Fix(f.clone())))
        .collect();
    if fixes.len() > 1 {
        spelling.insert(0, main("Fix all", Act::FixAll(fixes.to_vec())));
    }
    if !text_of(field).is_empty() {
        spelling.push(tile(
            "Check grammar with AI",
            Act::Template(fusion_dictionary::writing::DEFAULT.into()),
        ));
    }
    if !spelling.is_empty() {
        groups.push(("Spelling and grammar".to_string(), spelling));
    }
    let words: Vec<Tile> = index
        .most_used(WORDS)
        .into_iter()
        .map(|e| {
            let row = Row {
                pick: Pick::of(e),
                cut: false,
            };
            tile(&brief(&e.text, 32), Act::Put(row))
        })
        .collect();
    if !words.is_empty() {
        groups.push(("Your words".into(), words));
    }
    let copied: Vec<Tile> = clips
        .iter()
        .filter(|c| !c.text.trim().is_empty())
        .take(CLIPS)
        .map(|c| tile(&brief(&c.text, 32), Act::Put(row_of_clip(c))))
        .collect();
    if !copied.is_empty() {
        groups.push(("Copied".into(), copied));
    }
    groups.push((
        "Your archive".into(),
        vec![tile("Search your archive", Act::Search)],
    ));
    let title = match fixes.len() {
        0 => "Fusion".into(),
        1 => "1 word to fix".into(),
        n => format!("{n} words to fix"),
    };
    Panel {
        title,
        groups,
        ..Panel::default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::Key;
    use super::*;
    use fusion_dictionary::writing::Writing;
    use fusion_dictionary::{Entry, Kind};

    fn at(before: &str) -> Field<'_> {
        Field {
            before,
            selected: "",
        }
    }

    fn all() -> Shown {
        Writing::default().shown()
    }

    /// The text after these.
    fn after(before: &str, does: &[Do]) -> String {
        let mut t = before.to_string();
        for d in does {
            match d {
                Do::Delete(n) => {
                    let keep = t.graphemes(true).count() - n;
                    t = t.graphemes(true).take(keep).collect();
                }
                Do::Insert(s) => t.push_str(s),
                _ => {}
            }
        }
        t
    }

    fn order(does: &[Do]) -> Order {
        match does {
            [Do::Write(o)] => o.clone(),
            d => panic!("{d:?}"),
        }
    }

    #[test]
    fn a_tap_writes_with_the_default_and_nothing_goes_in_by_itself() {
        let mut k = Keyboard::default();
        let text = "Hi Sana,\nim comming tomorow 👨‍👩‍👧 ";
        let o = order(&k.pencil(false, at(text), &all()));
        assert_eq!((o.id.as_str(), o.name.as_str()), ("fix", "Correct it"));
        assert_eq!(o.text, text.trim());
        assert!(!k.written(o.turn + 1, Ok(("x".into(), String::new()))));
        let new = "Hi Sana,\nI'm coming tomorrow 👨‍👩‍👧";
        assert!(k.written(o.turn, Ok((new.into(), "Qwen".into()))));
        let p = k
            .panel(at(text), &all(), &[], &Index::default(), &[])
            .unwrap();
        assert_eq!((p.text.as_str(), p.note.as_str()), (new, "Written by Qwen"));
        assert!(p.buttons.iter().any(|b| b.act == Act::Use && b.main));
        let does = k.pick(&Act::Use, at(text), &all());
        assert_eq!(after(text, &does), format!("{new} "));
        assert!(
            matches!(&does[0], Do::Delete(n) if *n < 28),
            "only what changed: {does:?}"
        );
        assert!(!k.writing());
        let now = format!("{new} ");
        let back = k.press(Key::Delete, at(&now), &Index::default(), &all(), 5000);
        assert_eq!(after(&now, &back), text, "Delete puts it back");
    }

    #[test]
    fn held_it_lists_and_so_it_does_with_nothing_typed() {
        let mut k = Keyboard::default();
        let mut w = Writing::default();
        w.keep("m1", "For Mum", "In Roman Punjabi, warm").unwrap();
        w.show("formal", false);
        w.use_for_tap("m1");
        let all = w.shown();
        assert!(k.pencil(true, at("ok then"), &all).is_empty());
        let p = k
            .panel(at("ok then"), &all, &[], &Index::default(), &[])
            .unwrap();
        assert_eq!(p.groups[1].0, "Yours");
        assert!(p.groups[1].1[0].main, "what a tap does is marked");
        let acts: Vec<&Act> = p.groups.iter().flat_map(|g| &g.1).map(|t| &t.act).collect();
        assert!(!acts.contains(&&Act::Template("formal".into())));
        assert!(acts.contains(&&Act::Template("friendly".into())));
        let o = order(&k.pick(&Act::Template("friendly".into()), at("ok then"), &all));
        assert_eq!(o.id, "friendly");
        assert!(
            k.pencil(false, at("ok then"), &all).is_empty() && !k.writing(),
            "stops it"
        );
        assert!(k.pencil(false, at(" "), &all).is_empty() && k.writing());
        let p = k.panel(at(" "), &all, &[], &Index::default(), &[]).unwrap();
        assert!(p.groups.is_empty() && p.buttons.iter().any(|b| b.act == Act::Say));
        assert_eq!(
            order(
                &k.pencil(true, at("ok"), &all)
                    .is_empty()
                    .then(|| k.pick(&Act::Template("m1".into()), at("ok"), &all))
                    .unwrap()
            )
            .name,
            "For Mum"
        );
    }

    #[test]
    fn your_own_words_replace_follow_or_start_a_text() {
        let mut k = Keyboard::default();
        let say = |k: &mut Keyboard, text: &str| {
            k.pick(&Act::Say, at(text), &all());
            let mut out = Vec::new();
            for c in "Rhyme it".chars() {
                let key = if c == ' ' { Key::Space } else { Key::Char(c) };
                assert!(
                    k.press(key, at(text), &Index::default(), &all(), 1)
                        .is_empty()
                );
            }
            assert_eq!(k.saying(), Some("Rhyme it"));
            out.extend(k.press(Key::Return, at(text), &Index::default(), &all(), 1));
            order(&out)
        };
        let o = say(&mut k, "Roses");
        assert_eq!(
            (o.ask.as_str(), o.text.as_str(), o.id.as_str()),
            ("Rhyme it", "Roses", "")
        );
        k.written(o.turn, Ok(("Noses".into(), String::new())));
        let kept = k.pick(&Act::Keep, at("Roses"), &all());
        assert!(matches!(&kept[..], [Do::Keep { name, ask }] if name == ask));
        let does = k.pick(&Act::After, at("Roses"), &all());
        assert_eq!(after("Roses", &does), "Roses\n\nNoses");
        let o = say(&mut k, "");
        k.written(o.turn, Ok(("A poem".into(), String::new())));
        assert_eq!(
            k.pick(&Act::Use, at(""), &all()),
            [Do::Insert("A poem".into())]
        );
    }

    #[test]
    fn a_changed_text_isnt_written_over() {
        let mut k = Keyboard::default();
        let o = order(&k.pencil(false, at("teh cat"), &all()));
        k.written(o.turn, Ok(("the cat".into(), String::new())));
        assert!(k.pick(&Act::Use, at("another text"), &all()).is_empty());
        let p = k
            .panel(at(""), &all(), &[], &Index::default(), &[])
            .unwrap();
        assert_eq!(p.note, MOVED);
        k.reopened(at("teh cat"));
        assert!(k.writing(), "still about this text");
        k.reopened(at("else"));
        assert!(!k.writing());
        let field = Field {
            before: "I saw ",
            selected: " teh cat ",
        };
        let o = order(&k.pencil(false, field, &all()));
        assert_eq!(o.text, "teh cat");
        k.written(o.turn, Err("No answer".into()));
        let p = k.panel(field, &all(), &[], &Index::default(), &[]).unwrap();
        assert_eq!(p.text, "No answer");
        let o = order(&k.pick(&Act::Again, field, &all()));
        k.written(o.turn, Ok(("the cat".into(), String::new())));
        assert_eq!(
            k.pick(&Act::Use, field, &all()),
            [Do::Insert(" the cat ".into())]
        );
        let long = "word ".repeat(3000);
        assert!(
            text_of(at(&long)).chars().count() <= MAX_TEXT
                && text_of(at(&long)).starts_with("word")
        );
    }

    #[test]
    fn what_was_dictated_goes_in_once_its_all_there() {
        let mut k = Keyboard::default();
        assert_eq!(k.listen(), [Do::Listen]);
        assert_eq!(k.hearing(), 0, "not asked yet");
        k.listening(1000);
        let show = |k: &Keyboard| {
            k.panel(at("Hi"), &all(), &[], &Index::default(), &[])
                .unwrap()
        };
        assert!(k.heard(None, "Hi", 2000).is_empty() && show(&k).busy);
        k.heard(None, "Hi", 6000);
        assert!(show(&k).text.contains("yourself"));
        let mut s = Said {
            id: 1000,
            text: "Kal milte".into(),
            now: "hain".into(),
            at: 7000,
            ..Said::default()
        };
        k.heard(Some(&s), "Hi", 7100);
        assert_eq!(show(&k).text, "Kal milte hain");
        k.reopened(at("another field"));
        assert_eq!(k.pick(&Act::Enough, at("Hi"), &all()), [Do::Enough(1000)]);
        assert!(k.pick(&Act::Enough, at("Hi"), &all()).is_empty(), "once");
        k.heard(Some(&s), "Hi", 7200);
        assert!(show(&k).title.starts_with("Working"));
        (s.text, s.now) = ("Kal milte hain.".into(), String::new());
        s.how = crate::dictate::How::Done;
        let does = k.heard(Some(&s), "Hi", 7300);
        assert_eq!(after("Hi", &does), "Hi Kal milte hain.");
        assert!(!k.writing() && k.hearing() == 0);
        let back = k.press(
            Key::Delete,
            at("Hi Kal milte hain."),
            &Index::default(),
            &all(),
            8000,
        );
        assert_eq!(after("Hi Kal milte hain.", &back), "Hi");
        // the app was closed: what's there goes in; nothing there is said
        k.listening(1000);
        s.how = crate::dictate::How::Listening;
        assert_eq!(k.heard(Some(&s), "", 60_000), [Do::Insert(s.text.clone())]);
        k.listening(1000);
        s.text.clear();
        assert!(k.heard(Some(&s), "", 60_000).is_empty());
        assert!(show(&k).text.contains("no words") && k.hearing() == 0);
        assert_eq!(k.pick(&Act::Listen, at(""), &all()), [Do::Listen]);
        k.listening(5);
        k.pencil(false, at("Hi"), &all());
        assert_eq!(k.hearing(), 0, "the cross ends it");
    }

    #[test]
    fn letters_that_changed_places_are_put_back() {
        let of = |w: &str, g: &[&str]| best(w, g.iter().map(|g| (*g).to_string()).collect());
        assert_eq!(of("raedy", &["reedy", "ready"]).as_deref(), Some("ready"));
        assert_eq!(of("Raedy", &["Reedy", "Ready"]).as_deref(), Some("Ready"));
        assert_eq!(
            of("recieve", &["relieve", "receive"]).as_deref(),
            Some("receive")
        );
        assert_eq!(of("helo", &["hello", "help"]).as_deref(), Some("hello"));
        assert_eq!(of("alot", &["alot", "a lot"]).as_deref(), Some("a lot"));
        assert_eq!(of("ab", &[]), None);
        assert_eq!(of("xqz", &["xqz"]), None);
    }

    #[test]
    fn misspelled_words_are_put_right_and_names_left_alone() {
        let index = Index::new(&[Entry::new("a", Kind::Word, "chuffed", 1)]);
        let mut spell = |w: &str| match w {
            "teh" => Some(vec!["the".to_string()]),
            "recieve" => Some(vec!["receive".to_string()]),
            "Sanaa" | "chuffed" | "kubectl" | "tum" | "kya" | "kar" | "rahe" => {
                Some(vec!["Sauna".to_string()])
            }
            "xqz" => Some(vec![]),
            _ => None,
        };
        let text = "I will recieve teh box from Sanaa, chuffed! See teh/x a.kubectl NATO xqz tehh";
        let f = fixes(text, &index, &mut spell);
        let wrong: Vec<&str> = f.iter().map(|f| f.wrong.as_str()).collect();
        assert_eq!(wrong, ["teh", "recieve"]);
        let mut k = Keyboard::default();
        k.help();
        let p = k.panel(at(text), &all(), &f, &index, &[]).unwrap();
        assert_eq!(p.title, "2 words to fix");
        assert_eq!(p.groups[0].1[1].label, "teh → the");
        let does = k.pick(
            &p.groups[0].1[0].act,
            at("Recieve? No, recieve teh box "),
            &all(),
        );
        assert_eq!(
            after("Recieve? No, recieve teh box ", &does),
            "Recieve? No, receive the box "
        );
        assert!(k.writing(), "the panel stays for the next");
        assert!(
            fixes("tum kya kar rahe ho ", &index, &mut spell).is_empty(),
            "another language"
        );
        k.help();
        assert!(!k.writing());
    }
}
