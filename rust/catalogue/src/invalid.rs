//! Invalid source files (ADR-104): recordings whose own file is broken - it can't be decoded (a damaged or cut-short
//! file, a bad container, no codec parameters) or it holds 0 bytes. They are kept apart from real processing
//! failures: the catalogue's `results.kind` is [`KIND`] (`invalid`) for them, `failed` stays for a run that went
//! wrong on a good file. Neither is tried again by itself; both are listed by Failed files (Watch) with Check, Try
//! again, Archive and Delete. Only `failed` counts as a failure on the Dashboard and in a run's outcomes.
//!
//! `invalid` is a stored name (a one-way door): saved searches (`f.kind=invalid`), the triage filter and the
//! catalogue's rows carry it.
//!
//! The words are what ffmpeg, ffprobe and the pipeline's own readers say when a file's bytes can't be read as sound
//! (pytts/audio.py UNREADABLE and the pipeline's rescue), matched lowercased.

/// The stored kind: `results.kind` of a recording whose source file is broken.
pub const KIND: &str = "invalid";
/// How it reads in the app.
pub const LABEL: &str = "Invalid source file";
/// The status line's prefix the pipeline writes (the error keeps the tool's own words).
pub const STATUS_PREFIX: &str = "invalid source file: ";

/// The run's words that say the file itself can't be decoded.
pub const WORDS: [&str; 13] = [
    "invalid data found when processing input",
    "moov atom not found",
    "error opening input",
    "could not find codec parameters",
    "failed to read frame size",
    "does not contain any stream",
    "matches no streams",
    "no audio stream",
    "can't read it",
    "not a valid .whisper",
    ".whisper archive has no",
    "end of file",
    "header missing",
];

/// Words that put the blame on this computer, not the file (no permission, a disk error, an iCloud file still
/// downloading): such a failure stays `failed`, even beside a decode word ("Error opening input: Permission denied").
pub const NOT_WORDS: [&str; 5] = [
    "permission denied",
    "operation not permitted",
    "input/output error",
    "resource deadlock avoided",
    "no such file or directory",
];

/// Whether a run's message or trace says the source file is broken.
pub fn says_invalid(text: &str) -> bool {
    let t = text.to_lowercase();
    WORDS.iter().any(|w| t.contains(w)) && !NOT_WORDS.iter().any(|w| t.contains(w))
}

