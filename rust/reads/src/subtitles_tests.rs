//! Subtitles made elsewhere, on a copy of the HTTP fixture's catalogue. Everything written is invented.

use super::*;

struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ok<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("{}: {}", e.kind, e.message))
}

/// The fixture's catalogue with recording 1 in a folder of its own.
fn fixture() -> (Gone, Arc<Store>, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "subtitles-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
    std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
    let st = ok(Store::new(&dir.join("pytts.db").to_string_lossy()).and_then(Store::open));
    let talk = dir.join("The harbour.mp4");
    std::fs::write(&talk, b"not opened here").unwrap_or_else(|e| panic!("{e}"));
    ok(db::exec(
        &st,
        "UPDATE media SET path = ?, dir = ? WHERE id = 1",
        &[s(talk.to_string_lossy()), s(dir.to_string_lossy())],
    ));
    ok(db::commit(&st));
    (Gone(dir), Arc::new(st), talk)
}

fn said(st: &Store) -> Vec<(f64, String, String)> {
    ok(db::rows(
        st,
        "SELECT t0, COALESCE(speaker, ''), text FROM segments WHERE media_id = 1 ORDER BY idx",
        &[],
    ))
    .iter()
    .map(|r| (number(&r[0]).unwrap_or(-1.0), r[1].to_str(), r[2].to_str()))
    .collect()
}

fn line(t0: f64, t1: f64, speaker: Option<&str>, text: &str) -> Line {
    Line {
        t0,
        t1,
        speaker: speaker.map(str::to_string),
        text: text.into(),
    }
}

#[test]
fn both_kinds_are_read() {
    let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Low tide</i> is\r\nat nine.\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000\r\n{\\an8}If 2 < 3, go.\r\n\r\n3\r\n00:00:05,000 --> 00:00:06,000\r\n\r\n";
    assert_eq!(
        parse(srt),
        [
            line(1.0, 2.5, None, "Low tide is at nine."),
            line(3.0, 4.0, None, "If 2 < 3, go.")
        ]
    );
    let vtt = "WEBVTT - the harbour\n\nNOTE made by hand\n\nintro\n00:01.000 --> 00:02.000 align:start position:10%\n<v.loud Clara Holm>Bring <c.y>boots</c> &amp; rope.</v>\n\n1:00:03.250 --> 1:00:04.000\n<v Ben>Yes.\n\n1:00:04.000 --> 1:00:05.000\n<v Ben>Yes.\n";
    assert_eq!(
        parse(vtt),
        [
            line(1.0, 2.0, Some("Clara Holm"), "Bring boots & rope."),
            line(3603.25, 3605.0, Some("Ben"), "Yes.")
        ]
    );
    assert!(parse("Not a subtitle file.\n\nAt all --> no.\n").is_empty());
}

#[test]
fn a_name_before_the_words_counts_when_it_comes_back() {
    let cue = |n: u32, t: &str| format!("00:00:0{n},000 --> 00:00:0{n},900\n{t}\n\n");
    let all = [
        cue(1, "Clara: When is low tide?"),
        cue(2, "BEN FOO: At nine."),
        cue(3, "Clara: Then we leave at eight."),
        cue(4, "BEN FOO: Note: bring boots."),
        cue(5, "Remember: rope."),
    ]
    .concat();
    let got: Vec<(Option<String>, String)> = parse(&all)
        .into_iter()
        .map(|l| (l.speaker, l.text))
        .collect();
    let (clara, ben) = (Some("Clara".to_string()), Some("BEN FOO".to_string()));
    assert_eq!(
        got,
        [
            (clara.clone(), "When is low tide?".into()),
            (ben.clone(), "At nine.".into()),
            (clara, "Then we leave at eight.".into()),
            (ben, "Note: bring boots.".into()),
            (None, "Remember: rope.".into())
        ]
    );
}

