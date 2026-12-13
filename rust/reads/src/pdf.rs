//! The PDF writer behind the transcript export (export.render_pdf ran on fpdf2): A4 in millimetres,
//! fpdf2's `cell` and `multi_cell` (lines wrapped at spaces, justified but for a paragraph's last),
//! its automatic page breaks (a cell that would cross the bottom margin starts a new page at the
//! same x), and either the core font Helvetica (Latin-1 text) or one TrueType/OpenType font,
//! embedded as a subset (fpdf2 embeds the same file once per style; the port once).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;

use crate::pdf_metrics as core;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Regular,
    Bold,
    Italic,
}

/// One font embedded as a subset: its glyphs and widths by character, and what its descriptor says.
struct Embedded {
    data: Vec<u8>,
    upem: f64,
    cff: bool,
    glyphs: HashMap<char, (u16, f64)>,
    /// The subset's glyph ids, given out as glyphs are first used (the content uses them).
    remap: subsetter::GlyphRemapper,
    /// Subset glyph id -> the character it shows (ToUnicode) and its width (W).
    used: BTreeMap<u16, (char, f64)>,
    ascent: f64,
    descent: f64,
    cap_height: f64,
    bbox: [f64; 4],
    italic_angle: f64,
    stem_v: f64,
    missing: f64,
}

impl Embedded {
    fn load(path: &str) -> Option<Embedded> {
        let data = std::fs::read(path).ok()?;
        let face = ttf_parser::Face::parse(&data, 0).ok()?;
        let upem = f64::from(face.units_per_em());
        let scale = 1000.0 / upem;
        let b = face.global_bounding_box();
        let ascent = f64::from(face.ascender()) * scale;
        let weight = f64::from(face.weight().to_number());
        let missing = face
            .glyph_hor_advance(ttf_parser::GlyphId(0))
            .map_or(0.0, |a| (f64::from(a) * scale).round());
        let cff = face.tables().cff.is_some();
        let (descent, cap, angle) = (
            f64::from(face.descender()) * scale,
            face.capital_height()
                .map_or(ascent, |c| f64::from(c) * scale),
            f64::from(face.italic_angle()),
        );
        Some(Embedded {
            glyphs: HashMap::new(),
            remap: subsetter::GlyphRemapper::new(),
            used: BTreeMap::new(),
            upem,
            cff,
            ascent: ascent.round(),
            descent: descent.round(),
            cap_height: cap.round(),
            bbox: [b.x_min, b.y_min, b.x_max, b.y_max].map(|v| (f64::from(v) * scale).round()),
            italic_angle: angle,
            stem_v: 50.0 + (weight / 65.0).powi(2).floor(),
            missing,
            data,
        })
    }

    /// A character's glyph and width (1/1000 em); the font's missing glyph for what it lacks.
    fn glyph(&mut self, c: char) -> (u16, f64) {
        if let Some(&g) = self.glyphs.get(&c) {
            return g;
        }
        let found = ttf_parser::Face::parse(&self.data, 0).ok().map(|face| {
            let gid = face.glyph_index(c).unwrap_or(ttf_parser::GlyphId(0));
            let adv = face.glyph_hor_advance(gid).unwrap_or(0);
            (gid.0, (f64::from(adv) * 1000.0 / self.upem).round())
        });
        let g = found.unwrap_or((0, self.missing));
        self.glyphs.insert(c, g);
        g
    }
}

enum Face {
    Core,
    Embedded(Box<Embedded>),
}

pub struct Pdf {
    k: f64,
    w: f64,
    h: f64,
    l_margin: f64,
    t_margin: f64,
    r_margin: f64,
    c_margin: f64,
    trigger: f64,
    auto_break: bool,
    x: f64,
    y: f64,
    lasth: f64,
    pages: Vec<String>,
    face: Face,
    style: Style,
    size_pt: f64,
    color: (u8, u8, u8),
    core_used: [bool; 3],
    title: String,
    creator: String,
}

