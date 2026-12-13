//! What other apps wrote about a picture or video (P10, ADR-068): XMP inside the file (Lightroom, darktable,
//! digiKam, phones), an XMP sidecar next to it (`IMG_0001.xmp` or `IMG_0001.jpg.xmp`), and Google Takeout's JSON
//! (`IMG_0001.jpg.json`, `IMG_0001.jpg.supplemental-metadata.json` and its shortened forms). Titles, descriptions,
//! keywords, ratings, when it was taken, where, and the names of people tagged in it: only what a person or their
//! app wrote, never anything inferred.

use std::path::{Path, PathBuf};

use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Value as Json, json};

use crate::{Error, Result};

/// How far into a file embedded XMP is looked for (it sits near the start of a JPEG, PNG or TIFF).
pub const XMP_SCAN: usize = 4 * 1024 * 1024;

/// What was written about a picture.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Meta {
    pub title: String,
    pub description: String,
    pub keywords: Vec<String>,
    /// 0-5 stars; -1 rejected.
    pub rating: Option<i64>,
    /// When it was taken, as written (ISO 8601).
    pub taken: Option<String>,
    pub gps: Option<(f64, f64)>,
    /// A place as written (city, state, country, location).
    pub place: String,
    /// People tagged in it (face regions, Takeout's people).
    pub people: Vec<String>,
    /// Where each part came from: `xmp`, `xmp-sidecar`, `takeout`.
    pub from: Vec<String>,
}

fn push_unique(list: &mut Vec<String>, v: &str) {
    let v = v.trim();
    if !v.is_empty() && !list.iter().any(|x| x.eq_ignore_ascii_case(v)) {
        list.push(v.to_string());
    }
}

impl Meta {
    /// Nothing was written.
    pub fn is_empty(&self) -> bool {
        self.title.is_empty()
            && self.description.is_empty()
            && self.keywords.is_empty()
            && self.rating.is_none()
            && self.taken.is_none()
            && self.gps.is_none()
            && self.place.is_empty()
            && self.people.is_empty()
    }

    /// `other` where this has nothing (lists are joined).
    pub fn fill(&mut self, other: Meta) {
        if self.title.is_empty() {
            self.title = other.title;
        }
        if self.description.is_empty() {
            self.description = other.description;
        }
        for k in &other.keywords {
            push_unique(&mut self.keywords, k);
        }
        self.rating = self.rating.or(other.rating);
        self.taken = self.taken.take().or(other.taken);
        self.gps = self.gps.or(other.gps);
        if self.place.is_empty() {
            self.place = other.place;
        }
        for p in &other.people {
            push_unique(&mut self.people, p);
        }
        for f in &other.from {
            push_unique(&mut self.from, f);
        }
    }

    /// As facts: only what was written.
    pub fn facts(&self) -> Json {
        let mut m = serde_json::Map::new();
        if !self.title.is_empty() {
            m.insert("title".into(), json!(self.title));
        }
        if !self.description.is_empty() {
            m.insert("description".into(), json!(self.description));
        }
        if !self.keywords.is_empty() {
            m.insert("keywords".into(), json!(self.keywords));
        }
        if let Some(r) = self.rating {
            m.insert("rating".into(), json!(r));
        }
        if let Some(t) = &self.taken {
            m.insert("taken".into(), json!(t));
        }
        if let Some((lat, lon)) = self.gps {
            m.insert("latitude".into(), json!(lat));
            m.insert("longitude".into(), json!(lon));
        }
        if !self.place.is_empty() {
            m.insert("place".into(), json!(self.place));
        }
        if !self.people.is_empty() {
            m.insert("people".into(), json!(self.people));
        }
        m.insert("from".into(), json!(self.from));
        Json::Object(m)
    }

