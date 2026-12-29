//! What a file is by its first bytes, when its name doesn't say.

use crate::model::ending_inside;

#[test]
fn a_file_is_known_by_what_is_inside() {
    let zip = |names: &[&str]| {
        let mut b = Vec::new();
        for n in names {
            b.extend_from_slice(b"PK\x03\x04\x14\0\0\0\x08\0");
            b.extend_from_slice(n.as_bytes());
            b.extend_from_slice(&[0; 300]);
        }
        b
    };
    let docx = zip(&["[Content_Types].xml", "_rels/.rels", "word/document.xml"]);
    let xlsx = zip(&["[Content_Types].xml", "xl/workbook.xml"]);
    let epub = zip(&["mimetypeapplication/epub+zip"]);
    let plain = zip(&["holiday/beach.jpg"]);
    let mut tar = vec![b'a'; 257];
    tar.extend_from_slice(b"ustar\0");
    let cases: [(&[u8], Option<&str>); 24] = [
        (b"%PDF-1.7\n%\xe2\xe3", Some("pdf")),
        (b"\xff\xd8\xff\xe0\0\x10JFIF", Some("jpg")),
        (b"\x89PNG\r\n\x1a\n\0\0", Some("png")),
        (b"\0\0\0\x18ftypheic\0\0\0\0", Some("heic")),
        (b"\0\0\0\x18ftypM4A \0\0\0\0", Some("m4a")),
        (b"\0\0\0\x18ftypqt  \0\0\0\0", Some("mov")),
        (b"\0\0\0\x18ftypisom\0\0\0\0", Some("mp4")),
        (b"RIFF\x24\0\0\0WAVEfmt ", Some("wav")),
        (b"RIFF\x24\0\0\0WEBPVP8 ", Some("webp")),
        (b"ID3\x04\0\0", Some("mp3")),
        (b"\x1a\x45\xdf\xa3\x9f\x42\x82\x84webm", Some("webm")),
        (&docx, Some("docx")),
        (&xlsx, Some("xlsx")),
        (&epub, Some("epub")),
        (&plain, Some("zip")),
        (&tar, Some("tar")),
        (b"\n <!DOCTYPE html><html lang=en>", Some("html")),
        (
            b"Received: by mail\r\nFrom: Wren <wren@example.com>\r\nSubject: Boats\r\nDate: today\r\n\r\nHi",
            Some("eml"),
        ),
        (
            b"From wren@example.com Mon\nFrom: Wren\nSubject: Boats\n\nHi",
            Some("mbox"),
        ),
        ("Dear all,\nthe caf\u{e9} is shut.".as_bytes(), Some("txt")),
        // a letter cut in two at the end
        (b"the caf\xc3", Some("txt")),
        // not sure: left as it is
        (b"{\"a\": 1}", None),
        (b"\x7fELF\x02\x01\x01\0\0", None),
        (b"", None),
    ];
    for (head, want) in cases {
        assert_eq!(
            ending_inside(head),
            want,
            "{:?}",
            String::from_utf8_lossy(&head[..head.len().min(24)])
        );
    }
}
