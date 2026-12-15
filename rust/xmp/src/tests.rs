//! Each format written, read back, written again (Fusion's part replaced, the file's own XMP kept), on invented
//! files built here.

use std::path::{Path, PathBuf};

use crate::*;

fn dir(name: &str) -> PathBuf {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target"));
    let d = base.join(format!("fusion-xmp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("test dir");
    d
}

fn rec() -> Record {
    Record {
        resource_id: Some(45),
        resource_uid: Some("0123456789abcdef".into()),
        media_id: Some(12),
        kind: "image".into(),
        origin: Some("found".into()),
        parent_uid: None,
        original_path: "/Users/someone/Pictures/beach & sun.jpg".into(),
        original_name: "beach & sun.jpg".into(),
        original_size: None,
        original_sha256: None,
        content_key: Some("k123".into()),
        title: Some("Beach <day>".into()),
        dated: Some(iso_utc(1_700_000_000.0)),
        archived_at: iso_utc(1_765_700_000.0),
        tool: "Fusion 2.20.0".into(),
        tags: vec!["holiday".into(), "family".into()],
        people: vec![Person {
            id: 3,
            name: "Sara Khan".into(),
            how: "face".into(),
        }],
        homes: vec![Place {
            id: 7,
            name: "Travel".into(),
            kind: "area".into(),
        }],
        collections: vec![Place {
            id: 2,
            name: "Best of 2026".into(),
            kind: String::new(),
        }],
    }
}

fn write(d: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = d.join(name);
    std::fs::write(&p, bytes).expect("write");
    p
}

/// The Fusion values a copy carries, and that the original wasn't touched.
fn check(src: &Path, out: &Path, w: &Written, before: &[u8]) -> Vec<String> {
    assert_eq!(
        std::fs::read(src).expect("src"),
        before,
        "the original changed"
    );
    let (sha, size) = sha256_of(src).expect("sha");
    assert_eq!(w.sha256, sha);
    assert_eq!(w.size, size);
    let packets = read_back(out).expect("read back");
    let fusion: Vec<&String> = packets.iter().filter(|p| p.contains(NS)).collect();
    assert_eq!(
        fusion.len(),
        1,
        "one live packet with Fusion's part: {packets:?}"
    );
    let p = fusion[0];
    assert_eq!(value(p, "resourceId").as_deref(), Some("45"));
    assert_eq!(value(p, "resourceUid").as_deref(), Some("0123456789abcdef"));
    assert_eq!(value(p, "originalSha256"), Some(sha));
    assert_eq!(value(p, "originalName").as_deref(), Some("beach & sun.jpg"));
    assert!(p.contains("<fusion:name>Sara Khan</fusion:name>"));
    assert!(p.contains("<fusion:name>Travel</fusion:name>"));
    assert!(p.contains("<rdf:li>holiday</rdf:li>"));
    assert_eq!(p.matches("<!--fusion:begin-->").count(), 1);
    packets
}

fn jpeg(with_xmp: Option<&str>) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8];
    // APP0 JFIF
    v.extend_from_slice(&[0xFF, 0xE0, 0, 16]);
    v.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    if let Some(x) = with_xmp {
        let mut d = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        d.extend_from_slice(x.as_bytes());
        v.extend_from_slice(&[0xFF, 0xE1]);
        v.extend_from_slice(&((d.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(&d);
    }
    // a quantisation table and the scan
    v.extend_from_slice(&[0xFF, 0xDB, 0, 4, 0, 1]);
    v.extend_from_slice(&[
        0xFF, 0xDA, 0, 4, 1, 2, 0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, 0xD9,
    ]);
    v
}

const OWN: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
xmp:Rating=\"4\"><dc:subject><rdf:Bag><rdf:li>mine</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>";

#[test]
fn jpeg_new_and_again() {
    let d = dir("jpeg");
    let bytes = jpeg(None);
    let src = write(&d, "a.jpg", &bytes);
    let out = d.join("a.copy.jpg");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, Some(Format::Jpeg));
    let p = check(&src, &out, &w, &bytes);
    assert!(
        p[0].contains("<dc:subject>"),
        "standard tags added when the file has none"
    );
    let copy = std::fs::read(&out).expect("copy");
    assert!(copy.ends_with(&[
        0xFF, 0xDA, 0, 4, 1, 2, 0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, 0xD9
    ]));
    assert_eq!(&copy[2..4], &[0xFF, 0xE0], "JFIF stays first");
    // the copy archived again: Fusion's part replaced, not doubled
    let out2 = d.join("b.jpg");
    let mut r2 = rec();
    r2.tags = vec!["changed".into()];
    let w2 = write_copy(&out, &out2, &r2).expect("again");
    let packets = read_back(&out2).expect("read");
    assert_eq!(packets.len(), 1);
    assert!(packets[0].contains("<rdf:li>changed</rdf:li>"));
    assert!(!packets[0].contains("<rdf:li>holiday</rdf:li>"));
    assert_eq!(w2.format, Some(Format::Jpeg));
}

#[test]
fn jpeg_keeps_its_own_xmp() {
    let d = dir("jpeg-own");
    let bytes = jpeg(Some(OWN));
    let src = write(&d, "a.jpg", &bytes);
    let out = d.join("c.jpg");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    let p = check(&src, &out, &w, &bytes);
    assert!(
        p[0].contains("xmp:Rating=\"4\""),
        "the file's own values stay"
    );
    assert!(p[0].contains("<rdf:li>mine</rdf:li>"));
    // dc:subject only once: the file's own
    assert_eq!(p[0].matches("<dc:subject>").count(), 1);
    assert!(p[0].contains("<fusion:tags>"));
}

fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(data);
    v.extend_from_slice(&crate::png::crc32(&[kind, data]).to_be_bytes());
    v
}

fn png(with_xmp: Option<&str>) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]));
    v.extend(chunk(b"IDAT", &[0x78, 0x9C, 0x63, 0, 0, 0, 1, 0, 1]));
    if let Some(x) = with_xmp {
        let mut d = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        d.extend_from_slice(x.as_bytes());
        v.extend(chunk(b"iTXt", &d));
    }
    v.extend(chunk(b"IEND", &[]));
    v
}

