//! Readers over invented documents made here (Word, PowerPoint, Excel, OpenDocument, EPUB, Markdown, HTML, text in
//! Latin-1, PDFs with and without a text layer), splitting, a zip bomb refused, PDF/A made and read back, and the
//! nodes run on their own (no app: the OCR node's model run is the e2e's).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_flow::step::{Shard, Step, StepCtx, StepEnv, StepOutputs};
use fusion_flow::{Checkpoint, ResourceView, Role, RunId, StepError};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::read::{self, Format, Limits, PartKind};
use crate::split::{self, By};

/// A folder of the test's own (under TMPDIR), gone when dropped.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!(
        "fusion-docs-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

fn zip_file(path: &Path, entries: &[(&str, &str)]) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in entries {
        z.start_file(*name, opts).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

const CORE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
 xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/">
 <dc:title>Engine notes</dc:title><dc:creator>Ada Lovelace</dc:creator><cp:keywords>engine, notes; looms</cp:keywords>
 <dc:language>en-GB</dc:language><dcterms:created>2026-10-05T09:30:00Z</dcterms:created>
 <dcterms:modified>2026-10-06T10:00:00+01:00</dcterms:modified></cp:coreProperties>"#;

fn docx(path: &Path) {
    zip_file(
        path,
        &[
            ("docProps/core.xml", CORE),
            (
                "docProps/app.xml",
                "<Properties><Pages>2</Pages><Application>Invented Writer</Application></Properties>",
            ),
            (
                "word/styles.xml",
                r#"<w:styles xmlns:w="w"><w:style w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>
                   <w:style w:styleId="Berschrift2"><w:name w:val="Überschrift 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style></w:styles>"#,
            ),
            (
                "word/document.xml",
                r#"<w:document xmlns:w="w"><w:body>
                <w:p><w:r><w:t>Before any heading.</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>The engine</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">It weaves </w:t></w:r><w:r><w:t>algebraic patterns &amp; more.</w:t></w:r>
                     <w:del><w:r><w:delText>gone</w:delText></w:r></w:del></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cards</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>40</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:pStyle w:val="Berschrift2"/></w:pPr><w:r><w:t>Looms</w:t></w:r></w:p>
                <w:p><w:r><w:t>Jacquard</w:t></w:r><w:r><w:tab/><w:t>1804</w:t></w:r></w:p>
                </w:body></w:document>"#,
            ),
        ],
    );
}

fn pptx(path: &Path) {
    let slide = |title: &str, body: &str| {
        format!(
            r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>9</a:t></a:r></a:p></p:txBody></p:sp>
            </p:spTree></p:cSld></p:sld>"#
        )
    };
    let s1 = slide("Second in the file", "shown first");
    let s2 = slide("First in the file", "shown second");
    zip_file(
        path,
        &[
            ("docProps/core.xml", CORE),
            (
                "ppt/presentation.xml",
                r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#,
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                r#"<Relationships><Relationship Id="rId2" Target="slides/slide1.xml"/><Relationship Id="rId3" Target="slides/slide2.xml"/></Relationships>"#,
            ),
            ("ppt/slides/slide1.xml", &s2),
            ("ppt/slides/slide2.xml", &s1),
            (
                "ppt/slides/_rels/slide2.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#,
            ),
            (
                "ppt/notesSlides/notesSlide1.xml",
                r#"<p:notes xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Say it slowly.</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#,
            ),
        ],
    );
}

fn xlsx(path: &Path) {
    zip_file(
        path,
        &[
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
                <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
                <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
                </Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
                <row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Cost</t></is></c></row>
                <row r="2"><c r="A2" t="inlineStr"><is><t>Brass gears</t></is></c><c r="B2"><v>42</v></c></row>
                <row r="3"><c r="A3" t="inlineStr"><is><t>Punch cards</t></is></c><c r="B3"><v>7.5</v></c></row>
                </sheetData></worksheet>"#,
            ),
            ("docProps/core.xml", CORE),
        ],
    );
}

fn odt(path: &Path) {
    zip_file(
        path,
        &[
            ("mimetype", "application/vnd.oasis.opendocument.text"),
            (
                "content.xml",
                r#"<office:document-content xmlns:office="o" xmlns:text="t"><office:body><office:text>
                <text:h text:outline-level="1">Overview</text:h><text:p>One<text:s text:c="2"/>two<text:tab/>three</text:p>
                <text:h text:outline-level="2">Detail</text:h><text:p>More words here.</text:p>
                </office:text></office:body></office:document-content>"#,
            ),
            (
                "meta.xml",
                r#"<office:document-meta xmlns:office="o" xmlns:meta="m" xmlns:dc="d"><office:meta><dc:title>An ODT</dc:title>
                <meta:initial-creator>Charles Babbage</meta:initial-creator><meta:keyword>difference</meta:keyword><meta:keyword>engine</meta:keyword>
                <meta:creation-date>2026-01-02T03:04:05</meta:creation-date><meta:document-statistic meta:page-count="3"/></office:meta></office:document-meta>"#,
            ),
        ],
    );
}