    /// As words to search by: title, description, keywords, place, people.
    pub fn words(&self) -> String {
        let mut lines = Vec::new();
        for s in [&self.title, &self.description] {
            if !s.is_empty() {
                lines.push(s.clone());
            }
        }
        if !self.keywords.is_empty() {
            lines.push(self.keywords.join(", "));
        }
        if !self.place.is_empty() {
            lines.push(self.place.clone());
        }
        if !self.people.is_empty() {
            lines.push(self.people.join(", "));
        }
        lines.join("\n")
    }
}

// ------------------------------------------------------------------------------------------------ XMP

/// The XMP packet in a file's bytes, if any.
pub fn embedded_xmp(bytes: &[u8]) -> Option<String> {
    let bytes = &bytes[..bytes.len().min(XMP_SCAN)];
    let start = find(bytes, b"<x:xmpmeta")?;
    let end = find(&bytes[start..], b"</x:xmpmeta>")? + start + b"</x:xmpmeta>".len();
    String::from_utf8(bytes[start..end].to_vec()).ok()
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// An XMP coordinate (`37,48.5N`, `37,48,30N` or a plain signed decimal) in degrees.
pub fn xmp_coordinate(v: &str) -> Option<f64> {
    let v = v.trim();
    if let Ok(d) = v.parse::<f64>() {
        return Some(d);
    }
    let last = v.chars().last()?;
    let sign = match last.to_ascii_uppercase() {
        'N' | 'E' => 1.0,
        'S' | 'W' => -1.0,
        _ => return None,
    };
    let body = &v[..v.len() - last.len_utf8()];
    let parts: Vec<f64> = body
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<std::result::Result<_, _>>()
        .ok()?;
    let deg = match parts.as_slice() {
        [d] => *d,
        [d, m] => d + m / 60.0,
        [d, m, s] => d + m / 60.0 + s / 3600.0,
        _ => return None,
    };
    Some(sign * deg)
}

/// The property a value belongs to (`dc:title`, ...), with what it is.
fn apply(
    meta: &mut Meta,
    prop: &str,
    value: &str,
    gps: &mut (Option<f64>, Option<f64>),
    place: &mut Vec<String>,
) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    match prop {
        "dc:title" if meta.title.is_empty() => meta.title = value.to_string(),
        "dc:description" | "exif:UserComment" if meta.description.is_empty() => {
            meta.description = value.to_string();
        }
        "dc:subject" => push_unique(&mut meta.keywords, value),
        "xmp:Rating" => meta.rating = value.parse::<f64>().ok().map(|r| r.round() as i64),
        "photoshop:DateCreated" | "exif:DateTimeOriginal" | "xmp:CreateDate"
            if meta.taken.is_none() =>
        {
            meta.taken = Some(value.to_string());
        }
        "exif:GPSLatitude" => gps.0 = xmp_coordinate(value),
        "exif:GPSLongitude" => gps.1 = xmp_coordinate(value),
        "Iptc4xmpCore:Location"
        | "photoshop:City"
        | "photoshop:State"
        | "photoshop:Country"
        | "Iptc4xmpCore:CountryName" => push_unique(place, value),
        "mwg-rs:Name" | "MPReg:PersonDisplayName" | "Iptc4xmpExt:PersonInImage" => {
            push_unique(&mut meta.people, value);
        }
        _ => {}
    }
}

/// The containers a value sits in, which name no property of their own.
fn container(name: &str) -> bool {
    matches!(
        name,
        "rdf:Alt" | "rdf:Bag" | "rdf:Seq" | "rdf:li" | "rdf:Description" | "rdf:RDF" | "x:xmpmeta"
    )
}

