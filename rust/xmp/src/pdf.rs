//! PDF: the packet as the catalogue's `/Metadata` stream (uncompressed, `/Type /Metadata /Subtype /XML`), written as
//! an incremental update: the original's bytes come first, unchanged, and the new objects and cross-reference
//! section follow, so every reader still opens the original revision. The catalogue's old metadata stream is read
//! for the merge. Encrypted PDFs get a sidecar.

use std::io::{self, Write};

use lopdf::{Dictionary, IncrementalDocument, Object, Stream};

use crate::bad;

pub(crate) type Make<'a> = &'a dyn Fn(Option<&str>) -> io::Result<String>;

fn pdf_err(e: lopdf::Error) -> io::Error {
    bad(format!("the PDF can't be read: {e}"))
}

pub(crate) fn embed(bytes: Vec<u8>, w: &mut impl Write, make: Make) -> io::Result<()> {
    let doc = lopdf::Document::load_mem(&bytes).map_err(pdf_err)?;
    if doc.is_encrypted() || doc.trailer.get(b"Encrypt").is_ok() {
        return Err(bad("the PDF is encrypted"));
    }
    let root = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|_| bad("the PDF has no catalogue"))?;
    let catalog = doc.get_dictionary(root).map_err(pdf_err)?.clone();
    let own = match catalog.get(b"Metadata").and_then(Object::as_reference) {
        Ok(id) => match doc.get_object(id).and_then(Object::as_stream) {
            Ok(s) => {
                let content = s
                    .decompressed_content()
                    .unwrap_or_else(|_| s.content.clone());
                Some(String::from_utf8(content).map_err(|_| bad("the PDF's XMP isn't UTF-8"))?)
            }
            Err(_) => None,
        },
        Err(_) => None,
    };
    let xmp = make(own.as_deref())?;
    let mut inc = IncrementalDocument::create_from(bytes, doc);
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"Metadata".to_vec()));
    dict.set("Subtype", Object::Name(b"XML".to_vec()));
    let stream = Stream::new(dict, xmp.into_bytes()).with_compression(false);
    let id = inc.new_document.add_object(stream);
    let mut catalog = catalog;
    catalog.set("Metadata", Object::Reference(id));
    inc.new_document
        .set_object(root, Object::Dictionary(catalog));
    inc.save_to(w)?;
    Ok(())
}