fn epub(path: &Path) {
    zip_file(
        path,
        &[
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            ),
            (
                "OEBPS/content.opf",
                r#"<package xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata><dc:title>A Small Book</dc:title><dc:creator>Ada</dc:creator>
                <dc:creator>Charles</dc:creator><dc:language>en</dc:language><dc:date>2025-05-01</dc:date><dc:publisher>Invented Press</dc:publisher></metadata>
                <manifest><item id="c1" href="text/ch%201.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
                <item id="css" href="style.css" media-type="text/css"/></manifest>
                <spine><itemref idref="c2"/><itemref idref="c1"/></spine></package>"#,
            ),
            (
                "OEBPS/text/ch 1.xhtml",
                "<html><body><h1>Chapter Two</h1><p>Later words.</p></body></html>",
            ),
            (
                "OEBPS/text/ch2.xhtml",
                "<html><body><h1>Chapter One</h1><p>First words &amp; more.</p><script>no()</script></body></html>",
            ),
        ],
    );
}

/// A PDF with page 1's text `Hello Fusion ...` and an empty page 2 with a black box on it.
fn pdf(path: &Path) {
    use lopdf::content::{Content, Operation};
    use lopdf::{Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" },
    );
    let resources_id = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
    let text = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 24.into()]),
            Operation::new("Td", vec![72.into(), 700.into()]),
            Operation::new("Tj", vec![Object::string_literal("Hello Fusion documents")]),
            Operation::new("ET", vec![]),
        ],
    };
    let boxed = Content {
        operations: vec![
            Operation::new("re", vec![100.into(), 100.into(), 200.into(), 200.into()]),
            Operation::new("f", vec![]),
        ],
    };
    let c1 = doc.add_object(Stream::new(dictionary! {}, text.encode().unwrap()));
    let c2 = doc.add_object(Stream::new(dictionary! {}, boxed.encode().unwrap()));
    let p1 =
        doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => c1 });
    let p2 =
        doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => c2 });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2,
            "Resources" => resources_id, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        }),
    );
    let info = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Invented PDF"),
        "Author" => Object::String(vec![0xFE, 0xFF, 0, b'A', 0, b'd', 0, b'a'], lopdf::StringFormat::Literal),
        "CreationDate" => Object::string_literal("D:20261005093000+01'00'"),
    });
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info);
    doc.save(path).unwrap();
}

#[test]
fn word_documents_read_in_sections_with_their_properties() {
    let d = dir("docx");
    let p = d.0.join("notes.docx");
    docx(&p);
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.format, Format::Docx);
    let titles: Vec<Option<&str>> = doc.parts.iter().map(|p| p.title.as_deref()).collect();
    assert_eq!(titles, [None, Some("The engine"), Some("Looms")]);
    assert_eq!(doc.parts[1].level, 1);
    assert_eq!(doc.parts[2].level, 2);
    assert_eq!(
        doc.parts[1].text,
        "It weaves algebraic patterns & more.\nCards\t40"
    );
    assert_eq!(doc.parts[2].text, "Jacquard\t1804");
    assert!(!doc.text().contains("gone"));
    assert_eq!(doc.meta.title.as_deref(), Some("Engine notes"));
    assert_eq!(doc.meta.author.as_deref(), Some("Ada Lovelace"));
    assert_eq!(doc.meta.keywords, ["engine", "notes", "looms"]);
    assert_eq!(doc.meta.created, Some(1_791_192_600.0));
    assert_eq!(doc.meta.modified, Some(1_791_277_200.0));
    let f = doc.facts();
    assert_eq!(f["title"], json!("Engine notes"));
    assert_eq!(f["author"], json!("Ada Lovelace"));
    assert_eq!(f["document"]["format"], json!("docx"));
    assert_eq!(f["document"]["sections"], json!(2));
    assert_eq!(f["document"]["application"], json!("Invented Writer"));
}

#[test]
fn slides_follow_the_decks_order_with_titles_and_notes() {
    let d = dir("pptx");
    let p = d.0.join("deck.pptx");
    pptx(&p);
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.part_kind(), PartKind::Slide);
    assert_eq!(doc.parts.len(), 2);
    assert_eq!(doc.parts[0].title.as_deref(), Some("Second in the file"));
    assert!(doc.parts[0].text.contains("shown first"));
    assert!(
        doc.parts[0].text.ends_with("Notes: Say it slowly."),
        "{:?}",
        doc.parts[0].text
    );
    assert!(
        !doc.parts[0].text.contains('9'),
        "slide numbers are left out"
    );
    assert_eq!(doc.parts[1].title.as_deref(), Some("First in the file"));
    assert_eq!(doc.facts()["document"]["slides"], json!(2));
}

