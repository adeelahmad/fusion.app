//! Pictures for tests, here and in the crates that use these nodes (feature `fixtures`): EXIF blocks, JPEGs
//! carrying them, codes drawn by rxing's writer, and a photo with all of it.
#![cfg_attr(
    not(test),
    expect(
        clippy::unwrap_used,
        reason = "test fixtures: a failure here is a broken test"
    )
)]

use exif::experimental::Writer;
use exif::{Field, In, Rational, Tag, Value};
use image::{DynamicImage, GrayImage, Luma, Rgb, RgbImage};
use rxing::{BarcodeFormat, Writer as _};

pub fn ascii(tag: Tag, s: &str) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![s.as_bytes().to_vec()]),
    }
}

pub fn rationals(tag: Tag, v: &[(u32, u32)]) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Rational(
            v.iter()
                .map(|&(num, denom)| Rational { num, denom })
                .collect(),
        ),
    }
}

pub fn short(tag: Tag, v: u16) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Short(vec![v]),
    }
}

pub fn tiff_of(fields: &[Field]) -> Vec<u8> {
    let mut w = Writer::new();
    for f in fields {
        w.push_field(f);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    w.write(&mut out, false).unwrap();
    out.into_inner()
}

/// EXIF saying "rotate 90 degrees clockwise" (orientation 6).
pub fn orientation_6() -> Vec<u8> {
    tiff_of(&[short(Tag::Orientation, 6)])
}

/// A photo's EXIF: camera, time, exposure and a GPS fix in Sydney.
pub fn sydney() -> Vec<u8> {
    tiff_of(&[
        ascii(Tag::Make, "Apple"),
        ascii(Tag::Model, "iPhone 15 Pro"),
        ascii(Tag::DateTimeOriginal, "2026:11:02 09:15:30"),
        ascii(Tag::OffsetTimeOriginal, "+11:00"),
        rationals(Tag::ExposureTime, &[(1, 125)]),
        rationals(Tag::FNumber, &[(178, 100)]),
        short(Tag::PhotographicSensitivity, 64),
        short(Tag::Flash, 16),
        ascii(Tag::GPSLatitudeRef, "S"),
        rationals(Tag::GPSLatitude, &[(33, 1), (52, 1), (0, 1)]),
        ascii(Tag::GPSLongitudeRef, "E"),
        rationals(Tag::GPSLongitude, &[(151, 1), (12, 1), (30, 1)]),
        rationals(Tag::GPSAltitude, &[(4, 1)]),
        Field {
            tag: Tag::GPSAltitudeRef,
            ifd_num: In::PRIMARY,
            value: Value::Byte(vec![1]),
        },
    ])
}

/// A JPEG with this EXIF (TIFF bytes) put in as its APP1 segment.
pub fn with_exif(jpeg: &[u8], tiff: &[u8]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    let len = u16::try_from(2 + 6 + tiff.len()).unwrap();
    out.extend([0xff, 0xe1]);
    out.extend(len.to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(tiff);
    out.extend(&jpeg[2..]);
    out
}

/// A code drawn by rxing's writer (`w`x`h` pixels) on a white page of `page` size, its top left at `at`.
pub fn code_image(
    text: &str,
    format: BarcodeFormat,
    w: i32,
    h: i32,
    page: (u32, u32),
    at: (u32, u32),
) -> GrayImage {
    let matrix = rxing::MultiFormatWriter
        .encode(text, &format, w, h)
        .unwrap();
    let mut img = GrayImage::from_pixel(page.0, page.1, Luma([255]));
    for y in 0..matrix.getHeight() {
        for x in 0..matrix.getWidth() {
            if matrix.get(x, y) {
                img.put_pixel(at.0 + x, at.1 + y, Luma([0]));
            }
        }
    }
    img
}

/// A phone photo: 800x600, mostly red, a QR code saying `https://example.org/fusion` on a white card, and EXIF
/// (an iPhone, 2 Nov 2026, a GPS fix in Sydney).
pub fn photo_jpeg() -> Vec<u8> {
    let code = code_image(
        "https://example.org/fusion",
        BarcodeFormat::QR_CODE,
        220,
        220,
        (240, 240),
        (10, 10),
    );
    let img = RgbImage::from_fn(800, 600, |x, y| {
        if (520..760).contains(&x) && (60..300).contains(&y) {
            let v = code.get_pixel(x - 520, y - 60)[0];
            Rgb([v, v, v])
        } else {
            Rgb([220, 30, 30])
        }
    });
    let mut jpeg = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    with_exif(&jpeg, &sydney())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_photo_has_its_colour_code_and_exif() {
        let jpeg = super::photo_jpeg();
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!(crate::colors::dominant_colors(&img)[0].family, "red");
        let codes = crate::codes::read(&img);
        assert_eq!(codes.len(), 1, "{codes:?}");
        assert_eq!(codes[0].text, "https://example.org/fusion");
        let tiff = jpeg[12..].to_vec();
        let facts = crate::exif::read_raw(tiff).unwrap();
        assert_eq!(facts["camera_make"], "Apple");
    }
}
