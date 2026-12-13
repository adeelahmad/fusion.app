//! Barcodes and QR codes in a picture (`image.codes`), read with rxing (a port of ZXing, Apache-2.0): QR, Data
//! Matrix, Aztec, PDF417, MaxiCode and the 1D codes (EAN, UPC, Code 128, Code 39, ITF, Codabar).

use image::DynamicImage;
use serde::Serialize;

/// Longest side a picture is read at: big enough for a QR code across a desk, small enough to stay quick.
const READ_SIDE: u32 = 2400;

/// One code found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Code {
    /// What it says.
    pub text: String,
    /// `qr_code`, `ean_13`, `code_128`, ...
    pub format: String,
    /// Where it is: [x, y, w, h] in 0..1 of the picture (None for a code with no points).
    pub r#box: Option<[f64; 4]>,
}

impl Code {
    /// The code as a result item (ADR-044): the text as its label, the format as its kind.
    pub fn item(&self) -> serde_json::Value {
        let mut item = serde_json::json!({
            "label": self.format,
            "text": self.text,
            "format": self.format,
        });
        if let (Some(b), Some(m)) = (self.r#box, item.as_object_mut()) {
            m.insert("box".into(), serde_json::json!(b));
        }
        item
    }
}

/// Every code rxing finds in the picture, each once.
pub fn read(img: &DynamicImage) -> Vec<Code> {
    let small;
    let img = if img.width().max(img.height()) > READ_SIDE {
        small = img.resize(READ_SIDE, READ_SIDE, image::imageops::FilterType::Triangle);
        &small
    } else {
        img
    };
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let luma = img.to_luma8().into_raw();
    let found = rxing::helpers::detect_multiple_in_luma(luma, w, h).unwrap_or_default();
    let mut out: Vec<Code> = Vec::new();
    for r in found {
        let text = r.getText().to_string();
        let format = format_id(&format!("{:?}", r.getBarcodeFormat()));
        if out.iter().any(|c| c.text == text && c.format == format) {
            continue;
        }
        out.push(Code {
            r#box: bounds(r.getPoints(), w, h),
            text,
            format,
        });
    }
    out
}

/// `QR_CODE`, `qrcode` or `Qr Code` as `qr_code`.
fn format_id(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_string()
}

/// The box around a code's points, in 0..1; a 1D code's two points get some height.
fn bounds(points: &[rxing::Point], w: u32, h: u32) -> Option<[f64; 4]> {
    if points.is_empty() {
        return None;
    }
    let (w, h) = (f64::from(w), f64::from(h));
    let xs = points.iter().map(|p| f64::from(p.x));
    let ys = points.iter().map(|p| f64::from(p.y));
    let (x0, x1) = (
        xs.clone().fold(f64::MAX, f64::min),
        xs.fold(f64::MIN, f64::max),
    );
    let (mut y0, mut y1) = (
        ys.clone().fold(f64::MAX, f64::min),
        ys.fold(f64::MIN, f64::max),
    );
    if y1 - y0 < h * 0.01 {
        let pad = ((x1 - x0) * 0.15).max(h * 0.01);
        y0 -= pad;
        y1 += pad;
    }
    let clamp = |v: f64, max: f64| (v / max).clamp(0.0, 1.0);
    let (bx0, by0, bx1, by1) = (clamp(x0, w), clamp(y0, h), clamp(x1, w), clamp(y1, h));
    let round = |v: f64| (v * 10_000.0).round() / 10_000.0;
    Some([round(bx0), round(by0), round(bx1 - bx0), round(by1 - by0)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::code_image as drawn;
    use image::{GrayImage, Luma};
    use rxing::BarcodeFormat;

    #[test]
    fn reads_a_qr_code_and_says_where_it_is() {
        let img = drawn(
            "https://example.org/fusion",
            BarcodeFormat::QR_CODE,
            200,
            200,
            (600, 400),
            (300, 100),
        );
        let codes = read(&DynamicImage::ImageLuma8(img));
        assert_eq!(codes.len(), 1, "{codes:?}");
        assert_eq!(codes[0].text, "https://example.org/fusion");
        assert_eq!(codes[0].format, "qr_code");
        let b = codes[0].r#box.unwrap();
        assert!(b[0] > 0.45 && b[0] + b[2] < 0.9 && b[1] > 0.2, "{b:?}");
        let item = codes[0].item();
        assert_eq!(item["label"], "qr_code");
        assert_eq!(item["text"], "https://example.org/fusion");
    }

    #[test]
    fn reads_a_barcode_and_finds_nothing_in_a_blank_page() {
        let img = drawn(
            "FUSION-2026",
            BarcodeFormat::CODE_128,
            400,
            120,
            (600, 300),
            (100, 90),
        );
        let codes = read(&DynamicImage::ImageLuma8(img));
        assert_eq!(codes.len(), 1, "{codes:?}");
        assert_eq!(
            (codes[0].text.as_str(), codes[0].format.as_str()),
            ("FUSION-2026", "code_128")
        );
        assert!(codes[0].r#box.unwrap()[3] > 0.0);
        assert!(
            read(&DynamicImage::ImageLuma8(GrayImage::from_pixel(
                300,
                300,
                Luma([255])
            )))
            .is_empty()
        );
    }

    #[test]
    fn format_names_are_ids() {
        assert_eq!(format_id("QR_CODE"), "qr_code");
        assert_eq!(format_id("ean 13"), "ean_13");
        assert_eq!(format_id("Code 128"), "code_128");
    }
}