#[test]
fn spreadsheets_read_sheet_by_sheet() {
    let d = dir("xlsx");
    let p = d.0.join("budget.xlsx");
    xlsx(&p);
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.format, Format::Xlsx);
    assert_eq!(doc.parts.len(), 1);
    assert_eq!(doc.parts[0].title.as_deref(), Some("Budget"));
    assert_eq!(
        doc.parts[0].text,
        "Item\tCost\nBrass gears\t42\nPunch cards\t7.5"
    );
    assert_eq!(doc.meta.author.as_deref(), Some("Ada Lovelace"));
}

#[test]
fn opendocument_text_reads_headings_spaces_and_meta() {
    let d = dir("odt");
    let p = d.0.join("plan.odt");
    odt(&p);
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.parts.len(), 2);
    assert_eq!(doc.parts[0].title.as_deref(), Some("Overview"));
    assert_eq!(doc.parts[0].text, "One  two\tthree");
    assert_eq!(doc.parts[1].level, 2);
    assert_eq!(doc.meta.title.as_deref(), Some("An ODT"));
    assert_eq!(doc.meta.author.as_deref(), Some("Charles Babbage"));
    assert_eq!(doc.meta.keywords, ["difference", "engine"]);
    assert_eq!(doc.meta.pages, Some(3));
}

#[test]
fn books_read_in_spine_order() {
    let d = dir("epub");
    let p = d.0.join("book.epub");
    epub(&p);
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.part_kind(), PartKind::Chapter);
    let titles: Vec<&str> = doc
        .parts
        .iter()
        .filter_map(|p| p.title.as_deref())
        .collect();
    assert_eq!(titles, ["Chapter One", "Chapter Two"]);
    assert!(doc.parts[0].text.contains("First words & more."));
    assert!(!doc.text().contains("no()"));
    assert_eq!(doc.meta.title.as_deref(), Some("A Small Book"));
    assert_eq!(doc.meta.author.as_deref(), Some("Ada, Charles"));
    assert_eq!(doc.meta.extra["publisher"], json!("Invented Press"));
}

#[test]
fn markdown_reads_front_matter_and_sections() {
    let d = dir("md");
    let p = d.0.join("note.md");
    std::fs::write(
        &p,
        "---\ntitle: \"Field notes\"\nauthor: Ada\ndate: 2026-12-04\ntags: [looms, cards]\naliases:\n  - fn\n---\n\nIntro line.\n\n# One\n\nSome *words* here\nwrapped.\n\n- a\n- b\n\n## Two\n\n| x | y |\n|---|---|\n| 1 | 2 |\n",
    )
    .unwrap();
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.meta.title.as_deref(), Some("Field notes"));
    assert_eq!(doc.meta.author.as_deref(), Some("Ada"));
    assert_eq!(doc.meta.keywords, ["looms", "cards"]);
    assert_eq!(doc.meta.created, Some(1_796_342_400.0));
    assert_eq!(doc.meta.extra["aliases"], json!(["fn"]));
    let titles: Vec<Option<&str>> = doc.parts.iter().map(|p| p.title.as_deref()).collect();
    assert_eq!(titles, [None, Some("One"), Some("Two")]);
    assert_eq!(doc.parts[1].text, "Some words here wrapped.\n- a\n- b");
    assert!(
        doc.parts[2].text.contains("1\t2"),
        "{:?}",
        doc.parts[2].text
    );
}

#[test]
fn html_reads_the_article_without_menus_or_scripts() {
    let d = dir("html");
    let p = d.0.join("page.html");
    std::fs::write(
        &p,
        r#"<html lang="en"><head><title>Page title</title><meta name="author" content="Ada">
        <meta name="description" content="About looms"><script>var x = 1;</script></head>
        <body><nav>Home | About</nav><article><h1>Looms</h1><p>Jacquard&#39;s loom <b>read</b> cards.</p>
        <ul><li>one</li><li>two</li></ul><h2>Later</h2><p>Babbage&nbsp;saw it.</p></article><footer>(c) nobody</footer></body></html>"#,
    )
    .unwrap();
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.format, Format::Html);
    assert_eq!(doc.meta.title.as_deref(), Some("Page title"));
    assert_eq!(doc.meta.language.as_deref(), Some("en"));
    let all = doc.text();
    assert!(all.contains("Jacquard's loom read cards."), "{all}");
    assert!(all.contains("- one"), "{all}");
    assert!(
        !all.contains("Home | About") && !all.contains("var x") && !all.contains("nobody"),
        "{all}"
    );
    assert_eq!(doc.parts.len(), 2);
}

