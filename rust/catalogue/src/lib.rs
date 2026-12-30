//! pytts's catalogue in Rust: pytts/store.py (the SQLite file, its schema and the queries the app
//! makes of it), dbcare.py (checking and mending it), upkeep.py (work on the second connection) and
//! sqlconsole.py (read-only SQL for the System page).
//!
//! The original runs on Python's sqlite3 module (through aiosqlite), and its answers show that
//! module's rules: when transactions begin, which exception a failure is, how a row becomes a dict.
//! [`sql`] reproduces them over rusqlite; the rest follows the Python function by function. Values
//! are [`pycompat::Py`] (blobs are `Py::Bytes`), errors [`fusion_config::PyError`] (sqlite3's own as
//! `sqlite3.OperationalError` and so on). Times come from [`clock`], which a recording can fix.

#![forbid(unsafe_code)]

pub mod clock;
pub mod console;
pub mod dbcare;
pub mod extend;
pub mod invalid;
pub mod people;
pub mod pyre;
pub mod schema;
pub mod sql;
pub mod store;
pub mod upkeep;
pub mod vec;
mod voices;

pub use store::Store;
pub use voices::SpeakerWas;

/// The recordings that are music (pytts/audioclass.py MUSIC), for `m.id NOT IN {MUSIC}`: kept out of
/// everything but their own page.
pub const MUSIC: &str = "(SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) IN ('music', 'duplicate', 'trashed'))";
/// The class of a recording in the trash (ADR-194): left out as a hidden duplicate is, and of lists that show those.
pub const TRASHED: &str = "trashed";
/// The music alone (pytts/audioclass.py MUSIC_ONLY): how many there are.
pub const MUSIC_ONLY: &str =
    "(SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music')";
