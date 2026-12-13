//! A picture's EXIF as facts (`image.meta`): camera, lens, exposure, when it was taken, its size and GPS fix. Read
//! with kamadak-exif (BSD-2-Clause) from JPEG, TIFF (and TIFF-based RAW), HEIF/HEIC, PNG and WebP.
//!
//! The fact names: `camera_make`, `camera_model`, `lens`, `software`, `taken` (ISO 8601, with its offset when the
//! camera wrote one), `orientation` (1..8), `width`, `height`, `iso`, `exposure` ("1/125"), `exposure_s`,
//! `f_number`, `focal_length_mm`, `focal_length_35mm`, `flash` (fired), `artist`, `copyright`, `description`, and
//! `latitude`, `longitude`, `altitude` (metres; below sea level negative) when there is a GPS fix.

use std::io::BufReader;
use std::path::Path;

use exif::{Exif, Field, In, Tag, Value};
use serde_json::{Map, Value as Json, json};

use crate::{Error, Result};

/// The EXIF of a file as facts (None: it has no EXIF).
pub fn read(path: &Path) -> Result<Option<Json>> {
    let file = std::fs::File::open(path)
        .map_err(|e| Error::io(format!("can't open {}: {e}", path.display())))?;
    match exif::Reader::new().read_from_container(&mut BufReader::new(file)) {
        Ok(exif) => Ok(Some(facts(&exif))),
        Err(exif::Error::NotFound(_) | exif::Error::BlankValue(_)) => Ok(None),
        Err(exif::Error::Io(e)) => Err(Error::io(format!("can't read {}: {e}", path.display()))),
        // (a file that isn't one of the containers, or damaged EXIF: no facts, not a failure)
        Err(_) => Ok(None),
    }
}

/// The facts of raw EXIF (a TIFF structure, as in a JPEG's APP1 after "Exif\0\0").
pub fn read_raw(data: Vec<u8>) -> Option<Json> {
    exif::Reader::new().read_raw(data).ok().map(|e| facts(&e))
}

fn field(exif: &Exif, tag: Tag) -> Option<&Field> {
    exif.get_field(tag, In::PRIMARY)
}