#[test]
fn text_in_old_encodings_is_decoded() {
    let d = dir("txt");
    let p = d.0.join("old.txt");
    // "Café crème, déjà vu" in Windows-1252
    let (bytes, _, _) =
        encoding_rs::WINDOWS_1252.encode("Café crème, déjà vu. Ça marche très bien aujourd'hui.");
    std::fs::write(&p, &bytes).unwrap();
    let doc = read::read(&p).unwrap();
    assert!(
        doc.parts[0].text.starts_with("Café crème, déjà vu"),
        "{:?}",
        doc.parts[0].text
    );
    assert_eq!(doc.meta.title.as_deref(), Some("old"));
    let p = d.0.join("bom.txt");
    std::fs::write(&p, b"\xEF\xBB\xBFwith a mark").unwrap();
    assert_eq!(read::read(&p).unwrap().parts[0].text, "with a mark");
}

#[test]
fn formats_not_read_say_what_to_do() {
    let d = dir("fmt");
    for (name, says) in [
        ("old.doc", "save it as .docx"),
        ("deck.ppt", ".pptx"),
        ("x.rtf", "RTF"),
    ] {
        let p = d.0.join(name);
        std::fs::write(&p, b"\xD0\xCF\x11\xE0 binary").unwrap();
        let e = read::read(&p).unwrap_err();
        assert!(e.permanent && e.message.contains(says), "{e:?}");
    }
    let p = d.0.join("broken.docx");
    std::fs::write(&p, b"not a zip").unwrap();
    assert_eq!(read::read(&p).unwrap_err().kind, "broken");
}

#[test]
fn a_zip_bomb_is_refused() {
    let d = dir("bomb");
    let p = d.0.join("bomb.docx");
    let big = format!(
        "<w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>",
        "a".repeat(3 << 20)
    );
    zip_file(&p, &[("word/document.xml", &big)]);
    let limits = Limits {
        entry_bytes: 1 << 20,
        ..Limits::default()
    };
    let e = read::read_with(&p, &limits).unwrap_err();
    assert_eq!(e.kind, "too big", "{e:?}");
    assert!(read::read(&p).is_ok());
}

#[test]
fn pdfs_read_page_by_page_and_mark_pages_without_text() {
    let d = dir("pdf");
    let p = d.0.join("scan.pdf");
    pdf(&p);
    let doc = read::read(&p).unwrap();
    assert_eq!(doc.format, Format::Pdf);
    assert_eq!(doc.parts.len(), 2);
    assert!(
        doc.parts[0].text.contains("Hello Fusion documents"),
        "{:?}",
        doc.parts[0].text
    );
    assert!(doc.parts[1].text.is_empty());
    assert_eq!(doc.meta.title.as_deref(), Some("Invented PDF"));
    assert_eq!(doc.meta.author.as_deref(), Some("Ada"));
    assert_eq!(
        doc.meta.created,
        Some(1_791_189_000.0),
        "09:30 at +01:00 is 08:30 UTC"
    );
    assert_eq!(doc.meta.extra["pages_without_text"], json!([2]));
    let f = doc.facts();
    assert_eq!(f["document"]["pages"], json!(2));

    // drawn: page 2's box is black on white
    let pages = crate::pdf::Pages::open(&p).unwrap();
    let img = pages.draw(2, 72.0, 2000).unwrap();
    assert_eq!(img.dimensions(), (612, 792));
    assert_eq!(img.get_pixel(200, 792 - 200).0, [0, 0, 0]);
    assert_eq!(img.get_pixel(10, 10).0, [255, 255, 255]);
    let small = pages.draw(1, 300.0, 500).unwrap();
    assert_eq!(small.dimensions().1, 500, "the longest side is capped");
    assert!(pages.draw(3, 72.0, 500).is_err());
}

#[test]
fn splitting_by_page_section_and_size() {
    let d = dir("split");
    let p = d.0.join("note.md");
    let long = "Sentence number one is here. ".repeat(40);
    std::fs::write(
        &p,
        format!("# A\n\n{long}\n\n# B\n\nshort b\n\n# C\n\nshort c\n"),
    )
    .unwrap();
    let doc = read::read(&p).unwrap();
    let by_section = split::split(&doc, By::Auto, 500, 0);
    assert!(by_section.len() >= 4, "{by_section:?}");
    assert!(by_section.iter().all(|c| c.chars <= 500));
    assert_eq!(by_section[0].title.as_deref(), Some("A"));
    assert!(by_section[0].text.starts_with("A\n"));
    assert!(
        by_section[0].text.ends_with('.'),
        "cut at a sentence: {:?}",
        by_section[0].text
    );
    assert_eq!(by_section.last().unwrap().title.as_deref(), Some("C"));
    assert!(by_section.iter().all(|c| c.page.is_none()));

    let sized = split::split(&doc, By::Size, 400, 50);
    assert!(sized.windows(2).all(|w| w[0].n + 1 == w[1].n));
    // short sections are joined
    assert!(
        sized.last().unwrap().text.contains("short b")
            && sized.last().unwrap().text.contains("short c")
    );
    // with overlap, a chunk starts with words the last one ended with
    let (a, b) = (&sized[0].text, &sized[1].text);
    let head: String = b.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
    assert!(a.contains(&head), "{a:?} / {b:?}");

    let pd = d.0.join("scan.pdf");
    pdf(&pd);
    let doc = read::read(&pd).unwrap();
    let pages = split::split(&doc, By::Auto, 2000, 0);
    assert_eq!(pages.len(), 1, "the empty page has nothing");
    assert_eq!(pages[0].page, Some(1));
    assert_eq!(pages[0].item()["page"], json!(1));
    assert!(split::cut("", 300, 0).iter().all(String::is_empty));
}

