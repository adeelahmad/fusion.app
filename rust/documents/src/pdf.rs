//! PDFs. Text page by page with lopdf (as anytopdf's built-in extractor reads it, with its cap on how much a page's
//! content may inflate), metadata and page drawing with hayro (pure Rust; locked PDFs that open with no password are
//! read too). A page with no text layer (a scan, a photo of a page) is marked, so `doc.ocr` reads only those.

use std::path::Path;
use std::sync::Arc;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use image::RgbImage;
use serde_json::json;

use crate::read::{Doc, Format, Meta, Part, ReadError, civil, tidy};

/// Decompressed content-stream bytes read per page (anytopdf's limit), so a small PDF can't inflate without bound.
pub const MAX_PAGE_CONTENT_BYTES: usize = 64 * 1024 * 1024;

/// A page with fewer letters or digits than this has no text layer worth the name: OCR reads it.
pub const MIN_PAGE_CHARS: usize = 16;

/// The most pages a PDF may have for Fusion to read it (a bigger one is very likely broken).
pub const MAX_PAGES: usize = 100_000;

fn open(path: &Path) -> Result<(Vec<u8>, Pdf), ReadError> {
    let bytes = std::fs::read(path).map_err(|e| ReadError::io(path, &e))?;
    let pdf = Pdf::new(bytes.clone()).map_err(|e| {
        let m = format!("{e:?}");
        if m.to_ascii_lowercase().contains("encrypt") || m.to_ascii_lowercase().contains("password")
        {
            ReadError::locked("the PDF is locked with a password")
        } else {
            ReadError::broken(format!("the PDF doesn't read: {m}"))
        }
    })?;
    Ok((bytes, pdf))
}

/// Whether a page's text is too little to count: OCR reads such pages.
pub fn needs_ocr(text: &str) -> bool {
    text.chars().filter(|c| c.is_alphanumeric()).count() < MIN_PAGE_CHARS
}

/// Reads a PDF: one part per page (empty text for pages with no text layer), its metadata.
pub fn read(path: &Path) -> Result<Doc, ReadError> {
    let (bytes, pdf) = open(path)?;
    let count = pdf.pages().len();
    if count > MAX_PAGES {
        return Err(ReadError::too_big(format!(
            "the PDF says it has {count} pages: more than Fusion reads"
        )));
    }
    let mut meta = meta_of(&pdf);
    meta.pages = Some(count as i64);
    let texts = page_texts(&bytes, count);
    let parts = (0..count)
        .map(|i| Part {
            n: i as i64 + 1,
            title: None,
            level: 0,
            text: texts.get(i).cloned().unwrap_or_default(),
        })
        .collect::<Vec<_>>();
    let scanned: Vec<i64> = parts
        .iter()
        .filter(|p| needs_ocr(&p.text))
        .map(|p| p.n)
        .collect();
    if !scanned.is_empty() {
        meta.extra
            .insert("pages_without_text".into(), json!(scanned));
    }
    Ok(Doc {
        format: Format::Pdf,
        meta,
        parts,
    })
}

/// Each page's text by lopdf (empty where it has none, or lopdf can't read the file).
fn page_texts(bytes: &[u8], count: usize) -> Vec<String> {
    let Ok(mut doc) = lopdf::Document::load_mem(bytes) else {
        return vec![String::new(); count];
    };
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        return vec![String::new(); count];
    }
    let numbers: Vec<u32> = doc.get_pages().into_keys().collect();
    let mut out: Vec<String> = numbers
        .iter()
        .map(|n| {
            let t = doc
                .extract_text_with_limit(&[*n], MAX_PAGE_CONTENT_BYTES)
                .unwrap_or_default();
            tidy(&t)
        })
        .collect();
    out.resize(count, String::new());
    out
}

