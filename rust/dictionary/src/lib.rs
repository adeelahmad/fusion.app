//! Your own words and snippets (ADR-138), for the Mac's keyboard and Quick Search and the iPhone's keyboard.
//!
//! - [`Entry`]: a word (a name, a spelling, a term) or a snippet (a longer text a shortcut types for you).
//! - [`Index`]: the entries in memory, ranked as you type ([`Index::suggest`]) and by shortcut
//!   ([`Index::expand`]): one ranking everywhere.
//! - [`Store`]: `<home>/dictionary.json`. [`Store::changes`] and [`Store::push`] keep a copy elsewhere (a phone,
//!   offline for days) in step: the newest edit of an entry wins, and sending the same edits twice changes nothing.
//! - [`typing::Typing`]: what a keyboard does with each key.
//! - [`writing`]: the tones and prompt templates of the iPhone keyboard's pencil.
//!
//! ```
//! use fusion_dictionary::{Entry, Index, Kind};
//!
//! let mut addr = Entry::new("a1", Kind::Snippet, "12 Example Street, Springfield", 1);
//! addr.shortcut = ";addr".into();
//! let index = Index::new(&[addr, Entry::new("a2", Kind::Word, "Fusion", 1)]);
//! assert_eq!(index.suggest("fus", 5)[0].text, "Fusion");
//! assert_eq!(index.expand(";addr").map(|e| e.text.as_str()), Some("12 Example Street, Springfield"));
//! ```

mod entry;
mod index;
mod store;
pub mod typing;
pub mod writing;

pub use entry::{Entry, From, Kind, MAX_NOTE, MAX_SHORTCUT, MAX_TEXT, clean_id};
pub use index::Index;
pub use store::{Changes, Disk, FILE, Problem, Pushed, Store};