#[test]
fn any_document_becomes_a_searchable_pdf() {
    let d = dir("topdf");
    let src = d.0.join("notes.docx");
    docx(&src);
    let doc = read::read(&src).unwrap();
    let out = d.0.join("notes.pdf");
    let made = crate::topdf::make(
        crate::topdf::Content::Text(&doc),
        &src,
        false,
        &d.0.join("w"),
        &out,
    )
    .unwrap();
    assert!(made.pages >= 1);
    let back = read::read(&out).unwrap();
    assert!(
        back.text().contains("algebraic patterns"),
        "{}",
        back.text()
    );

    // a scanned page: its picture with the OCR line laid on top, found by its words
    let scan = d.0.join("scan.pdf");
    pdf(&scan);
    let img = crate::pdf::Pages::open(&scan)
        .unwrap()
        .draw(2, 72.0, 2000)
        .unwrap();
    let page = d.0.join("p2.png");
    img.save(&page).unwrap();
    let pages = vec![crate::topdf::PageImage {
        n: 2,
        file: page,
        lines: vec![(
            "Invisible words found by OCR".into(),
            Some([0.1, 0.1, 0.5, 0.05]),
        )],
    }];
    let out2 = d.0.join("scan-a.pdf");
    crate::topdf::make(
        crate::topdf::Content::Pages(pages),
        &scan,
        false,
        &d.0.join("w2"),
        &out2,
    )
    .unwrap();
    let back = read::read(&out2).unwrap();
    assert_eq!(back.parts.len(), 1);
    assert!(
        back.text().contains("Invisible words found by OCR"),
        "{}",
        back.text()
    );
}

// ------------------------------------------------------------------------------------------------ the nodes

struct NoApp;

impl fusion_flow::Host for NoApp {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[derive(Default)]
struct Kept(Mutex<Option<Value>>);

impl Checkpoint for Kept {
    fn load(&self) -> Option<Value> {
        self.0.lock().unwrap().clone()
    }