#[test]
fn the_ones_beside_a_recording_are_found() {
    let (dir, _st, talk) = fixture();
    for n in [
        "The harbour.srt",
        "The harbour.en-GB.VTT",
        "The harbour.mp4.srt",
        "The harbour.mp4.transcription.srt",
        "The harbour at night.srt",
        "The harbour.txt",
    ] {
        std::fs::write(dir.0.join(n), "x").unwrap_or_else(|e| panic!("{e}"));
    }
    let names: Vec<String> = beside(&talk)
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    assert_eq!(
        names,
        [
            "The harbour.en-GB.VTT",
            "The harbour.mp4.srt",
            "The harbour.srt"
        ]
    );
    // saved by an old program: UTF-16, then a Windows code page
    let wide: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("Café".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    for raw in [wide, b"Caf\xe9".to_vec()] {
        let p = dir.0.join("The harbour.srt");
        std::fs::write(&p, raw).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(ok(read(&p)), "Café");
    }
}

#[test]
fn they_become_the_transcript_and_the_old_one_comes_back() {
    let (_d, st, _) = fixture();
    let was = said(&st);
    let (from, by) = was
        .iter()
        .find(|l| !l.1.is_empty())
        .map(|l| (l.0, l.1.clone()))
        .unwrap_or_else(|| panic!("the fixture has speakers"));
    let new = [
        line(from + 0.1, from + 0.4, None, "Low tide is at nine."),
        line(
            from + 0.5,
            from + 0.6,
            Some("Clara Holm"),
            "Then we leave at eight.",
        ),
    ];
    assert_eq!(ok(put(&st, 1, "The harbour.srt", &new, None)), 2);
    let now = said(&st);
    assert_eq!(now.len(), 2);
    assert_eq!(
        (now[0].1.as_str(), now[0].2.as_str()),
        (by.as_str(), "Low tide is at nine.")
    );
    assert_eq!(now[1].1, "Clara Holm");
    let kept = ok(db::one(
        &st,
        "SELECT transcript, kind FROM results WHERE media_id = 1",
        &[],
    ))
    .unwrap_or_default();
    assert_eq!(
        at(&kept, "transcript").to_str(),
        "Low tide is at nine.\nThen we leave at eight."
    );
    // both are in the history, and the one before goes back whole
    let labels: Vec<(i64, String)> = ok(db::rows(
        &st,
        "SELECT id, label FROM versions WHERE media_id = 1 ORDER BY id",
        &[],
    ))
    .iter()
    .map(|r| (db::i(&r[0]).unwrap_or_default(), r[1].to_str()))
    .collect();
    assert!(
        labels
            .iter()
            .any(|(_, l)| l == "Subtitles from The harbour.srt"),
        "{labels:?}"
    );
    ok(crate::versions::restore(&st, 1, labels[0].0));
    assert_eq!(said(&st), was);
}

#[test]
fn another_recordings_are_refused_and_nothing_changes() {
    let (_d, st, _) = fixture();
    let was = said(&st);
    let late = [
        line(1.0, 2.0, None, "Here."),
        line(900.0, 901.0, None, "Too late."),
    ];
    let e = put(&st, 1, "other.srt", &late, Some(60.0))
        .err()
        .map(|e| e.message);
    assert!(e.is_some_and(|e| e.contains("aren't this recording's")));
    assert!(put(&st, 1, "empty.srt", &[], Some(60.0)).is_err());
    assert_eq!(said(&st), was);
}

/// Many old files are in Windows' Western code page: its curly quotes and dashes are what's said, not control marks.
#[test]
fn an_old_windows_file_reads_right() {
    let dir = std::env::temp_dir().join(format!("fusion-old-srt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("old.srt");
    std::fs::write(
        &p,
        b"1\r\n00:00:01,000 --> 00:00:02,000\r\nDon\x92t wait \x96 \x93go\x94, caf\xe9 \x80 5\r\n",
    )
    .unwrap();
    let said = parse(&read(&p).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(said[0].text, "Don’t wait – “go”, café € 5");
}
