//! Places (`meta.place`): a GPS fix from a resource's facts, named offline as "City, Region, Country" from the
//! embedded GeoNames table, and place names found in text (for `text.places` later). Ported from anytopdf's
//! `location/`; the fix comes from Fusion's facts (`image.meta`'s `latitude`/`longitude`, `meta.probe`'s QuickTime
//! `location` tags) instead of ExifTool's keys.

mod gazetteer;

pub use gazetteer::{ATTRIBUTION, Gazetteer, Mention, PlaceInfo, haversine_km};
use serde_json::{Map, Value, json};

/// A fix farther than this from every known town is named by its coordinates.
pub const MAX_PLACE_KM: f64 = 50.0;

/// A GPS fix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fix {
    pub latitude: f64,
    pub longitude: f64,
    pub altitude: Option<f64>,
}

/// Whether a fix is on the globe and isn't 0,0 ("null island", what cameras write without a fix).
pub fn plausible(latitude: f64, longitude: f64) -> bool {
    latitude.is_finite()
        && longitude.is_finite()
        && latitude.abs() <= 90.0
        && longitude.abs() <= 180.0
        && !(latitude == 0.0 && longitude == 0.0)
}

fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => parse_angle(s),
        _ => None,
    }
}

/// The fix in a resource's facts: `latitude` and `longitude` (numbers, or angles such as `33 deg 52' 0" S`),
/// a `gps` object with them, or an ISO 6709 `location` tag (QuickTime's, as ffprobe gives it in `tags`).
pub fn fix_of(facts: &Value) -> Option<Fix> {
    let pair = |m: &Value| {
        let lat = number(m.get("latitude").or_else(|| m.get("lat")))?;
        let lon = number(m.get("longitude").or_else(|| m.get("lon")))?;
        let alt = number(m.get("altitude").or_else(|| m.get("alt")));
        Some(Fix {
            latitude: lat,
            longitude: lon,
            altitude: alt,
        })
    };
    let iso = |m: &Value| {
        let tags = m.as_object()?;
        let mut keys: Vec<&String> = tags
            .keys()
            .filter(|k| {
                let k = k.to_ascii_lowercase();
                k == "location" || k.starts_with("location-") || k.ends_with("location.iso6709")
            })
            .collect();
        keys.sort();
        keys.into_iter().find_map(|k| {
            let (latitude, longitude, altitude) = parse_iso6709(tags.get(k)?.as_str()?)?;
            Some(Fix {
                latitude,
                longitude,
                altitude,
            })
        })
    };
    pair(facts)
        .or_else(|| facts.get("gps").and_then(pair))
        .or_else(|| iso(facts))
        .or_else(|| facts.get("tags").and_then(iso))
        .filter(|f| plausible(f.latitude, f.longitude))
}

fn round(v: f64, places: i32) -> f64 {
    let p = 10f64.powi(places);
    (v * p).round() / p
}

/// `33.8667° S, 151.2083° E`.
pub fn coordinates(latitude: f64, longitude: f64) -> String {
    format!(
        "{:.4}° {}, {:.4}° {}",
        latitude.abs(),
        if latitude < 0.0 { 'S' } else { 'N' },
        longitude.abs(),
        if longitude < 0.0 { 'W' } else { 'E' }
    )
}

/// The facts naming a fix: `place` ("City, Region, Country", or its coordinates when no town is within
/// [`MAX_PLACE_KM`]), `city`, `region`, `country`, `country_code`, `place_km` (how far the town is), and the fix.
pub fn facts(g: &Gazetteer, fix: Fix) -> Value {
    let mut out = Map::new();
    out.insert("latitude".into(), json!(round(fix.latitude, 6)));
    out.insert("longitude".into(), json!(round(fix.longitude, 6)));
    if let Some(a) = fix.altitude {
        out.insert("altitude".into(), json!(round(a, 1)));
    }
    match g.nearest(fix.latitude, fix.longitude) {
        Some((p, km)) if km <= MAX_PLACE_KM => {
            out.insert("place".into(), json!(p.display()));
            out.insert("city".into(), json!(p.name));
            if let Some(r) = &p.region {
                out.insert("region".into(), json!(r));
            }
            out.insert("country".into(), json!(p.country));
            out.insert("country_code".into(), json!(p.country_code));
            out.insert("place_km".into(), json!(round(km, 1)));
        }
        _ => {
            out.insert(
                "place".into(),
                json!(coordinates(fix.latitude, fix.longitude)),
            );
        }
    }
    out.insert("place_source".into(), json!(ATTRIBUTION));
    Value::Object(out)
}

fn negative_hemisphere(text: &str) -> bool {
    let t = text.trim();
    t.eq_ignore_ascii_case("s")
        || t.eq_ignore_ascii_case("w")
        || t.eq_ignore_ascii_case("south")
        || t.eq_ignore_ascii_case("west")
}

fn numbers(text: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut current = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() || (c == '.' && !current.contains('.')) {
            current.push(c);
        } else if !current.is_empty() {
            if let Ok(n) = current.parse() {
                out.push(n);
            }
            current.clear();
        }
    }
    out
}

/// An angle as text: `37 deg 23' 10.98" N`, `37.386 N`, `-122.08`, `37,23.18N`.
pub fn parse_angle(text: &str) -> Option<f64> {
    let text = text.trim();
    let nums = numbers(text);
    if nums.is_empty() || nums.len() > 3 {
        return None;
    }
    let (minutes, seconds) = (
        nums.get(1).copied().unwrap_or(0.0),
        nums.get(2).copied().unwrap_or(0.0),
    );
    if minutes >= 60.0 || seconds >= 60.0 {
        return None;
    }
    let magnitude = nums[0] + minutes / 60.0 + seconds / 3600.0;
    let hemisphere = text
        .rsplit(|c: char| !c.is_ascii_alphabetic())
        .find(|w| !w.is_empty())
        .filter(|w| !w.eq_ignore_ascii_case("deg"));
    let negative = text.starts_with('-') || hemisphere.is_some_and(negative_hemisphere);
    Some(if negative { -magnitude } else { magnitude })
}