/// What an XMP packet says.
pub fn parse_xmp(text: &str) -> Result<Meta> {
    let mut meta = Meta::default();
    let mut gps = (None, None);
    let mut place = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut reader = Reader::from_str(text);
    let mut buf = String::new();
    // the text gathered since the last tag goes to the nearest property it sits in
    let flush = |buf: &mut String,
                 stack: &[String],
                 meta: &mut Meta,
                 gps: &mut (Option<f64>, Option<f64>),
                 place: &mut Vec<String>| {
        if !buf.trim().is_empty()
            && let Some(prop) = stack.iter().rev().find(|n| !container(n))
        {
            apply(meta, prop, buf, gps, place);
        }
        buf.clear();
    };
    loop {
        let ev = reader
            .read_event()
            .map_err(|e| Error::unreadable(format!("the XMP couldn't be read: {e}")))?;
        match ev {
            Event::Start(e) => {
                flush(&mut buf, &stack, &mut meta, &mut gps, &mut place);
                attributes(&e, &mut meta, &mut gps, &mut place);
                stack.push(String::from_utf8_lossy(e.name().as_ref().as_bytes()).into_owned());
            }
            Event::Empty(e) => {
                flush(&mut buf, &stack, &mut meta, &mut gps, &mut place);
                attributes(&e, &mut meta, &mut gps, &mut place);
            }
            Event::End(_) => {
                flush(&mut buf, &stack, &mut meta, &mut gps, &mut place);
                stack.pop();
            }
            Event::Text(t) => buf.push_str(&t.xml10_content()),
            Event::CData(t) => buf.push_str(&t),
            Event::GeneralRef(r) => match r.resolve_char_ref() {
                Ok(Some(c)) => buf.push(c),
                _ => buf.push_str(match &*r.xml10_content() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    _ => "",
                }),
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if let (Some(lat), Some(lon)) = gps {
        meta.gps = Some((lat, lon));
    }
    meta.place = place.join(", ");
    Ok(meta)
}

fn attributes(
    e: &quick_xml::events::BytesStart<'_>,
    meta: &mut Meta,
    gps: &mut (Option<f64>, Option<f64>),
    place: &mut Vec<String>,
) {
    for a in e.attributes().flatten() {
        let key = String::from_utf8_lossy(a.key.as_ref().as_bytes()).into_owned();
        if let Ok(v) = a.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
            apply(meta, &key, &v, gps, place);
        }
    }
}

// ------------------------------------------------------------------------------------------------ Takeout

/// What Google Takeout's JSON for a picture says.
pub fn parse_takeout(text: &str) -> Result<Meta> {
    let v: Json = serde_json::from_str(text)
        .map_err(|e| Error::unreadable(format!("the Takeout file isn't JSON: {e}")))?;
    let s = |k: &str| {
        v.get(k)
            .and_then(Json::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let mut meta = Meta {
        title: s("title"),
        description: s("description"),
        ..Meta::default()
    };
    if let Some(ts) = v.pointer("/photoTakenTime/timestamp").and_then(|t| {
        t.as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| t.as_i64())
    }) {
        meta.taken = iso_utc(ts);
    }
    for key in ["geoData", "geoDataExif"] {
        let lat = v
            .pointer(&format!("/{key}/latitude"))
            .and_then(Json::as_f64);
        let lon = v
            .pointer(&format!("/{key}/longitude"))
            .and_then(Json::as_f64);
        if let (Some(lat), Some(lon)) = (lat, lon)
            && (lat != 0.0 || lon != 0.0)
        {
            meta.gps = Some((lat, lon));
            break;
        }
    }
    for p in v
        .get("people")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(n) = p.get("name").and_then(Json::as_str) {
            push_unique(&mut meta.people, n);
        }
    }
    if v.get("favorited").and_then(Json::as_bool) == Some(true) {
        meta.rating = Some(5);
    }
    // Takeout's title is often just the file name
    if meta.title.contains('.') && !meta.title.contains(' ') {
        meta.title.clear();
    }
    Ok(meta)
}

/// Seconds since 1970 as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn iso_utc(secs: i64) -> Option<String> {
    if secs <= 0 {
        return None;
    }
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil from days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    Some(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    ))
}

// ------------------------------------------------------------------------------------------------ files

