//! Copies in the default store (copies.py): where a recording can be played from when its file
//! isn't here.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_config::settings::Settings;

use crate::db;
use crate::py::{int, s};

/// `where(store, media_id, cfg)`: a copy to play from (the default store's first, then any other).
pub fn where_(st: &Arc<Store>, media_id: i64, cfg: &Settings) -> Result<Option<String>> {
    // (an inbox recording moved to the store to make room says where it went)
    let row = db::one(st, "SELECT path FROM media WHERE id = ?", &[int(media_id)])?;
    if let Some(uri) = row
        .and_then(|r| crate::budget::remote_of(std::path::Path::new(&db::at(&r, "path").to_str())))
    {
        return Ok(Some(uri));
    }
    let store = pycompat::strip(&crate::py::str_or_empty(cfg.get("archive_store"))).to_string();
    let row = db::one(
        st,
        "SELECT path FROM copies WHERE media_id = ? AND path IS NOT NULL AND error IS NULL \
         ORDER BY store = ? DESC, at DESC LIMIT 1",
        &[int(media_id), s(store)],
    )?;
    Ok(row.map(|r| db::at(&r, "path").to_str()))
}
