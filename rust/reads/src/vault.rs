//! Reading files that are in the private vault (`fusion_stores::vault`, ADR-150): a file there is locked, so ffmpeg gets
//! an address that gives its contents instead, and what's made of one for the browser is locked too.

use std::path::Path;

use fusion_config::Result;
use fusion_crypt::{door, serve::Served};

/// What ffmpeg reads for this path or address: the same, or the address a locked file is served at.
pub fn served(src: &str) -> Result<Served> {
    let p = Path::new(src);
    if !door::is_ours(p) {
        return Ok(Served::plain(src));
    }
    Served::new(p).map_err(|e| fusion_config::path::os_error(&e, src))
}

/// Locks what was made (`part`, not in its place yet) from a file of the vault, or from any while Fusion's own files are
/// locked.
pub fn keep(from: &Served, part: &Path) -> Result<()> {
    if from.is_locked() {
        door::change(part, true).map(drop)
    } else {
        door::keep(part)
    }
    .map_err(|e| fusion_config::path::os_error(&e, &part.to_string_lossy()))
}

/// Work that needs the recording's own file, not its contents served, says so when it's in the vault.
pub fn refuse(path: &str) -> Result<()> {
    if door::is_ours(Path::new(path)) {
        return Err(crate::db::value_error(
            "this file is locked. If it is in the vault, take it out first and put it back after; if Fusion made it, save a copy from its page",
        ));
    }
    Ok(())
}