#[test]
fn png_before_the_image_data() {
    let d = dir("png");
    let bytes = png(Some(OWN));
    let src = write(&d, "a.png", &bytes);
    let out = d.join("b.png");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, Some(Format::Png));
    let p = check(&src, &out, &w, &bytes);
    assert!(p[0].contains("xmp:Rating=\"4\""));
    let copy = std::fs::read(&out).expect("copy");
    let itxt = crate::packet::find(&copy, b"iTXt").expect("itxt");
    let idat = crate::packet::find(&copy, b"IDAT").expect("idat");
    assert!(itxt < idat);
    assert_eq!(copy.windows(4).filter(|w| *w == b"iTXt").count(), 1);
    // every chunk's CRC is right
    let mut at = 8;
    while at < copy.len() {
        let n = u32::from_be_bytes([copy[at], copy[at + 1], copy[at + 2], copy[at + 3]]) as usize;
        let crc = u32::from_be_bytes(copy[at + 8 + n..at + 12 + n].try_into().expect("crc"));
        assert_eq!(crc, crate::png::crc32(&[&copy[at + 4..at + 8 + n]]));
        at += 12 + n;
    }
}

fn mp4(with_xmp: Option<&str>) -> Vec<u8> {
    let mut v = Vec::new();
    let mut boxed = |kind: &[u8], body: &[u8]| {
        v.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
    };
    boxed(b"ftyp", b"isom\0\0\x02\0isomiso2mp41");
    boxed(b"mdat", &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
    boxed(b"moov", &[0; 24]);
    if let Some(x) = with_xmp {
        let mut b = crate::bmff::XMP_UUID.to_vec();
        b.extend_from_slice(x.as_bytes());
        boxed(b"uuid", &b);
    }
    v
}

#[test]
fn mp4_appended_and_old_box_freed() {
    let d = dir("mp4");
    let bytes = mp4(Some(OWN));
    let src = write(&d, "a.mp4", &bytes);
    let out = d.join("b.mp4");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, Some(Format::Mp4));
    let copy = std::fs::read(&out).expect("copy");
    // the original's boxes are where they were (offsets into mdat unchanged)
    assert_eq!(
        &copy[..bytes.len() - OWN.len() - 24],
        &bytes[..bytes.len() - OWN.len() - 24]
    );
    let packets = read_back(&out).expect("read");
    assert_eq!(
        packets.len(),
        2,
        "the old one kept as free space, the new one live"
    );
    assert_eq!(packets[0], OWN);
    let live = &packets[1];
    assert!(live.contains("xmp:Rating=\"4\""));
    assert_eq!(value(live, "originalSha256"), Some(w.sha256.clone()));
    // boxes still add up, one live XMP box
    let mut at = 0;
    let mut uuids = 0;
    while at < copy.len() {
        let n = u32::from_be_bytes(copy[at..at + 4].try_into().expect("n")) as usize;
        if &copy[at + 4..at + 8] == b"uuid" {
            uuids += 1;
        }
        at += n;
    }
    assert_eq!(at, copy.len());
    assert_eq!(uuids, 1);
}

