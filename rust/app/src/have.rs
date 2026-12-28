//! Whether Fusion has a file that's on another device, for its phones: told by what's in it, not by its name.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::db;
use fusion_resources::{Ref, schema};
use pycompat::Py;

/// What the catalogue has of a file that's elsewhere (on the owner's phone), whatever it's called there: its reference
/// and its name. `key`: its content key, which the ones of this size are compared by.
pub fn known(st: &Store, key: &str, size: i64) -> Result<Option<(String, String)>> {
    // (more of one size than this aren't the owner's own files: empty ones, or a disk image's parts)
    const MOST: i64 = 200;
    if size <= 0 || key.is_empty() {
        return Ok(None);
    }
    let mut from = vec![(
        "SELECT id, path, COALESCE(title, name) AS name, content_key FROM media WHERE size = ? LIMIT ?",
        true,
    )];
    if schema::here(st)?.present() {
        from.push((
            "SELECT id, path, COALESCE(title, name) AS name, content_key FROM resources WHERE size = ? \
             AND media_id IS NULL AND parent_id IS NULL AND state = 'ok' LIMIT ?",
            false,
        ));
    }
    for (sql, media) in from {
        for row in db::all(st, sql, &[Py::Int(size.into()), Py::Int(MOST.into())])? {
            let text = |k: &str| match db::at(&row, k) {
                Py::Str(t) => t.clone(),
                _ => String::new(),
            };
            let mut has = text("content_key");
            if has.is_empty() {
                let at = text("path");
                has = fusion_nodes::replicate::content_key(std::path::Path::new(&at), None)
                    .unwrap_or_default();
            }
            if has == key {
                let id = db::i(db::at(&row, "id")).unwrap_or(0);
                let r = if media {
                    Ref::Media(id)
                } else {
                    Ref::Resource(id)
                };
                return Ok(Some((r.to_string(), text("name"))));
            }
        }
    }
    Ok(None)
}

/// The same for a file in a folder of days (`<day>/<name>`) that the library doesn't have yet: its name.
pub fn waiting(folder: &std::path::Path, key: &str, size: i64) -> Option<String> {
    let files = |at: &std::path::Path| {
        std::fs::read_dir(at)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .collect::<Vec<_>>()
    };
    let size = u64::try_from(size).ok().filter(|s| *s > 0)?;
    files(folder)
        .iter()
        .flat_map(|day| files(day))
        .filter(|f| std::fs::metadata(f).is_ok_and(|m| m.is_file() && m.len() == size))
        .find(|f| fusion_nodes::replicate::content_key(f, None).is_ok_and(|k| k == key))
        .and_then(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
}