/// SQL true for a `results r` row (joined to `media m`) whose failure is the file's own: 0 bytes, or a decode word in
/// its status or error.
pub fn sql_cond() -> String {
    let said = "lower(COALESCE(r.status, '') || ' ' || COALESCE(r.error, ''))";
    let words = WORDS
        .iter()
        .map(|w| format!("instr({said}, '{}') > 0", w.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let not = NOT_WORDS
        .iter()
        .map(|w| format!("instr({said}, '{w}') = 0"))
        .collect::<Vec<_>>()
        .join(" AND ");
    format!("((m.size = 0 OR {words}) AND {not})")
}

/// The forward-only reclassification, run as the catalogue opens: failed rows whose failure is the file's own become
/// `invalid` (the status's `FAILED: ` becomes `invalid source file: `; the error is kept as it was). Idempotent: it
/// touches only `failed` rows, and a row it changed no longer is one. Nothing turns `invalid` back into `failed`
/// except a new run of that file.
pub fn reclassify_sql() -> String {
    format!(
        "UPDATE results SET kind = '{KIND}', status = CASE WHEN status LIKE 'FAILED: %' \
         THEN '{STATUS_PREFIX}' || substr(status, 9) ELSE status END \
         WHERE kind = 'failed' AND media_id IN (SELECT r.media_id FROM results r JOIN media m ON m.id = r.media_id \
         WHERE r.kind = 'failed' AND {})",
        sql_cond()
    )
}

/// Whether any row is waiting for [`reclassify_sql`] (read first, so an open with nothing to do writes nothing).
pub fn pending_sql() -> String {
    format!(
        "SELECT 1 FROM results r JOIN media m ON m.id = r.media_id WHERE r.kind = 'failed' AND {} LIMIT 1",
        sql_cond()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::store::{int, text};
    use fusion_config::{PyError, Result};

    #[test]
    fn decode_words_say_invalid_and_later_steps_dont() {
        assert!(says_invalid(
            "FAILED: ffmpeg: [mov,mp4 @ 0x1] moov atom not found"
        ));
        assert!(says_invalid(
            "FAILED: Invalid data found when processing input"
        ));
        assert!(says_invalid("can't read it: not audio (PNG image)"));
        assert!(!says_invalid("FAILED: whisper: out of memory"));
        assert!(!says_invalid("FAILED: translate: timed out"));
        assert!(!says_invalid(""));
        assert!(!says_invalid("Error opening input: Permission denied"));
    }

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn os(e: std::io::Error) -> PyError {
        PyError::new("OSError", e.to_string())
    }

    /// A copy of the fixture catalogue (never the fixture itself), in its own folder.
    fn fixture_copy(name: &str) -> Result<(Dir, String)> {
        let dir = std::env::temp_dir().join(format!(
            "fusion-invalid-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(os)?;
        let from =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixture/home/pytts.db");
        let to = dir.join("pytts.db");
        std::fs::copy(&from, &to).map_err(os)?;
        Ok((Dir(dir), to.to_string_lossy().into_owned()))
    }

    fn kinds(st: &Store) -> Result<Vec<(i64, String, String)>> {
        st.with(|db| {
            Ok(db
                .all(
                    "SELECT media_id, kind, COALESCE(status, '') FROM results WHERE media_id >= 900 ORDER BY media_id",
                    &[],
                )?
                .into_iter()
                .map(|r| {
                    (
                        crate::store::as_i64(&r.values[0]).unwrap_or(0),
                        r.values[1].to_str(),
                        r.values[2].to_str(),
                    )
                })
                .collect())
        })
    }

    #[test]
    fn opening_a_fixture_copy_reclassifies_broken_files_once_and_leaves_real_failures() -> Result<()>
    {
        let (_dir, path) = fixture_copy("migrate")?;
        // invented rows as an older build left them: three broken files, two real failures, one done
        let st = Store::new(&path)?.open()?;
        st.with(|db| {
            let rows: [(i64, i64, &str, &str, Option<&str>); 6] = [
                (
                    901,
                    2048,
                    "failed",
                    "FAILED: ffmpeg failed",
                    Some("ToolError: [mov,mp4 @ 0x7f] moov atom not found"),
                ),
                (
                    902,
                    4096,
                    "failed",
                    "FAILED: Invalid data found when processing input",
                    None,
                ),
                (903, 0, "failed", "FAILED: something odd", None),
                (
                    904,
                    4096,
                    "failed",
                    "FAILED: whisper: out of memory",
                    Some("RuntimeError: out of memory"),
                ),
                (
                    905,
                    4096,
                    "failed",
                    "FAILED: Error opening input: Permission denied",
                    None,
                ),
                (906, 4096, "ok", "transcribed (english)", None),
            ];
            for (id, size, kind, status, error) in rows {
                db.execute(
                    "INSERT INTO media(id, path, name, size) VALUES (?, ?, ?, ?)",
                    &[
                        int(id),
                        text(&format!("/rec/x{id}.m4a")),
                        text(&format!("x{id}.m4a")),
                        int(size),
                    ],
                )?;
                db.execute(
                    "INSERT INTO results(media_id, kind, status, error) VALUES (?, ?, ?, ?)",
                    &[
                        int(id),
                        text(kind),
                        text(status),
                        error.map_or(pycompat::Py::None, text),
                    ],
                )?;
            }
            db.commit()
        })?;
        drop(st);
        let st = Store::new(&path)?.open()?;
        let got = kinds(&st)?;
        let want = [
            (901, "invalid", "invalid source file: ffmpeg failed"),
            (
                902,
                "invalid",
                "invalid source file: Invalid data found when processing input",
            ),
            (903, "invalid", "invalid source file: something odd"),
            (904, "failed", "FAILED: whisper: out of memory"),
            (
                905,
                "failed",
                "FAILED: Error opening input: Permission denied",
            ),
            (906, "ok", "transcribed (english)"),
        ];
        assert_eq!(
            got,
            want.iter()
                .map(|(i, k, s)| (*i, k.to_string(), s.to_string()))
                .collect::<Vec<_>>()
        );
        // the fixture's own rows are untouched
        let none = st.with(|db| {
            Ok(db
                .first(
                    "SELECT 1 FROM results WHERE media_id < 900 AND kind = 'invalid'",
                    &[],
                )?
                .is_none())
        })?;
        assert!(none);
        // opening again changes nothing (idempotent), and nothing is pending
        drop(st);
        let st = Store::new(&path)?.open()?;
        assert_eq!(kinds(&st)?, got);
        assert!(st.with(|db| db.first(&pending_sql(), &[]))?.is_none());
        Ok(())
    }
}