#[test]
fn mp4_box_to_end_of_file_gets_a_sidecar() {
    let d = dir("mp4-zero");
    let mut bytes = mp4(None);
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes.extend_from_slice(b"mdat");
    bytes.extend_from_slice(&[9; 20]);
    let src = write(&d, "a.mov", &bytes);
    let out = d.join("b.mov");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, None);
    assert_eq!(std::fs::read(&out).expect("copy"), bytes, "a plain copy");
    let side = w.sidecar.expect("sidecar");
    assert_eq!(value(&side, "originalSha256"), Some(w.sha256));
    assert!(w.why.is_some());
}

fn wav(with_xmp: Option<&str>) -> Vec<u8> {
    let mut body = b"WAVE".to_vec();
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&16u32.to_le_bytes());
    body.extend_from_slice(&[1, 0, 1, 0, 0x80, 0x3E, 0, 0, 0, 0x7D, 0, 0, 2, 0, 16, 0]);
    body.extend_from_slice(b"data");
    body.extend_from_slice(&5u32.to_le_bytes());
    body.extend_from_slice(&[1, 2, 3, 4, 5, 0]); // odd: padded
    if let Some(x) = with_xmp {
        body.extend_from_slice(b"_PMX");
        body.extend_from_slice(&(x.len() as u32).to_le_bytes());
        body.extend_from_slice(x.as_bytes());
        if x.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut v = b"RIFF".to_vec();
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend(body);
    v
}

#[test]
fn wav_chunk_appended_and_size_set() {
    let d = dir("wav");
    let bytes = wav(Some(OWN));
    let src = write(&d, "a.wav", &bytes);
    let out = d.join("b.wav");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, Some(Format::Wav));
    let copy = std::fs::read(&out).expect("copy");
    assert_eq!(
        u32::from_le_bytes(copy[4..8].try_into().expect("n")) as usize,
        copy.len() - 8
    );
    assert_eq!(copy.windows(4).filter(|w| *w == b"_PMX").count(), 1);
    assert_eq!(copy.windows(4).filter(|w| *w == b"JUNK").count(), 1);
    let packets = read_back(&out).expect("read");
    assert!(packets[1].contains("xmp:Rating=\"4\""));
    assert_eq!(value(&packets[1], "originalSha256"), Some(w.sha256.clone()));
    assert_eq!(std::fs::read(&src).expect("src"), bytes);
}

#[test]
fn wav_cut_off_gets_a_sidecar() {
    let d = dir("wav-cut");
    let mut bytes = wav(None);
    bytes.truncate(bytes.len() - 3); // the data chunk says 5 bytes, fewer are there
    let src = write(&d, "a.wav", &bytes);
    let out = d.join("b.wav");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, None);
    assert_eq!(std::fs::read(&out).expect("copy"), bytes);
}