fn text(exif: &Exif, tag: Tag) -> Option<String> {
    match &field(exif, tag)?.value {
        Value::Ascii(parts) => {
            let s = parts
                .iter()
                .map(|p| {
                    String::from_utf8_lossy(p)
                        .trim_matches(char::from(0))
                        .trim()
                        .to_string()
                })
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

fn uint(exif: &Exif, tag: Tag) -> Option<u32> {
    field(exif, tag)?.value.get_uint(0)
}

fn rational(exif: &Exif, tag: Tag) -> Option<f64> {
    match &field(exif, tag)?.value {
        Value::Rational(v) => v.first().filter(|r| r.denom != 0).map(|r| r.to_f64()),
        Value::SRational(v) => v.first().filter(|r| r.denom != 0).map(|r| r.to_f64()),
        _ => None,
    }
}

fn round(v: f64, places: i32) -> f64 {
    let p = 10f64.powi(places);
    (v * p).round() / p
}

/// `2024:05:01 13:45:10` (and an offset `+10:00`) as `2024-05-01T13:45:10+10:00`.
fn when(exif: &Exif, tag: Tag, offset: Tag) -> Option<String> {
    let t = text(exif, tag)?;
    let (date, time) = t.split_once(' ')?;
    let date = date.replace(':', "-");
    if date.len() != 10 || date.starts_with("0000") || time.len() < 8 {
        return None;
    }
    let off =
        text(exif, offset).filter(|o| o.len() == 6 && (o.starts_with('+') || o.starts_with('-')));
    Some(format!("{date}T{}{}", &time[..8], off.unwrap_or_default()))
}

/// Degrees, minutes and seconds (and a reference letter) as signed degrees.
fn coordinate(exif: &Exif, tag: Tag, reference: Tag, negative: u8) -> Option<f64> {
    let Value::Rational(parts) = &field(exif, tag)?.value else {
        return None;
    };
    if parts.iter().any(|r| r.denom == 0) {
        return None;
    }
    let v = parts.first()?.to_f64()
        + parts.get(1).map_or(0.0, |r| r.to_f64() / 60.0)
        + parts.get(2).map_or(0.0, |r| r.to_f64() / 3600.0);
    let neg = match &field(exif, reference).map(|f| &f.value) {
        Some(Value::Ascii(r)) => r
            .first()
            .and_then(|s| s.first())
            .is_some_and(|c| c.eq_ignore_ascii_case(&negative)),
        _ => false,
    };
    Some(if neg { -v } else { v })
}

/// The facts of an EXIF block.
pub fn facts(exif: &Exif) -> Json {
    let mut out = Map::new();
    let mut put = |k: &str, v: Option<Json>| {
        if let Some(v) = v {
            out.insert(k.to_string(), v);
        }
    };
    put("camera_make", text(exif, Tag::Make).map(Json::from));
    put("camera_model", text(exif, Tag::Model).map(Json::from));
    put("lens", text(exif, Tag::LensModel).map(Json::from));
    put("software", text(exif, Tag::Software).map(Json::from));
    put(
        "taken",
        when(exif, Tag::DateTimeOriginal, Tag::OffsetTimeOriginal)
            .or_else(|| when(exif, Tag::DateTimeDigitized, Tag::OffsetTimeDigitized))
            .or_else(|| when(exif, Tag::DateTime, Tag::OffsetTime))
            .map(Json::from),
    );
    put(
        "orientation",
        uint(exif, Tag::Orientation)
            .filter(|o| (1..=8).contains(o))
            .map(Json::from),
    );
    put(
        "width",
        uint(exif, Tag::PixelXDimension)
            .filter(|v| *v > 0)
            .map(Json::from),
    );
    put(
        "height",
        uint(exif, Tag::PixelYDimension)
            .filter(|v| *v > 0)
            .map(Json::from),
    );
    put(
        "iso",
        uint(exif, Tag::PhotographicSensitivity).map(Json::from),
    );
    if let Some(s) = rational(exif, Tag::ExposureTime).filter(|s| *s > 0.0) {
        let shown = if s < 1.0 {
            format!("1/{}", (1.0 / s).round())
        } else {
            format!("{}", round(s, 1))
        };
        put("exposure", Some(Json::from(shown)));
        put("exposure_s", Some(json!(round(s, 6))));
    }
    put(
        "f_number",
        rational(exif, Tag::FNumber).map(|v| json!(round(v, 1))),
    );
    put(
        "focal_length_mm",
        rational(exif, Tag::FocalLength).map(|v| json!(round(v, 1))),
    );
    put(
        "focal_length_35mm",
        uint(exif, Tag::FocalLengthIn35mmFilm)
            .filter(|v| *v > 0)
            .map(Json::from),
    );
    put(
        "flash",
        uint(exif, Tag::Flash).map(|v| Json::Bool(v & 1 == 1)),
    );
    put("artist", text(exif, Tag::Artist).map(Json::from));
    put("copyright", text(exif, Tag::Copyright).map(Json::from));
    put(
        "description",
        text(exif, Tag::ImageDescription).map(Json::from),
    );
    let lat = coordinate(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, b'S');
    let lon = coordinate(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, b'W');
    if let (Some(lat), Some(lon)) = (lat, lon)
        && crate::place::plausible(lat, lon)
    {
        put("latitude", Some(json!(round(lat, 6))));
        put("longitude", Some(json!(round(lon, 6))));
        if let Some(alt) = rational(exif, Tag::GPSAltitude) {
            let below = uint(exif, Tag::GPSAltitudeRef) == Some(1);
            put(
                "altitude",
                Some(json!(round(if below { -alt } else { alt }, 1))),
            );
        }
    }
    Json::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{ascii, rationals, sydney, tiff_of, with_exif};

    #[test]
    fn a_photos_exif_becomes_facts() {
        let f = read_raw(sydney()).unwrap();
        assert_eq!(f["camera_make"], "Apple");
        assert_eq!(f["camera_model"], "iPhone 15 Pro");
        assert_eq!(f["taken"], "2026-11-02T09:15:30+11:00");
        assert_eq!(f["exposure"], "1/125");
        assert_eq!(f["f_number"], 1.8);
        assert_eq!(f["iso"], 64);
        assert_eq!(f["flash"], false);
        assert!(
            (f["latitude"].as_f64().unwrap() + 33.866667).abs() < 1e-5,
            "{f}"
        );
        assert!(
            (f["longitude"].as_f64().unwrap() - 151.208333).abs() < 1e-5,
            "{f}"
        );
        assert_eq!(f["altitude"], -4.0);
    }

    #[test]
    fn exif_is_read_from_a_jpeg_and_a_file_without_it_has_none() {
        let dir = crate::decode::tests::scratch("exif");
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let plain = dir.join("plain.jpg");
        std::fs::write(&plain, &jpeg).unwrap();
        assert_eq!(read(&plain).unwrap(), None);
        let tagged = dir.join("tagged.jpg");
        std::fs::write(&tagged, with_exif(&jpeg, &sydney())).unwrap();
        let f = read(&tagged).unwrap().unwrap();
        assert_eq!(f["camera_model"], "iPhone 15 Pro");
        let words = dir.join("words.txt");
        std::fs::write(&words, "hello").unwrap();
        assert_eq!(read(&words).unwrap(), None);
        assert_eq!(
            read(&dir.join("gone.jpg")).err().map(|e| e.kind),
            Some(crate::ErrorKind::Io)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn null_island_and_blank_times_are_left_out() {
        let f = read_raw(tiff_of(&[
            ascii(Tag::DateTimeOriginal, "0000:00:00 00:00:00"),
            ascii(Tag::GPSLatitudeRef, "N"),
            rationals(Tag::GPSLatitude, &[(0, 1), (0, 1), (0, 1)]),
            ascii(Tag::GPSLongitudeRef, "E"),
            rationals(Tag::GPSLongitude, &[(0, 1), (0, 1), (0, 1)]),
        ]))
        .unwrap();
        assert!(
            f.get("taken").is_none() && f.get("latitude").is_none(),
            "{f}"
        );
    }
}