    fn save(&self, state: &Value) -> Result<(), StepError> {
        *self.0.lock().unwrap() = Some(state.clone());
        Ok(())
    }
}

async fn run(
    step: &dyn Step,
    root: &Path,
    file: &Path,
    params: Value,
    inputs: Value,
) -> Result<StepOutputs, StepError> {
    let env = StepEnv {
        host: Arc::new(NoApp),
        work_root: root.join("work"),
    };
    let r = ResourceView {
        id: 7,
        kind: "document".into(),
        path: Some(file.to_string_lossy().into_owned()),
        ..ResourceView::default()
    };
    let shard = Shard::whole();
    let run = RunId("test-run".into());
    let progress = |_: f64| {};
    let kept = Kept::default();
    let ctx = StepCtx {
        resource: &r,
        params: &params,
        shard: &shard,
        run: &run,
        node: "n",
        item: 1,
        attempt: 1,
        cancel: CancellationToken::new(),
        work_dir: env.work_root.join(step.spec().kind.replace('.', "-")),
        env: &env,
        progress: &progress,
        checkpoint: &kept,
    };
    let ins = inputs
        .as_object()
        .map(|o| o.clone().into_iter().collect())
        .unwrap_or_default();
    step.run(ctx, ins).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_nodes_over_a_pdf_with_a_scanned_page() {
    use crate::steps::*;
    let d = dir("nodes");
    let p = d.0.join("scan.pdf");
    pdf(&p);

    let meta = run(&Meta::new(), &d.0, &p, json!({}), json!({}))
        .await
        .unwrap();
    assert_eq!(meta.facts[0].data["title"], json!("Invented PDF"));
    assert!(Role::Meta.allows(&meta).is_ok());

    let text = run(&Text::new(), &d.0, &p, json!({}), json!({}))
        .await
        .unwrap();
    assert!(Role::Extract.allows(&text).is_ok());
    assert_eq!(text.texts.len(), 1, "the empty page isn't indexed");
    assert_eq!(
        (text.texts[0].kind.as_str(), text.texts[0].page),
        ("page", Some(1))
    );
    let pages = text.values["pages"].clone();
    assert_eq!(pages[1]["needs_ocr"], json!(true));
    assert_eq!(pages[0]["needs_ocr"], json!(false));
    assert_eq!(
        text.derivatives[0].data.as_ref().unwrap()["items"][1]["label"],
        json!("Page 2")
    );

    // OCR reads only what doc.text found empty; with the pages it found, the split fills the empty page
    assert_eq!(
        super::steps::page_list(Some(&json!("2-3, 1, 9")), 3),
        [1, 2, 3]
    );
    let read = vec![crate::steps::PageRead {
        n: 2,
        lines: vec![fusion_vision::ocr::Line {
            text: "A scanned line".into(),
            bbox: [0.1, 0.2, 0.3, 0.04],
        }],
    }];
    let ocr = ocr_outputs(&read);
    assert!(Role::Extract.allows(&ocr).is_ok());
    assert_eq!(ocr.texts[0].page, Some(2));
    assert_eq!(ocr.derivatives[0].key, "page=00002");
    let split = run(
        &Split::new(),
        &d.0,
        &p,
        json!({}),
        json!({"ocr": ocr.values["pages"]}),
    )
    .await
    .unwrap();
    assert!(Role::Derive.allows(&split).is_ok());
    let chunks = split.values["chunks"].as_array().unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[1]["text"], json!("A scanned line"));
    assert_eq!(chunks[1]["page"], json!(2));

    let drawn = run(
        &Render::new(),
        &d.0,
        &p,
        json!({"dpi": 36, "pages": "2"}),
        json!({}),
    )
    .await
    .unwrap();
    assert!(Role::Derive.allows(&drawn).is_ok());
    assert_eq!(drawn.derivatives.len(), 1);
    assert_eq!(drawn.derivatives[0].page, Some(2));
    assert!(drawn.derivatives[0].file.as_ref().unwrap().exists());

    let made = run(
        &ToPdf::new(),
        &d.0,
        &p,
        json!({"dpi": 72}),
        json!({"ocr": ocr.values["pages"]}),
    )
    .await
    .unwrap();
    assert!(Role::Derive.allows(&made).is_ok());
    let f = made.derivatives[0].file.clone().unwrap();
    let back = read::read(&f).unwrap();
    assert_eq!(back.parts.len(), 2);
    assert!(
        back.parts[0].text.contains("Hello Fusion documents"),
        "{:?}",
        back.parts[0].text
    );
    assert!(
        back.parts[1].text.contains("A scanned line"),
        "{:?}",
        back.parts[1].text
    );

    // the OCR node over a document with text of its own does nothing (no models needed)
    let md = d.0.join("n.md");
    std::fs::write(&md, "# x\n\ny").unwrap();
    let none = run(&ReadPages::new(), &d.0, &md, json!({}), json!({}))
        .await
        .unwrap();
    assert!(none.texts.is_empty());

    // a Word file drawn: made into a PDF first
    let w = d.0.join("w.docx");
    docx(&w);
    let drawn = run(&Render::new(), &d.0, &w, json!({"dpi": 36}), json!({}))
        .await
        .unwrap();
    assert!(!drawn.derivatives.is_empty());

    // a file not read says so, permanently
    let bad = d.0.join("x.doc");
    std::fs::write(&bad, b"\xD0\xCF\x11\xE0").unwrap();
    let e = run(&Text::new(), &d.0, &bad, json!({}), json!({}))
        .await
        .unwrap_err();
    assert!(format!("{e:?}").contains("docx"), "{e:?}");
}

#[test]
fn the_flows_read() {
    let flows = crate::flows::flows();
    let ids: Vec<&str> = flows.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "document",
            "web-page",
            "archive",
            "document-pdf",
            "dataset-pdf-qa"
        ]
    );
    let kinds: Vec<String> = crate::steps::steps(None, None)
        .iter()
        .map(|s| s.spec().kind.clone())
        .collect();
    assert_eq!(
        kinds,
        [
            "doc.meta",
            "doc.text",
            "doc.render",
            "doc.ocr",
            "doc.split",
            "doc.to_pdf",
            "archive.split",
            "doc.records",
            "doc.embedded",
            "chat.people"
        ]
    );
}