fn mp3(tag: Option<u8>, with_xmp: Option<&str>) -> Vec<u8> {
    let mut v = Vec::new();
    if let Some(version) = tag {
        let mut frames = Vec::new();
        let mut frame = |id: &[u8], data: &[u8]| {
            frames.extend_from_slice(id);
            let n = data.len();
            if version == 4 {
                frames.extend_from_slice(&[0, 0, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]);
            } else {
                frames.extend_from_slice(&(n as u32).to_be_bytes());
            }
            frames.extend_from_slice(&[0, 0]);
            frames.extend_from_slice(data);
        };
        frame(b"TIT2", b"\x03A song");
        if let Some(x) = with_xmp {
            let mut d = b"XMP\0".to_vec();
            d.extend_from_slice(x.as_bytes());
            frame(b"PRIV", &d);
        }
        frames.extend_from_slice(&[0; 16]); // padding
        let n = frames.len();
        v.extend_from_slice(b"ID3");
        v.extend_from_slice(&[version, 0, 0]);
        v.extend_from_slice(&[0, 0, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]);
        v.extend(frames);
    }
    v.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64, 1, 2, 3, 4]);
    v
}

#[test]
fn mp3_tags() {
    for (tag, own) in [
        (None, None),
        (Some(3), None),
        (Some(4), Some(OWN)),
        (Some(3), Some(OWN)),
    ] {
        let d = dir(&format!("mp3-{tag:?}-{}", own.is_some()));
        let bytes = mp3(tag, own);
        let src = write(&d, "a.mp3", &bytes);
        let out = d.join("b.mp3");
        let w = write_copy(&src, &out, &rec()).expect("copy");
        assert_eq!(w.format, Some(Format::Mp3), "{tag:?}");
        let p = check(&src, &out, &w, &bytes);
        assert_eq!(p.len(), 1);
        if own.is_some() {
            assert!(p[0].contains("xmp:Rating=\"4\""));
        }
        let copy = std::fs::read(&out).expect("copy");
        assert!(
            copy.ends_with(&[0xFF, 0xFB, 0x90, 0x64, 1, 2, 3, 4]),
            "the audio follows the tag"
        );
        if tag.is_some() {
            assert!(
                crate::packet::find(&copy, b"A song").is_some(),
                "other frames kept"
            );
        }
        // the tag's size matches what's there
        let n = ((copy[6] as usize) << 21)
            | ((copy[7] as usize) << 14)
            | ((copy[8] as usize) << 7)
            | copy[9] as usize;
        assert_eq!(&copy[10 + n..], &[0xFF, 0xFB, 0x90, 0x64, 1, 2, 3, 4]);
        assert!(copy[..10 + n].ends_with(&[0u8; 64]), "padding ends the tag");
    }
}

fn pdf() -> Vec<u8> {
    use lopdf::dictionary;
    let mut doc = lopdf::Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let content = lopdf::Stream::new(dictionary! {}, b"BT ET".to_vec());
    let content_id = doc.add_object(content);
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        lopdf::Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        }),
    );
    let mut meta = lopdf::Stream::new(
        dictionary! {"Type" => "Metadata", "Subtype" => "XML"},
        OWN.as_bytes().to_vec(),
    );
    meta.allows_compression = false;
    let meta_id = doc.add_object(meta);
    let catalog_id = doc
        .add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id, "Metadata" => meta_id});
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("pdf");
    out
}

