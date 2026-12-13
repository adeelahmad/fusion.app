//! Plain text and CSV in any encoding: a byte-order mark if there is one, else UTF-8 if it is valid, else
//! chardetng's guess (Latin-1, Windows-1256, Shift JIS...), decoded with encoding_rs.

use serde_json::json;

use crate::read::{Doc, Format, Meta, Part, tidy};

/// The text and the name of the encoding it was in.
pub fn decode(bytes: &[u8]) -> (String, &'static str) {
    if let Some((enc, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _) = enc.decode_without_bom_handling(&bytes[bom..]);
        return (text.into_owned(), enc.name());
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), "UTF-8");
    }
    let mut det = chardetng::EncodingDetector::new();
    det.feed(bytes, true);
    let enc = det.guess(None, true);
    let (text, _, _) = enc.decode(bytes);
    (text.into_owned(), enc.name())
}

/// A text file: one part (split later by `doc.split`); CSV kept as it is.
pub fn read(bytes: &[u8], format: Format) -> Doc {
    let (text, enc) = decode(bytes);
    let mut meta = Meta::default();
    meta.extra.insert("encoding".into(), json!(enc));
    let text = if format == Format::Csv {
        text.replace("\r\n", "\n")
    } else {
        tidy(&text)
    };
    let lines = text.lines().count();
    meta.extra.insert("lines".into(), json!(lines));
    Doc {
        format,
        meta,
        parts: vec![Part {
            n: 1,
            title: None,
            level: 0,
            text,
        }],
    }
}