/// The real OCR models over a drawn page (downloads 12 MB on first use): `cargo test -- --ignored`.
#[test]
#[ignore = "downloads the OCR models"]
fn ocr_reads_a_drawn_page() {
    let d = dir("ocr");
    let p = d.0.join("scan.pdf");
    pdf(&p);
    let models = std::env::var("FUSION_OCR_MODELS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| d.0.join("models"));
    let ocr = fusion_vision::ocr::Ocr::shared(&models, true).unwrap();
    let img = crate::pdf::Pages::open(&p)
        .unwrap()
        .draw(1, 200.0, 6000)
        .unwrap();
    let (w, h) = img.dimensions();
    let lines = ocr.read_rgb(img.as_raw(), (w, h)).unwrap();
    let text: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert!(text.join(" ").contains("Hello Fusion"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recording_in_an_archive_goes_where_recordings_do() {
    let d = dir("voice");
    let p = d.0.join("Chat with Tomas.zip");
    zip_file(
        &p,
        &[
            ("chat.txt", "09:16 - Tomas: hello"),
            ("a/PTT-1.opus", "OggS"),
        ],
    );
    let got = Arc::new(Mutex::new(Vec::new()));
    let into = got.clone();
    let step = crate::archives::step(
        Some(Arc::new(move |_: &Path, name: &str, of: &str| {
            into.lock()
                .unwrap()
                .push((name.to_string(), of.to_string()));
            Ok(())
        })),
        None,
    );
    let out = run(step.as_ref(), &d.0, &p, json!({}), json!({}))
        .await
        .unwrap();
    assert_eq!(
        *got.lock().unwrap(),
        [("PTT-1.opus".to_string(), "Chat with Tomas.zip".to_string())]
    );
    let names: Vec<_> = out.children.iter().filter_map(|c| c.name.clone()).collect();
    assert_eq!(names, ["chat.txt"]);
    assert_eq!(out.values["files"].as_array().unwrap().len(), 2);
}

// ------------------------------------------------------------------------------- highlights on a PDF (ADR-177)

fn mark(
    id: i64,
    page: i64,
    area: bool,
    rects: &[[f64; 4]],
    comments: &[&str],
) -> crate::annotated::Mark {
    crate::annotated::Mark {
        id,
        at: fusion_resources::highlights::Place {
            resource_id: 1,
            area,
            page,
            rects: rects.to_vec(),
        },
        color: if area { "blue" } else { "yellow" }.into(),
        comments: comments.iter().map(|c| (*c).to_string()).collect(),
    }
}

/// The dark or coloured pixels of a picture, and how many it has.
fn inked(img: &image::RgbImage) -> (usize, usize) {
    let n = img.pixels().filter(|p| p.0 != [255, 255, 255]).count();
    (n, img.pixels().len())
}

#[test]
fn a_part_of_a_page_is_drawn_where_the_pdf_says_it_is() {
    let d = dir("excerpt");
    let p = d.0.join("a.pdf");
    pdf(&p);
    let whole = |p: &Path| {
        // (page 2 has a black box at 100..300, 100..300)
        let (dark, all) = inked(
            &crate::pdf::Pages::open(p)
                .unwrap()
                .draw_part(2, [120.0, 120.0, 280.0, 280.0], 72.0, 4000)
                .unwrap(),
        );
        assert_eq!(dark, all);
        let img = crate::pdf::Pages::open(p)
            .unwrap()
            .draw_part(2, [320.0, 120.0, 480.0, 280.0], 72.0, 4000)
            .unwrap();
        assert_eq!(inked(&img).0, 0);
    };
    whole(&p);
    // a page that's turned, and one whose crop box doesn't start at nought
    for turn in [90, 180, 270] {
        let mut doc = lopdf::Document::load(&p).unwrap();
        let page = doc.get_pages()[&2];
        let page = doc.get_dictionary_mut(page).unwrap();
        page.set("Rotate", turn);
        page.set(
            "CropBox",
            vec![50.into(), 60.into(), 600.into(), 700.into()],
        );
        let turned = d.0.join(format!("{turn}.pdf"));
        doc.save(&turned).unwrap();
        whole(&turned);
    }
    let pages = crate::pdf::Pages::open(&p).unwrap();
    assert!(
        pages
            .draw_part(3, [1.0, 1.0, 9.0, 9.0], 72.0, 4000)
            .is_err()
    );
    assert!(
        pages
            .draw_part(1, [900.0, 1.0, 990.0, 9.0], 72.0, 4000)
            .is_err()
    );
}

#[test]
fn a_copy_has_the_highlights_as_the_pdfs_own_annotations() {
    let d = dir("annotated");
    let p = d.0.join("a.pdf");
    pdf(&p);
    // (one with an annotation of its own already, in a list the page points to)
    let mut doc = lopdf::Document::load(&p).unwrap();
    let own = doc.add_object(lopdf::dictionary! { "Type" => "Annot", "Subtype" => "Text",
    "Rect" => vec![1.into(), 1.into(), 9.into(), 9.into()] });
    let list = doc.add_object(vec![lopdf::Object::Reference(own)]);
    let page = doc.get_pages()[&1];
    doc.get_dictionary_mut(page).unwrap().set("Annots", list);
    doc.save(&p).unwrap();
    let modern = d.0.join("modern.pdf");
    doc.save_modern(&mut std::fs::File::create(&modern).unwrap())
        .unwrap();
    let marks = [
        mark(
            7,
            1,
            false,
            &[[72.0, 695.0, 300.0, 720.0], [72.0, 670.0, 99.0, 690.0]],
            &["Ask Zoë", "Done"],
        ),
        mark(8, 1, true, &[[60.0, 400.0, 200.0, 500.0]], &[]),
        mark(9, 2, false, &[[400.0, 400.0, 500.0, 420.0]], &[]),
        mark(10, 44, false, &[[1.0, 1.0, 2.0, 2.0]], &[]),
    ];
    for file in [&p, &modern] {
        let before = std::fs::read(file).unwrap();
        let made = crate::annotated::with_marks(before.clone(), &marks).unwrap();
        assert!(made.starts_with(&before), "what was there is as it was");
        let doc = lopdf::Document::load_mem(&made).unwrap();
        let pages = doc.get_pages();
        let on = |n: u32| doc.get_page_annotations(pages[&n]).unwrap();
        let kinds: Vec<&[u8]> = on(1)
            .iter()
            .map(|a| a.get(b"Subtype").and_then(lopdf::Object::as_name).unwrap())
            .collect();
        assert_eq!(kinds, [&b"Text"[..], b"Highlight", b"Square"]);
        assert_eq!(on(2).len(), 1);
        let said = lopdf::decode_text_string(on(1)[1].get(b"Contents").unwrap()).unwrap();
        assert_eq!(said, "Ask Zoë\n\nDone");
        let quads = on(1)[1].get(b"QuadPoints").unwrap().as_array().unwrap();
        assert_eq!(quads.len(), 16);
        // another reader (hayro) opens it, and draws them: colour in the area over the empty part of page 2
        let out = d.0.join("out.pdf");
        std::fs::write(&out, &made).unwrap();
        let drawn = crate::pdf::Pages::open(&out).unwrap();
        assert_eq!(drawn.count(), 2);
        let (ink, all) = inked(
            &drawn
                .draw_part(2, [402.0, 402.0, 498.0, 418.0], 72.0, 4000)
                .unwrap(),
        );
        assert_eq!(ink, all);
        assert_eq!(
            crate::pdf::read(&out).unwrap().parts[0].text,
            "Hello Fusion documents"
        );
    }
    assert!(crate::annotated::with_marks(b"not a PDF".to_vec(), &marks).is_err());
}

// ------------------------------------------------------------------------------------- a document to look at

#[test]
fn a_document_is_shown_as_its_pages_its_rows_or_its_words() {
    let d = dir("show");
    let look = |name: &str, chars: usize| crate::show::look(&d.0.join(name), chars);
    pdf(&d.0.join("a.pdf"));
    let v = look("a.pdf", 100).unwrap();
    assert_eq!(v["as"], json!("pages"));
    let pages = v["pages"].as_array().unwrap();
    let drawn = crate::show::draw(&d.0.join("a.pdf"), 2, 300).unwrap();
    let img = image::load_from_memory(&drawn).unwrap();
    assert!((299..=301).contains(&img.width()), "{}", img.width());
    let (w, h) = (pages[1][0].as_f64().unwrap(), pages[1][1].as_f64().unwrap());
    assert!((f64::from(img.height()) - 300.0 * h / w).abs() < 2.0);
    assert!(crate::show::draw(&d.0.join("a.pdf"), 0, 300).is_err());
    assert!(crate::show::draw(&d.0.join("a.pdf"), 99, 300).is_err());

    docx(&d.0.join("a.docx"));
    let v = look("a.docx", 1000).unwrap();
    assert_eq!((&v["as"], &v["more"]), (&json!("text"), &json!(false)));
    assert!(
        v["parts"]
            .to_string()
            .contains("algebraic patterns & more.")
    );
    let v = look("a.docx", 10).unwrap();
    assert_eq!(v["more"], json!(true));
    assert_eq!(v["parts"][0]["text"], json!("Before any"));
    assert!(crate::show::draw(&d.0.join("a.docx"), 1, 300).is_err());

    std::fs::write(d.0.join("a.csv"), "Name,Paid\nLina,\"1,200\"\nOmar,\n").unwrap();
    let v = look("a.csv", 100).unwrap();
    assert_eq!(v["as"], json!("sheets"));
    let rows = v["sheets"][0]["rows"].as_array().unwrap();
    assert_eq!(rows[0], json!(["Name", "Paid"]));
    assert_eq!(rows[1][0], json!("Lina"));
    assert_eq!(rows.len(), 3);

    std::fs::write(d.0.join("a.bin"), [0u8, 1, 2, 3]).unwrap();
    assert_eq!(look("a.bin", 100).unwrap_err().kind, "unsupported");
}

#[test]
fn a_title_that_says_nothing_is_no_title() {
    for t in ["(anonymous)", "untitled", "Unspecified", "[unknown]"] {
        assert!(crate::pdf::said_nothing(t), "{t}");
    }
    for t in ["Anonymous sources", "Lease", "The title deed"] {
        assert!(!crate::pdf::said_nothing(t), "{t}");
    }
}
