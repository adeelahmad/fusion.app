//! Write an archive copy with an invented record: `xmp_copy <src> <dst>` (prints what it did). For checks against
//! other readers (exiftool, ffmpeg); never run on the owner's files.

use fusion_xmp::{Person, Place, Record, iso_utc, write_copy};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(src), Some(dst)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: xmp_copy <src> <dst>");
        std::process::exit(2);
    };
    let rec = Record {
        resource_id: Some(45),
        resource_uid: Some("0123456789abcdef".into()),
        kind: "video".into(),
        original_path: src.clone(),
        original_name: src.rsplit('/').next().unwrap_or(src).to_string(),
        archived_at: iso_utc(1_765_700_000.0),
        tool: "Fusion (example)".into(),
        tags: vec!["holiday".into()],
        people: vec![Person {
            id: 3,
            name: "Sara Khan".into(),
            how: "voice".into(),
        }],
        homes: vec![Place {
            id: 7,
            name: "Travel".into(),
            kind: "area".into(),
        }],
        ..Record::default()
    };
    let w = write_copy(src.as_ref(), dst.as_ref(), &rec)?;
    if let Some(side) = &w.sidecar {
        std::fs::write(format!("{dst}.xmp"), side)?;
    }
    println!(
        "{:?} sha256={} why={:?}",
        w.format.map(|f| f.name()),
        w.sha256,
        w.why
    );
    Ok(())
}