/// The sidecars next to a file that may be about it: XMP first, then Takeout's JSON.
pub fn sidecars(path: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return (Vec::new(), Vec::new());
    };
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    // matched against the folder's own names, any case: on a case-insensitive disk (macOS, Windows) `IMG.xmp` and
    // `IMG.XMP` are one file, so asking for each by name would find it twice
    let names: Vec<String> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut xmp = Vec::new();
    for cand in [format!("{stem}.xmp"), format!("{name}.xmp")] {
        for n in names.iter().filter(|n| n.eq_ignore_ascii_case(&cand)) {
            let p = dir.join(n);
            if !xmp.contains(&p) {
                xmp.push(p);
            }
        }
    }
    let mut takeout = Vec::new();
    // Takeout names it `<name>.json` or `<name>.supplemental-metadata.json`, cut to 51 characters with the end kept
    let lower = name.to_lowercase();
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let Some(n) = p.file_name().and_then(|n| n.to_str()) else {
                    return false;
                };
                let n = n.to_lowercase();
                n.ends_with(".json")
                    && n != lower
                    && (n.starts_with(&format!("{lower}."))
                        || n == format!("{}.json", stem.to_lowercase())
                        || (lower.len() > 40 && n.starts_with(&lower[..40.min(lower.len())])))
            })
            .collect();
        found.sort();
        takeout = found;
    }
    (xmp, takeout)
}

