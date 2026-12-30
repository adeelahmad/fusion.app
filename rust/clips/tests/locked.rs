//! Clips that are files of their own, once the databases are locked (ADR-150). A program of its own: the key is the
//! whole process's.
use fusion_clips::{App, Clips, Kind, New, files};
use fusion_crypt::door;

fn new<'a>(kind: Kind, content: &'a [u8], mime: &'a str) -> New<'a> {
    New {
        kind,
        content,
        mime,
        app: App::default(),
    }
}

#[test]
fn files_are_locked_once_the_databases_are() -> Result<(), String> {
    let home = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-homes")
        .join(format!("locked-{}", std::process::id()));
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let mut c = Clips::open(&home)?;
    let png = b"\x89PNG SECRET-PICTURE ".repeat(500);
    let long = "SECRET-WORDS ".repeat(8_000);
    let picture = new(Kind::Picture, &png, "image/png");
    let whole = |c: &Clips, id: &str| c.content(id).map(|x| x.map(|(_, b)| b));
    let before = c.add(&picture, 1)?.id;
    assert!(files(&home).iter().all(|f| !door::is_ours(f)));

    door::use_key(&[7; 32], true);
    let id = c
        .add(&new(Kind::Text, long.as_bytes(), "text/plain"), 2)?
        .id;
    // the one from before is read as it is, and locked when it's copied again
    assert_eq!(whole(&c, &before)?.as_deref(), Some(&png[..]));
    c.add(&picture, 3)?;
    let all = files(&home);
    assert_eq!(all.len(), 2);
    for f in &all {
        let raw = std::fs::read(f).map_err(|e| e.to_string())?;
        assert!(door::is_ours(f) && !raw.windows(6).any(|w| w == b"SECRET"));
    }
    assert_eq!(whole(&c, &before)?.as_deref(), Some(&png[..]));
    assert_eq!(whole(&c, &id)?.as_deref(), Some(long.as_bytes()));
    drop(c);
    std::fs::remove_dir_all(&home).map_err(|e| e.to_string())
}