impl Pdf {
    /// A4, millimetres; the font at `font_path` when it loads (else Helvetica).
    pub fn new(font_path: Option<&str>) -> Pdf {
        let k = 72.0 / 25.4;
        let margin = 28.35 / k;
        let face = font_path
            .and_then(Embedded::load)
            .map_or(Face::Core, |e| Face::Embedded(Box::new(e)));
        Pdf {
            k,
            w: 595.28 / k,
            h: 841.89 / k,
            l_margin: margin,
            t_margin: margin,
            r_margin: margin,
            c_margin: margin / 10.0,
            trigger: 841.89 / k - 2.0 * margin,
            auto_break: true,
            x: margin,
            y: margin,
            lasth: 0.0,
            pages: Vec::new(),
            face,
            style: Style::Regular,
            size_pt: 12.0,
            color: (0, 0, 0),
            core_used: [false; 3],
            title: String::new(),
            creator: String::new(),
        }
    }

    /// Whether text goes in the core font (and so as Latin-1).
    pub fn is_core(&self) -> bool {
        matches!(self.face, Face::Core)
    }

    pub fn set_margins(&mut self, left: f64, top: f64, right: f64) {
        self.l_margin = left;
        self.t_margin = top;
        self.r_margin = right;
    }

    pub fn set_auto_page_break(&mut self, auto: bool, margin: f64) {
        self.auto_break = auto;
        self.trigger = self.h - margin;
    }

    pub fn set_title(&mut self, t: &str) {
        self.title = t.into();
    }

    pub fn set_creator(&mut self, c: &str) {
        self.creator = c.into();
    }

    pub fn add_page(&mut self) {
        self.pages.push(String::new());
        self.x = self.l_margin;
        self.y = self.t_margin;
    }

    pub fn set_font(&mut self, style: Style, size_pt: f64) {
        self.style = style;
        self.size_pt = size_pt;
    }

    pub fn set_text_color(&mut self, r: u8, g: u8, b: u8) {
        self.color = (r, g, b);
    }

    pub fn get_y(&self) -> f64 {
        self.y
    }

    pub fn set_x(&mut self, x: f64) {
        self.x = if x >= 0.0 { x } else { self.w + x };
    }

    pub fn set_xy(&mut self, x: f64, y: f64) {
        self.y = if y >= 0.0 { y } else { self.h + y };
        self.set_x(x);
    }

    pub fn ln(&mut self, h: f64) {
        self.x = self.l_margin;
        self.y += h;
    }

    fn font_size(&self) -> f64 {
        self.size_pt / self.k
    }

    /// A character's width in 1/1000 em, in the font in use.
    fn char_width(&mut self, c: char) -> f64 {
        match &mut self.face {
            Face::Core => {
                let table = match self.style {
                    Style::Regular => &core::HELVETICA,
                    Style::Bold => &core::HELVETICA_BOLD,
                    Style::Italic => &core::HELVETICA_OBLIQUE,
                };
                u32::from(c)
                    .try_into()
                    .ok()
                    .and_then(|i: usize| table.get(i))
                    .map_or(0.0, |&w| f64::from(w))
            }
            Face::Embedded(e) => e.glyph(c).1,
        }
    }

    fn text_width(&mut self, text: &str) -> f64 {
        let units: f64 = text.chars().map(|c| self.char_width(c)).sum();
        units * self.size_pt * 0.001 / self.k
    }

    /// `will_page_break(h)`: a cell this high from here would go onto a new page.
    pub fn will_page_break(&self, h: f64) -> bool {
        self.auto_break && self.y + h > self.trigger
    }

    fn break_if_needed(&mut self, h: f64) {
        if self.auto_break && self.y + h > self.trigger {
            let x = self.x;
            self.add_page();
            self.x = x;
        }
    }