/// An ISO 6709 point such as `+37.3861-122.0838+012.300/` (QuickTime's `location`). Degrees may also be written
/// as ±DDMM.MMMM or ±DDMMSS.SS.
pub fn parse_iso6709(text: &str) -> Option<(f64, f64, Option<f64>)> {
    let body = text.trim().trim_end_matches('/');
    let body = body.split("CRS").next().unwrap_or(body);
    let mut fields = Vec::new();
    let mut start = None;
    for (i, c) in body.char_indices() {
        if c == '+' || c == '-' {
            if let Some(s) = start {
                fields.push(&body[s..i]);
            }
            start = Some(i);
        } else if !(c.is_ascii_digit() || c == '.') {
            return None;
        }
    }
    fields.push(&body[start?..]);
    if !(2..=3).contains(&fields.len()) {
        return None;
    }
    let latitude = iso_component(fields[0], 2)?;
    let longitude = iso_component(fields[1], 3)?;
    let altitude = fields.get(2).and_then(|a| a.parse::<f64>().ok());
    Some((latitude, longitude, altitude))
}

fn iso_component(field: &str, degree_digits: usize) -> Option<f64> {
    let (sign, digits) = field.split_at(1);
    let sign = if sign == "-" { -1.0 } else { 1.0 };
    let int_len = digits.find('.').unwrap_or(digits.len());
    let value: f64 = digits.parse().ok()?;
    let degrees = match int_len.checked_sub(degree_digits)? {
        0 => value,
        2 => {
            let d = (value / 100.0).trunc();
            let m = value - d * 100.0;
            (m < 60.0).then_some(d + m / 60.0)?
        }
        4 => {
            let d = (value / 10_000.0).trunc();
            let m = ((value - d * 10_000.0) / 100.0).trunc();
            let s = value - d * 10_000.0 - m * 100.0;
            (m < 60.0 && s < 60.0).then_some(d + m / 60.0 + s / 3600.0)?
        }
        _ => return None,
    };
    Some(sign * degrees)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn angles_parse_with_their_hemisphere() {
        assert!(close(
            parse_angle("37 deg 23' 10.98\" N").unwrap(),
            37.386383
        ));
        assert!(close(
            parse_angle("122 deg 5' 1.86\" W").unwrap(),
            -122.083850
        ));
        assert!(close(parse_angle("-122.0838").unwrap(), -122.0838));
        assert_eq!(parse_angle("north"), None);
        assert_eq!(parse_angle("10 deg 75' 0\" N"), None);
    }

    #[test]
    fn iso6709_in_its_three_forms() {
        let (lat, lon, alt) = parse_iso6709("+37.3861-122.0838+012.300/").unwrap();
        assert!(close(lat, 37.3861) && close(lon, -122.0838) && alt == Some(12.3));
        let (lat, lon, alt) = parse_iso6709("+4030.5-07359.5/").unwrap();
        assert!(close(lat, 40.508333) && close(lon, -73.991667) && alt.is_none());
        let (lat, lon, _) = parse_iso6709("+403000-0735930CRSWGS_84/").unwrap();
        assert!(close(lat, 40.5) && close(lon, -73.991667));
        assert_eq!(parse_iso6709("Paris"), None);
        assert_eq!(parse_iso6709("+406000-0735930/"), None);
    }

    #[test]
    fn the_fix_comes_from_exif_facts_or_quicktime_tags() {
        let f = fix_of(&json!({"latitude": -33.8667, "longitude": 151.2083, "altitude": -4.0}))
            .unwrap();
        assert!(close(f.latitude, -33.8667) && f.altitude == Some(-4.0));
        let f = fix_of(&json!({"gps": {"lat": "33 deg 52' 0\" S", "lon": "151.2083"}})).unwrap();
        assert!(close(f.latitude, -33.866667));
        let f = fix_of(&json!({"duration": 3.0, "tags": {"com.apple.quicktime.location.iso6709": "+48.8566+002.3522/"}}))
            .unwrap();
        assert!(close(f.longitude, 2.3522));
        assert!(fix_of(&json!({"tags": {"location": "+00.0000+000.0000/"}})).is_none());
        assert!(fix_of(&json!({"camera_make": "Apple"})).is_none());
    }

    #[test]
    fn a_fix_is_named_offline_or_by_its_coordinates() {
        let g = Gazetteer::embedded().unwrap();
        let f = facts(
            g,
            Fix {
                latitude: -33.8688,
                longitude: 151.2093,
                altitude: None,
            },
        );
        assert_eq!(f["country_code"], "AU", "{f}");
        assert!(f["place"].as_str().unwrap().ends_with("Australia"), "{f}");
        assert!(f["place_km"].as_f64().unwrap() < 10.0, "{f}");
        assert_eq!(f["place_source"], ATTRIBUTION);
        // the middle of the Pacific: no town within 50 km
        let f = facts(
            g,
            Fix {
                latitude: -30.0,
                longitude: -140.0,
                altitude: Some(0.0),
            },
        );
        assert_eq!(f["place"], "30.0000° S, 140.0000° W");
        assert!(f.get("city").is_none());
    }
}