#[test]
fn pdf_incremental_update() {
    let d = dir("pdf");
    let bytes = pdf();
    let src = write(&d, "a.pdf", &bytes);
    let out = d.join("b.pdf");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, Some(Format::Pdf), "{:?}", w.why);
    let copy = std::fs::read(&out).expect("copy");
    assert!(
        copy.starts_with(&bytes),
        "the original revision comes first, unchanged"
    );
    let doc = lopdf::Document::load_mem(&copy).expect("still a PDF");
    let root = doc
        .trailer
        .get(b"Root")
        .and_then(lopdf::Object::as_reference)
        .expect("root");
    let cat = doc.get_dictionary(root).expect("catalog");
    let mid = cat
        .get(b"Metadata")
        .and_then(lopdf::Object::as_reference)
        .expect("metadata");
    let s = doc
        .get_object(mid)
        .and_then(lopdf::Object::as_stream)
        .expect("stream");
    let text = String::from_utf8(s.content.clone()).expect("utf8");
    assert!(text.contains("xmp:Rating=\"4\""));
    assert_eq!(value(&text, "originalSha256"), Some(w.sha256.clone()));
    assert_eq!(doc.get_pages().len(), 1);
    // archived again
    let out2 = d.join("c.pdf");
    let w2 = write_copy(&out, &out2, &rec()).expect("again");
    assert_eq!(w2.format, Some(Format::Pdf));
}

#[test]
fn unknown_format_gets_a_sidecar() {
    let d = dir("other");
    let bytes = b"just some text\n".to_vec();
    let src = write(&d, "a.txt", &bytes);
    let out = d.join("b.txt");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, None);
    assert_eq!(std::fs::read(&out).expect("copy"), bytes);
    assert!(
        w.sidecar
            .expect("sidecar")
            .contains("<fusion:resourceId>45</fusion:resourceId>")
    );
}

#[test]
fn heic_gets_a_sidecar() {
    assert_eq!(format_of(b"\0\0\0\x18ftypheic\0\0\0\0", "heic"), None);
    assert_eq!(
        format_of(b"\0\0\0\x18ftypM4A \0\0\0\0", "m4a"),
        Some(Format::Mp4)
    );
    assert_eq!(
        format_of(b"\0\0\0\x08wide\0\0\0\0", "mov"),
        Some(Format::Mp4)
    );
}

#[test]
fn packet_escapes_and_merges() {
    let p = packet(&rec());
    assert!(p.contains(
        "<fusion:originalPath>/Users/someone/Pictures/beach &amp; sun.jpg</fusion:originalPath>"
    ));
    assert!(p.contains("Beach &lt;day&gt;"));
    assert!(p.starts_with("<?xpacket begin="));
    assert!(p.ends_with("<?xpacket end=\"w\"?>"));
    // a packet Fusion can't add to
    assert_eq!(merge(Some("<foo/>"), &rec()), None);
    assert_eq!(iso_utc(0.0), "1970-01-01T00:00:00Z");
    assert_eq!(iso_utc(1_765_711_472.0), "2025-12-14T11:24:32Z");
}

#[test]
fn quicktime_udta_xmp_freed_in_place() {
    let d = dir("mov-udta");
    let atom = |kind: &[u8], body: &[u8]| {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    };
    let udta = atom(b"udta", &atom(b"XMP_", OWN.as_bytes()));
    let mut moov_body = atom(b"mvhd", &[0; 12]);
    moov_body.extend(udta);
    let mut bytes = atom(b"ftyp", b"qt  \0\0\x02\0qt  ");
    bytes.extend(atom(b"mdat", &[1, 2, 3]));
    bytes.extend(atom(b"moov", &moov_body));
    let src = write(&d, "a.mov", &bytes);
    let out = d.join("b.mov");
    let w = write_copy(&src, &out, &rec()).expect("copy");
    assert_eq!(w.format, Some(Format::Mp4));
    let copy = std::fs::read(&out).expect("copy");
    assert!(
        crate::packet::find(&copy, b"XMP_").is_none(),
        "the old atom renamed"
    );
    let packets = read_back(&out).expect("read");
    assert_eq!(packets.len(), 2);
    assert!(packets[1].contains("xmp:Rating=\"4\"") && packets[1].contains(NS));
    assert_eq!(&copy[..40], &bytes[..40], "ftyp and mdat where they were");
}
