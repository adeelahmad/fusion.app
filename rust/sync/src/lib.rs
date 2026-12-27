//! Sync through a folder that something else keeps the same on several devices: iCloud Drive, or any other (ADR-143).
//!
//! The folder may be read by whoever runs it, arrives in pieces and in any order, and makes copies of a file two
//! devices wrote at once. So:
//!
//! - **A device writes only in its own folder.** Nothing is ever written by two.
//! - **Whole files only.** No database is in there. A part is written once, under a name made from what's in it, and
//!   never changed; `index.fsy` names the parts that count now and is written last. A reader that finds a part missing
//!   waits for it.
//! - **Everything is sealed** with a key made from the owner's passphrase ([`Key`]). Only `key.json` can be read
//!   without it: how the key is made, no secret.
//!
//! ```text
//! Fusion Sync/<device>/key.json        {"fusion_sync":1,"salt":"…","m":65536,"t":3,"p":1}
//! Fusion Sync/<device>/index.fsy       sealed: who this is and its parts (Index)
//! Fusion Sync/<device>/parts/<name>.fsy   sealed: one part (wire)
//! ```

mod folder;
mod seal;
pub mod wire;

#[cfg(feature = "kept")]
pub mod kept;

pub use folder::{Keys, Mine, Other, Outgoing, State, others, remove_device};
pub use seal::{Header, Key, MIN_PASSPHRASE};

/// The folder's name inside iCloud Drive.
pub const FOLDER: &str = "Fusion Sync";
/// The version of everything in it. A device that finds a newer one says so and leaves it alone.
pub const VERSION: u32 = 1;

pub type Result<T> = std::result::Result<T, String>;

/// 32 hex digits, new each time.
pub fn fresh_id() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| format!("This computer gave no random number: {e}"))?;
    Ok(hex(&b))
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn unhex(t: &str) -> Option<Vec<u8>> {
    if !t.len().is_multiple_of(2) || !t.is_ascii() {
        return None;
    }
    (0..t.len() / 2)
        .map(|i| u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).ok())
        .collect()
}
