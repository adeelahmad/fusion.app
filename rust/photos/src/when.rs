//! When a picture or video was taken: from Apple's lists, from a picture's EXIF, from a video's own header.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Days since 1970 of a date (Howard Hinnant's algorithm).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Seconds since 1970, or None for a day or time that can't be.
pub fn secs(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> Option<i64> {
    let ok = (1..=9999).contains(&y)
        && (1..=12).contains(&mo)
        && (1..=31).contains(&d)
        && (0..24).contains(&h)
        && (0..60).contains(&mi)
        && (0..=60).contains(&s);
    let at = days(y, mo, d);
    // (31 February would come back as a day in March)
    (ok && civil(at).1 == mo).then(|| at * 86_400 + h * 3600 + mi * 60 + s)
}

/// The year, month and day of a number of days since 1970.
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        yoe + era * 400 + i64::from(m <= 2),
        m,
        doy - (153 * mp + 2) / 5 + 1,
    )
}

/// `2016-10-08T17:54:00Z`.
pub fn iso(at: i64) -> String {
    let (y, m, d) = civil(at.div_euclid(86_400));
    let r = at.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        r / 3600,
        r % 3600 / 60,
        r % 60
    )
}

/// The year and the month it's filed under.
pub fn month(at: i64) -> (i64, i64) {
    let (y, m, _) = civil(at.div_euclid(86_400));
    (y, m)
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// A date from Apple's lists, in GMT: `Saturday October 8,2016 5:54 PM GMT`, and the ISO forms.
pub fn apple(text: &str) -> Option<i64> {
    let words: Vec<String> = text
        .split(|c: char| !(c.is_alphanumeric() || c == ':'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let month = words.iter().find_map(|w| {
        (w.chars().count() >= 3)
            .then(|| MONTHS.iter().position(|m| w.starts_with(m)))
            .flatten()
            .map(|i| i as i64 + 1)
    });
    let Some(month) = month else {
        return iso_date(text);
    };
    let numbers: Vec<i64> = words.iter().filter_map(|w| w.parse().ok()).collect();
    let year = *numbers.iter().find(|n| **n > 1000)?;
    let day = *numbers.iter().find(|n| (1..=31).contains(*n))?;
    let clock = words.iter().find(|w| w.contains(':'));
    let mut parts = clock
        .map(|c| c.split(':').filter_map(|p| p.parse::<i64>().ok()))
        .into_iter()
        .flatten();
    let (mut h, m, s) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    if words.iter().any(|w| w == "pm") && h < 12 {
        h += 12;
    } else if words.iter().any(|w| w == "am") && h == 12 {
        h = 0;
    }
    secs(year, month, day, h, m, s)
}

/// `2016-10-08T17:54:00+10:00`, `2016-10-08 17:54:00 +0000`, `2016:10:08 17:54:00`; with no offset, as it is.
pub fn iso_date(text: &str) -> Option<i64> {
    let t = text.trim();
    let digits = |r: std::ops::Range<usize>| -> Option<i64> { t.get(r)?.parse().ok() };
    let (y, mo, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (h, mi) = (
        digits(11..13).unwrap_or(0),
        digits(14..16).unwrap_or_default(),
    );
    let s = digits(17..19).unwrap_or(0);
    let mut off = 0;
    if let Some(rest) = t.get(19..) {
        let rest = rest
            .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit())
            .trim();
        if let Some(sign) = rest.chars().next().filter(|c| matches!(c, '+' | '-')) {
            let n: String = rest[1..].chars().filter(char::is_ascii_digit).collect();
            let n: i64 = n.get(..4).and_then(|n| n.parse().ok()).unwrap_or(0);
            off = (n / 100 * 3600 + n % 100 * 60) * if sign == '-' { -1 } else { 1 };
        }
    }
    secs(y, mo, d, h, mi, s).map(|at| at - off)
}

/// What a file itself says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Own {
    /// When it was taken; with no time zone in the file, as if it were GMT.
    pub taken: Option<i64>,
    /// The year and month on the camera's own clock.
    pub month: Option<(i64, i64)>,
    pub gps: bool,
    /// A video that says which Live Photo it belongs to.
    pub live: bool,
}

/// What the file at `path` says, by its name's kind; nothing when it can't be read.
pub fn own(path: &Path, name: &str) -> Own {
    if crate::is_video(name) {
        movie(path).unwrap_or_default()
    } else {
        picture(path).unwrap_or_default()
    }
}

fn picture(path: &Path) -> Option<Own> {
    use exif::{In, Tag, Value};
    let e = exif::Reader::new()
        .read_from_container(&mut BufReader::new(File::open(path).ok()?))
        .ok()?;
    let text = |tag| match &e.get_field(tag, In::PRIMARY)?.value {
        Value::Ascii(v) => {
            let t = String::from_utf8_lossy(v.first()?)
                .trim_matches(['\0', ' '])
                .to_string();
            (!t.is_empty()).then_some(t)
        }
        _ => None,
    };
    let local = text(Tag::DateTimeOriginal).or_else(|| text(Tag::DateTimeDigitized));
    let zone = text(Tag::OffsetTimeOriginal).unwrap_or_default();
    Some(Own {
        taken: local
            .as_ref()
            .and_then(|l| iso_date(&format!("{}{zone}", l.get(..19)?))),
        month: local.as_ref().and_then(|l| iso_date(l)).map(month),
        gps: e.get_field(Tag::GPSLatitude, In::PRIMARY).is_some(),
        live: false,
    })
}

/// A QuickTime or MP4 file's own date, and whether it's a Live Photo's: both are in its `moov` box.
fn movie(path: &Path) -> Option<Own> {
    const MOST: u64 = 64 * 1024 * 1024;
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut at = 0;
    while at + 8 <= len {
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0; 16];
        let got = f.read(&mut head).ok()?;
        let small = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let size = match small {
            0 => len - at,
            1 if got == 16 => u64::from_be_bytes(head[8..16].try_into().ok()?),
            n => n,
        };
        if &head[4..8] == b"moov" {
            let mut moov = Vec::new();
            f.seek(SeekFrom::Start(at)).ok()?;
            f.take(size.min(MOST)).read_to_end(&mut moov).ok()?;
            return Some(movie_header(&moov));
        }
        at = at.checked_add(size.max(8))?;
    }
    None
}

fn movie_header(moov: &[u8]) -> Own {
    let has = |what: &[u8]| moov.windows(what.len()).position(|w| w == what);
    let taken = has(b"mvhd").and_then(|i| {
        let b = moov.get(i + 4..i + 16)?;
        let since_1904 = if b[0] == 1 {
            u64::from_be_bytes(b[4..12].try_into().ok()?)
        } else {
            u64::from(u32::from_be_bytes(b[4..8].try_into().ok()?))
        };
        let at = i64::try_from(since_1904).ok()? - 2_082_844_800;
        (at > 0).then_some(at)
    });
    Own {
        taken,
        month: taken.map(month),
        gps: has(b"com.apple.quicktime.location.ISO6709").is_some(),
        live: has(b"com.apple.quicktime.content.identifier").is_some(),
    }
}