/// PDF text strings: UTF-16 with its mark, UTF-8 with its mark, else PDFDocEncoding (Latin-1 near enough).
pub fn pdf_string(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = b.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

/// What programs write where nobody gave a title or an author: a list of files called "(anonymous)" says nothing.
pub(crate) fn said_nothing(text: &str) -> bool {
    let t = text.to_lowercase();
    let t = t.trim_matches(['(', ')', '[', ']', ' ', '.']);
    [
        "anonymous",
        "untitled",
        "unspecified",
        "unknown",
        "no title",
        "none",
        "null",
        "title",
    ]
    .contains(&t)
}

fn meta_of(pdf: &Pdf) -> Meta {
    let md = pdf.metadata();
    let s = |v: &Option<Box<[u8]>>| {
        v.as_deref()
            .map(pdf_string)
            .map(|t| t.trim_matches(char::from(0)).trim().to_string())
            .filter(|t| !t.is_empty() && !said_nothing(t))
    };
    let when = |d: &Option<hayro::hayro_syntax::object::DateTime>| {
        d.as_ref().map(|d| {
            let off = i64::from(d.utc_offset_hour) * 3600
                + i64::from(d.utc_offset_minute) * 60 * if d.utc_offset_hour < 0 { -1 } else { 1 };
            civil(
                i64::from(d.year),
                i64::from(d.month.max(1)),
                i64::from(d.day.max(1)),
                i64::from(d.hour),
                i64::from(d.minute),
                f64::from(d.second),
            ) - off as f64
        })
    };
    let mut m = Meta {
        title: s(&md.title)
            // (Word's printer: "Microsoft Word - Lease.docx")
            .map(|t| {
                t.strip_prefix("Microsoft Word - ")
                    .map_or(t.clone(), str::to_string)
            })
            .filter(|t| !nothing(t)),
        author: s(&md.author),
        subject: s(&md.subject),
        keywords: s(&md.keywords)
            .map(|k| crate::office::keywords(&k))
            .unwrap_or_default(),
        created: when(&md.creation_date),
        modified: when(&md.modification_date),
        ..Meta::default()
    };
    if let Some(c) = s(&md.creator) {
        m.extra.insert("creator".into(), json!(c));
    }
    if let Some(p) = s(&md.producer) {
        m.extra.insert("producer".into(), json!(p));
    }
    m
}

/// A PDF opened for drawing its pages.
pub struct Pages {
    pdf: Arc<Pdf>,
}

impl Pages {
    pub fn open(path: &Path) -> Result<Pages, ReadError> {
        let (_, pdf) = open(path)?;
        Ok(Pages { pdf: Arc::new(pdf) })
    }

    pub fn count(&self) -> usize {
        self.pdf.pages().len()
    }

    /// How wide and high each page is as it's drawn (turned and cropped), in points.
    pub fn sizes(&self) -> Vec<[f32; 2]> {
        self.pdf
            .pages()
            .iter()
            .map(|p| p.render_dimensions().into())
            .collect()
    }

    /// The part of page `n` (from 1) inside `rect`, drawn at `dpi`: `[x0, y0, x1, y1]` in the page's user space, as a
    /// PDF annotation says where it is (the page's turn and crop are worked in here).
    pub fn draw_part(
        &self,
        n: usize,
        rect: [f64; 4],
        dpi: f32,
        max_side: u32,
    ) -> Result<RgbImage, ReadError> {
        let pages = self.pdf.pages();
        let page = pages
            .get(n.wrapping_sub(1))
            .ok_or_else(|| ReadError::broken(format!("the PDF has no page {n}")))?;
        let on_page = page.initial_transform(true);
        let [a, b, c, d, e, f] = on_page.as_coeffs();
        // (its corners where the page is drawn: a turned page turns them too)
        let corners = [(0, 1), (2, 1), (0, 3), (2, 3)].map(|(x, y)| {
            let (x, y) = (rect[x], rect[y]);
            (a * x + c * y + e, b * x + d * y + f)
        });
        let least = |of: fn(&(f64, f64)) -> f64| corners.iter().map(of).fold(f64::MAX, f64::min);
        let most = |of: fn(&(f64, f64)) -> f64| corners.iter().map(of).fold(f64::MIN, f64::max);
        let (w, _) = page.render_dimensions();
        let drawn = self.draw(n, dpi, max_side)?;
        let scale = f64::from(drawn.width()) / f64::from(w.max(1.0));
        let px = |v: f64, end: u32| (v * scale).round().clamp(0.0, f64::from(end)) as u32;
        let (x0, x1) = (
            px(least(|p| p.0), drawn.width()),
            px(most(|p| p.0), drawn.width()),
        );
        let (y0, y1) = (
            px(least(|p| p.1), drawn.height()),
            px(most(|p| p.1), drawn.height()),
        );
        if x1 <= x0 || y1 <= y0 {
            return Err(ReadError::broken(format!(
                "that part isn't on page {n} any more"
            )));
        }
        Ok(image::imageops::crop_imm(&drawn, x0, y0, x1 - x0, y1 - y0).to_image())
    }

    /// Page `n` (from 1) drawn at `dpi` on white, its longest side at most `max_side` pixels.
    pub fn draw(&self, n: usize, dpi: f32, max_side: u32) -> Result<RgbImage, ReadError> {
        let pages = self.pdf.pages();
        let page = pages
            .get(n.wrapping_sub(1))
            .ok_or_else(|| ReadError::broken(format!("the PDF has no page {n}")))?;
        let (w, h) = page.render_dimensions();
        let mut scale = (dpi / 72.0).max(0.1);
        let longest = w.max(h) * scale;
        if longest > max_side as f32 && longest > 0.0 {
            scale *= max_side as f32 / longest;
        }
        if w * scale < 1.0 || h * scale < 1.0 {
            return Err(ReadError::broken(format!("page {n} has no size")));
        }
        let cache = RenderCache::new();
        let pix = hayro::render(
            page,
            &cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );
        let (pw, ph) = (u32::from(pix.width()), u32::from(pix.height()));
        let rgba = pix.data_as_u8_slice();
        let mut rgb = Vec::with_capacity((pw * ph * 3) as usize);
        for px in rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&px[..3]);
        }
        RgbImage::from_raw(pw, ph, rgb)
            .ok_or_else(|| ReadError::broken(format!("page {n} didn't draw")))
    }
}

/// A title some program put there because nobody gave one.
fn nothing(t: &str) -> bool {
    let t = t.trim().to_lowercase();
    [
        "",
        "untitled",
        "(anonymous)",
        "anonymous",
        "unknown",
        "document",
        "document1",
        "microsoft word",
        "microsoft word - document1",
        "title",
    ]
    .contains(&t.as_str())
}