    /// The text in the content stream: a literal of Latin-1 bytes, or the subset's glyph ids.
    fn encode(&mut self, text: &str) -> String {
        match &mut self.face {
            Face::Core => {
                let mut out = String::from("(");
                for c in text.chars() {
                    let b = u32::from(c).min(255) as u8;
                    match b {
                        b'(' | b')' | b'\\' => {
                            out.push('\\');
                            out.push(b as char);
                        }
                        b'\r' => out.push_str("\\r"),
                        32..=126 => out.push(b as char),
                        _ => {
                            let _ = write!(out, "\\{b:03o}");
                        }
                    }
                }
                out.push(')');
                out
            }
            Face::Embedded(e) => {
                let mut out = String::from("<");
                for c in text.chars() {
                    let (gid, w) = e.glyph(c);
                    let cid = e.remap.remap(gid);
                    e.used.entry(cid).or_insert((c, w));
                    let _ = write!(out, "{cid:04X}");
                }
                out.push('>');
                out
            }
        }
    }

    fn font_name(&mut self) -> &'static str {
        match self.face {
            Face::Core => {
                let i = self.style as usize;
                self.core_used[i] = true;
                ["/F1", "/F2", "/F3"][i]
            }
            Face::Embedded(_) => "/F4",
        }
    }

    /// One line of text at the current position (left-aligned; `ws` more per space to justify).
    fn line(&mut self, h: f64, text: &str, ws: f64) {
        self.break_if_needed(h);
        if !text.is_empty() {
            let (k, fs) = (self.k, self.font_size());
            let tx = (self.x + self.c_margin) * k;
            let ty = (self.h - self.y - 0.5 * h - 0.3 * fs) * k;
            let font = self.font_name();
            let (r, g, b) = self.color;
            let mut s = format!(
                "BT {font} {:.2} Tf {:.3} {:.3} {:.3} rg {tx:.2} {ty:.2} Td ",
                self.size_pt,
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0
            );
            if ws != 0.0 && text.contains(' ') {
                let adj = -ws * k * 1000.0 / self.size_pt;
                s.push('[');
                let words: Vec<&str> = text.split(' ').collect();
                for (i, word) in words.iter().enumerate() {
                    let piece = if i + 1 < words.len() {
                        format!("{word} ")
                    } else {
                        (*word).to_string()
                    };
                    s.push_str(&self.encode(&piece));
                    if i + 1 < words.len() {
                        let _ = write!(s, " {adj:.3} ");
                    }
                }
                s.push_str("] TJ ET\n");
            } else {
                let enc = self.encode(text);
                let _ = writeln!(s, "{enc} Tj ET");
            }
            if let Some(page) = self.pages.last_mut() {
                page.push_str(&s);
            }
        }
        self.lasth = h;
    }

    /// `cell(w, h, text)`: one line; the position moves right by `w`.
    pub fn cell(&mut self, w: f64, h: f64, text: &str) {
        self.line(h, text, 0.0);
        self.x += w;
    }

    /// `multi_cell(w, h, text, new_x=LMARGIN, new_y=NEXT)`.
    pub fn multi_cell(&mut self, w: f64, h: f64, text: &str) {
        let w = if w == 0.0 {
            self.w - self.r_margin - self.x
        } else {
            w
        };
        let room = w - 2.0 * self.c_margin;
        let text = text.replace('\r', "");
        let trailing_nl = text.ends_with('\n');
        let body = if trailing_nl {
            &text[..text.len() - 1]
        } else {
            &text[..]
        };
        let x0 = self.x;
        for para in body.split('\n') {
            let lines = self.wrap(para, room);
            let last = lines.len().saturating_sub(1);
            for (i, line) in lines.iter().enumerate() {
                let spaces = line.matches(' ').count();
                let ws = if i < last && spaces > 0 {
                    (room - self.text_width(line)) / spaces as f64
                } else {
                    0.0
                };
                self.line(h, line, ws);
                self.y += h;
                self.x = x0;
            }
        }
        if trailing_nl {
            self.y += self.lasth;
        }
        self.x = self.l_margin;
    }

    /// A paragraph in lines that fit `room`: broken at the last space that fits (the space
    /// dropped), else within the word.
    fn wrap(&mut self, para: &str, room: f64) -> Vec<String> {
        let chars: Vec<char> = para.chars().collect();
        let mut lines = Vec::new();
        let (mut start, mut i, mut width) = (0usize, 0usize, 0.0f64);
        let mut space: Option<usize> = None;
        let scale = self.size_pt * 0.001 / self.k;
        while i < chars.len() {
            let c = chars[i];
            if c == ' ' {
                space = Some(i);
            }
            width += self.char_width(c) * scale;
            if width > room && i > start {
                match space {
                    Some(sp) if sp > start => {
                        lines.push(chars[start..sp].iter().collect());
                        start = sp + 1;
                    }
                    _ => {
                        lines.push(chars[start..i].iter().collect());
                        start = i;
                    }
                }
                i = start;
                width = 0.0;
                space = None;
                continue;
            }
            i += 1;
        }
        lines.push(chars[start..].iter().collect());
        lines
    }

    /// The document.
    pub fn output(mut self) -> Vec<u8> {
        if self.pages.is_empty() {
            self.add_page();
        }
        let mut objs: Vec<Vec<u8>> = Vec::new();
        // 1 catalog, 2 pages; then the pages and their contents; then the fonts; then the info.
        let n_pages = self.pages.len();
        let first_page = 3;
        let font_base = first_page + 2 * n_pages;
        let mut fonts: Vec<(String, usize)> = Vec::new();
        let mut font_objs: Vec<Vec<u8>> = Vec::new();
        for (i, used) in self.core_used.iter().enumerate() {
            if *used {
                let name = ["Helvetica", "Helvetica-Bold", "Helvetica-Oblique"][i];
                fonts.push((format!("F{}", i + 1), font_base + font_objs.len()));
                font_objs.push(
                    format!("<< /Type /Font /BaseFont /{name} /Subtype /Type1 /Encoding /WinAnsiEncoding >>")
                        .into_bytes(),
                );
            }
        }
        if let Face::Embedded(e) = &self.face
            && !e.used.is_empty()
        {
            let at = font_base + font_objs.len();
            fonts.push(("F4".into(), at));
            font_objs.extend(embedded_objects(e, at));
        }
        let resources = fonts
            .iter()
            .map(|(n, o)| format!("/{n} {o} 0 R"))
            .collect::<String>();
        let info_at = font_base + font_objs.len();
        objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        let kids = (0..n_pages)
            .map(|i| format!("{} 0 R", first_page + 2 * i))
            .collect::<Vec<_>>()
            .join(" ");
        objs.push(
            format!(
                "<< /Type /Pages /Kids [{kids}] /Count {n_pages} /MediaBox [0 0 595.28 841.89] >>"
            )
            .into_bytes(),
        );
        for (i, content) in self.pages.iter().enumerate() {
            let contents = first_page + 2 * i + 1;
            objs.push(
                format!("<< /Type /Page /Parent 2 0 R /Resources << /Font << {resources} >> >> /Contents {contents} 0 R >>")
                    .into_bytes(),
            );
            objs.push(stream("", content.as_bytes()));
        }
        objs.extend(font_objs);
        let date = pycompat::datetime::local_strftime("%Y%m%d%H%M%S", now());
        objs.push(
            format!(
                "<< /Title {} /Creator {} /Producer (Fusion) /CreationDate (D:{date}) >>",
                text_string(&self.title),
                text_string(&self.creator)
            )
            .into_bytes(),
        );
        debug_assert_eq!(objs.len(), info_at);
        let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        let mut tail = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
        for o in offsets {
            let _ = writeln!(tail, "{o:010} 00000 n ");
        }
        let _ = write!(
            tail,
            "trailer\n<< /Size {} /Root 1 0 R /Info {info_at} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        );
        out.extend_from_slice(tail.as_bytes());
        out
    }
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

/// A stream object, deflated; `extra` goes into its dictionary.
fn stream(extra: &str, data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let packed = z
        .write_all(data)
        .and_then(|()| z.finish())
        .unwrap_or_default();
    let mut out = format!(
        "<< /Filter /FlateDecode /Length {}{extra} >>\nstream\n",
        packed.len()
    )
    .into_bytes();
    out.extend_from_slice(&packed);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A PDF text string: literal for printable ASCII, else UTF-16BE with its byte order mark.
fn text_string(s: &str) -> String {
    if s.chars().all(|c| (' '..='~').contains(&c)) {
        let esc = s
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        return format!("({esc})");
    }
    let mut hex = String::from("<FEFF");
    for u in s.encode_utf16() {
        let _ = write!(hex, "{u:04X}");
    }
    hex.push('>');
    hex
}

/// The objects of the embedded font, the first numbered `at`: Type0, CID font, descriptor, the
/// subset's file and its ToUnicode map.
fn embedded_objects(e: &Embedded, at: usize) -> Vec<Vec<u8>> {
    let sub = subsetter::subset(&e.data, 0, &e.remap).unwrap_or_default();
    let mut widths = String::new();
    let mut to_unicode = String::new();
    let mut pairs = 0;
    let mut entries = String::new();
    for (&cid, &(c, w)) in &e.used {
        let _ = write!(widths, "{cid} [{w}] ");
        let mut utf16 = String::new();
        let mut buf = [0u16; 2];
        for u in c.encode_utf16(&mut buf) {
            let _ = write!(utf16, "{u:04X}");
        }
        let _ = writeln!(entries, "<{cid:04X}> <{utf16}>");
        pairs += 1;
        if pairs == 100 {
            let _ = write!(to_unicode, "100 beginbfchar\n{entries}endbfchar\n");
            entries.clear();
            pairs = 0;
        }
    }
    if pairs > 0 {
        let _ = write!(to_unicode, "{pairs} beginbfchar\n{entries}endbfchar\n");
    }
    let cmap = format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n{to_unicode}endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend"
    );
    let name = "AAAAAA+Body";
    let (cid_type, file_key, file_extra) = if e.cff {
        (
            "CIDFontType0",
            "FontFile3",
            " /Subtype /OpenType".to_string(),
        )
    } else {
        (
            "CIDFontType2",
            "FontFile2",
            format!(" /Length1 {}", sub.len()),
        )
    };
    let gid_map = if e.cff { "" } else { " /CIDToGIDMap /Identity" };
    let [x0, y0, x1, y1] = e.bbox;
    vec![
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>",
            at + 1,
            at + 4
        )
        .into_bytes(),
        format!(
            "<< /Type /Font /Subtype /{cid_type} /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /DW {}{gid_map} /W [{widths}] >>",
            at + 2,
            e.missing
        )
        .into_bytes(),
        format!(
            "<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [{x0} {y0} {x1} {y1}] /ItalicAngle {} /Ascent {} /Descent {} /CapHeight {} /StemV {} /MissingWidth {} /{file_key} {} 0 R >>",
            e.italic_angle, e.ascent, e.descent, e.cap_height, e.stem_v, e.missing, at + 3
        )
        .into_bytes(),
        stream(&file_extra, &sub),
        stream("", cmap.as_bytes()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_at_spaces_and_within_long_words() {
        let mut p = Pdf::new(None);
        p.set_font(Style::Regular, 10.0);
        let w = p.text_width("aaaa ");
        assert_eq!(p.wrap("aaaa bbbb", w), vec!["aaaa", "bbbb"]);
        assert_eq!(p.wrap("aaaaaaaa", w), vec!["aaaa", "aaaa"]);
        assert_eq!(p.wrap("", w), vec![""]);
        p.add_page();
        p.multi_cell(0.0, 5.0, "one\ntwo\n");
        assert!((p.get_y() - (p.t_margin + 15.0)).abs() < 1e-9);
        let pdf = p.output();
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
    }
}