/// Everything written about the file at `path`: its own XMP, then XMP sidecars, then Takeout's JSON, each filling
/// what the ones before left empty. A sidecar that can't be read is skipped.
pub fn read(path: &Path) -> Result<Meta> {
    let mut meta = Meta::default();
    let head = {
        use std::io::Read;
        let mut buf = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(XMP_SCAN as u64).read_to_end(&mut buf))
            .map_err(|e| Error::io(format!("{} couldn't be read: {e}", path.display())))?;
        buf
    };
    if let Some(x) = embedded_xmp(&head)
        && let Ok(mut m) = parse_xmp(&x)
        && !m.is_empty()
    {
        m.from.push("xmp".into());
        meta.fill(m);
    }
    let (xmps, jsons) = sidecars(path);
    for p in xmps {
        if let Ok(text) = std::fs::read_to_string(&p)
            && let Ok(mut m) = parse_xmp(&text)
            && !m.is_empty()
        {
            m.from.push("xmp-sidecar".into());
            // a sidecar is newer than what is inside the file: it wins
            m.fill(std::mem::take(&mut meta));
            meta = m;
        }
    }
    for p in jsons {
        if let Ok(text) = std::fs::read_to_string(&p)
            && let Ok(mut m) = parse_takeout(&text)
            && !m.is_empty()
        {
            m.from.push("takeout".into());
            meta.fill(m);
        }
    }
    Ok(meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIGHTROOM: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmp:Rating="4" photoshop:City="Melbourne" photoshop:Country="Australia"
    exif:GPSLatitude="37,48.6S" exif:GPSLongitude="144,57.75E" photoshop:DateCreated="2026-11-02T09:15:30+11:00">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Beach day</rdf:li></rdf:Alt></dc:title>
   <dc:description><rdf:Alt><rdf:li xml:lang="x-default">Sun &amp; sand at St Kilda</rdf:li></rdf:Alt></dc:description>
   <dc:subject><rdf:Bag><rdf:li>beach</rdf:li><rdf:li>summer</rdf:li><rdf:li>Beach</rdf:li></rdf:Bag></dc:subject>
   <mwg-rs:Regions rdf:parseType="Resource">
    <mwg-rs:RegionList><rdf:Bag>
     <rdf:li><rdf:Description mwg-rs:Name="Ali Khan" mwg-rs:Type="Face"/></rdf:li>
     <rdf:li><rdf:Description><mwg-rs:Name>Sara Ahmed</mwg-rs:Name></rdf:Description></rdf:li>
    </rdf:Bag></mwg-rs:RegionList>
   </mwg-rs:Regions>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    #[test]
    fn lightroom_xmp_is_read() {
        let m = parse_xmp(LIGHTROOM).unwrap();
        assert_eq!(m.title, "Beach day");
        assert_eq!(m.description, "Sun & sand at St Kilda");
        assert_eq!(m.keywords, ["beach", "summer"]);
        assert_eq!(m.rating, Some(4));
        assert_eq!(m.taken.as_deref(), Some("2026-11-02T09:15:30+11:00"));
        let (lat, lon) = m.gps.unwrap();
        assert!(
            (lat + 37.81).abs() < 1e-9 && (lon - 144.9625).abs() < 1e-9,
            "{lat} {lon}"
        );
        assert_eq!(m.place, "Melbourne, Australia");
        assert_eq!(m.people, ["Ali Khan", "Sara Ahmed"]);
        // inside a JPEG's bytes
        let mut bytes = b"\xff\xd8\xff\xe1\x00\x10http://ns.adobe.com/xap/1.0/\x00".to_vec();
        bytes.extend_from_slice(LIGHTROOM.as_bytes());
        bytes.extend_from_slice(b"\xff\xd9");
        assert_eq!(embedded_xmp(&bytes).as_deref(), Some(LIGHTROOM));
        assert!(embedded_xmp(b"no xmp here").is_none());
    }

    #[test]
    fn takeout_json_is_read() {
        let m = parse_takeout(
            r#"{"title": "IMG_0001.jpg", "description": "Launch day with the team",
                "photoTakenTime": {"timestamp": "1764670530", "formatted": "..."},
                "geoData": {"latitude": 0.0, "longitude": 0.0},
                "geoDataExif": {"latitude": 31.5204, "longitude": 74.3587},
                "people": [{"name": "Ali Khan"}, {"name": "ali khan"}], "favorited": true}"#,
        )
        .unwrap();
        assert_eq!(m.title, "", "a file name isn't a title");
        assert_eq!(m.description, "Launch day with the team");
        assert_eq!(m.taken.as_deref(), Some("2025-12-02T10:15:30Z"));
        assert_eq!(m.gps, Some((31.5204, 74.3587)));
        assert_eq!(m.people, ["Ali Khan"]);
        assert_eq!(m.rating, Some(5));
        assert!(parse_takeout("not json").is_err());
        assert_eq!(iso_utc(0), None);
        assert_eq!(
            iso_utc(951_782_400).as_deref(),
            Some("2000-02-29T00:00:00Z")
        );
    }

    #[test]
    fn coordinates_in_every_xmp_form() {
        assert_eq!(xmp_coordinate("-37.81"), Some(-37.81));
        assert_eq!(xmp_coordinate("37,30N"), Some(37.5));
        assert_eq!(xmp_coordinate("37,30,36W"), Some(-37.51));
        assert_eq!(xmp_coordinate("north"), None);
    }

    #[test]
    fn sidecars_are_found_and_the_xmp_sidecar_wins() {
        let dir = std::env::temp_dir().join(format!("fusion-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("IMG_0001.jpg");
        let mut bytes = b"\xff\xd8".to_vec();
        bytes.extend_from_slice(LIGHTROOM.as_bytes());
        std::fs::write(&photo, &bytes).unwrap();
        std::fs::write(
            dir.join("IMG_0001.xmp"),
            LIGHTROOM.replace("Beach day", "Best beach day"),
        )
        .unwrap();
        std::fs::write(
            dir.join("IMG_0001.jpg.supplemental-metadata.json"),
            r#"{"title": "IMG_0001.jpg", "people": [{"name": "Omar"}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("other.json"), "{}").unwrap();
        let (x, j) = sidecars(&photo);
        assert_eq!((x.len(), j.len()), (1, 1), "{x:?} {j:?}");
        let m = read(&photo).unwrap();
        assert_eq!(m.title, "Best beach day");
        assert_eq!(m.people, ["Ali Khan", "Sara Ahmed", "Omar"]);
        assert_eq!(m.from, ["xmp-sidecar", "xmp", "takeout"]);
        assert!(m.words().contains("beach, summer"));
        assert_eq!(m.facts()["rating"], 4);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
