//! aiohttp's `FileResponse`, decided ahead of sending: a precompressed copy next to the file when
//! the client takes it (.br, .gz), the conditional headers (If-Match, If-Unmodified-Since,
//! If-None-Match, If-Modified-Since, If-Range), a single byte Range, and its headers (ETag,
//! Last-Modified, Accept-Ranges, Content-Range, Content-Type guessed as aiohttp guesses it).

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// What to send: the status, the headers, and the file's bytes (offset, count) if any.
#[derive(Debug, Clone)]
pub struct Plan {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Option<(PathBuf, u64, u64)>,
}

fn header<'a>(headers: &'a [(String, String)], k: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(k))
        .map(|(_, v)| v.as_str())
}

struct Stat {
    size: u64,
    mtime_ns: i128,
    regular: bool,
}

impl Stat {
    fn of(m: &std::fs::Metadata) -> Stat {
        let mtime_ns = m
            .modified()
            .ok()
            .map_or(0, |t| match t.duration_since(UNIX_EPOCH) {
                Ok(d) => d.as_nanos() as i128,
                Err(e) => -(e.duration().as_nanos() as i128),
            });
        Stat {
            size: m.len(),
            mtime_ns,
            regular: m.is_file(),
        }
    }

    fn mtime(&self) -> f64 {
        self.mtime_ns as f64 / 1e9
    }

    fn etag(&self) -> String {
        format!("{:x}-{:x}", self.mtime_ns, self.size)
    }
}

/// `(is_weak, value)` of each entity tag in If-Match / If-None-Match (None: not given).
fn etags(v: Option<&str>) -> Option<Vec<(bool, String)>> {
    let v = v.filter(|v| !v.is_empty())?;
    if v == "*" {
        return Some(vec![(false, "*".into())]);
    }
    let re = pycompat::re!(r#"((W/)?"([!\x23-\x7E\x80-\xff]+)")(?:\s*,\s*|$)|(.)"#);
    let mut out = Vec::new();
    for m in re.find_iter(v) {
        if m.group(4).is_some_and(|g| !g.is_empty()) {
            break;
        }
        out.push((
            m.group(2).is_some(),
            m.group(3).unwrap_or_default().to_string(),
        ));
    }
    Some(out)
}

fn etag_match(value: &str, tags: &[(bool, String)], weak: bool) -> bool {
    if tags.len() == 1 && tags[0].1 == "*" {
        return true;
    }
    tags.iter().any(|(w, t)| t == value && (weak || !w))
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// `parse_http_date(text)`: `email.utils.parsedate`'s reading (the zone ignored), as UTC seconds.
pub fn parse_http_date(text: Option<&str>) -> Option<f64> {
    let text = text?;
    let mut words: Vec<String> = text
        .split(|c: char| c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect();
    if words.is_empty() {
        return None;
    }
    // a day name first ("Sun," or "Sunday,") goes
    if words[0].ends_with(',')
        || words[0].chars().all(|c| c.is_ascii_alphabetic()) && words.len() > 4
    {
        words.remove(0);
    }
    // "06-Nov-94" (RFC 850)
    if let Some(first) = words.first().cloned()
        && first.matches('-').count() == 2
    {
        let parts: Vec<String> = first.split('-').map(String::from).collect();
        words.splice(0..1, parts);
    }
    if words.len() < 4 {
        return None;
    }
    let month = |w: &str| {
        MONTHS
            .iter()
            .position(|m| w.to_ascii_lowercase().starts_with(m))
            .map(|i| i as i64 + 1)
    };
    // day month year time, or month day time year (asctime)
    let (dd, mm, yy, tm) = if let Some(m) = month(&words[0]) {
        (words[1].clone(), m, words[3].clone(), words[2].clone())
    } else {
        (
            words[0].clone(),
            month(&words[1])?,
            words[2].clone(),
            words[3].clone(),
        )
    };
    let day: i64 = dd.trim_end_matches(',').parse().ok()?;
    let mut year: i64 = yy.trim_end_matches(',').parse().ok()?;
    if yy.len() <= 2 {
        year += if year > 68 { 1900 } else { 2000 };
    }
    let t: Vec<i64> = tm
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<Vec<i64>>>()?;
    let (h, mi, s) = match t.as_slice() {
        [h, m] => (*h, *m, 0),
        [h, m, s] => (*h, *m, *s),
        _ => return None,
    };
    if !(1..=12).contains(&mm)
        || day < 1
        || day > pycompat::datetime::days_in_month(year, mm)
        || !(0..24).contains(&h)
        || !(0..60).contains(&mi)
        || !(0..62).contains(&s)
        || !(1..=9999).contains(&year)
    {
        return None;
    }
    let days =
        pycompat::datetime::ymd_to_ord(year, mm, day) - pycompat::datetime::ymd_to_ord(1970, 1, 1);
    Some((days * 86400 + h * 3600 + mi * 60 + s) as f64)
}

/// `time.strftime("%a, %d %b %Y %H:%M:%S GMT", time.gmtime(math.ceil(t)))`.
pub fn http_date(t: f64) -> String {
    let secs = t.ceil() as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let ordinal = pycompat::datetime::ymd_to_ord(1970, 1, 1) + days;
    let (y, m, d) = pycompat::datetime::ord_to_ymd(ordinal);
    let weekday = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][((ordinal + 6) % 7) as usize];
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(m - 1) as usize];
    format!(
        "{weekday}, {d:02} {month} {y:04} {:02}:{:02}:{:02} GMT",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// `request.http_range`: (start, stop) as a slice, or why the header is no good.
fn http_range(v: Option<&str>) -> Result<(Option<i64>, Option<i64>), &'static str> {
    let Some(v) = v else {
        return Ok((None, None));
    };
    let re = pycompat::re!(
        r"^bytes=(\d*)-(\d*)$",
        pycompat::re::ASCII | pycompat::re::IGNORECASE
    );
    let m = re.search(v).ok_or("range not in acceptable format")?;
    let num = |g: Option<&str>| {
        g.filter(|x| !x.is_empty())
            .and_then(|x| x.parse::<i64>().ok())
    };
    let (mut start, mut end) = (num(m.group(1)), num(m.group(2)));
    if start.is_none()
        && let Some(e) = end
    {
        start = Some(-e);
        end = None;
    }
    if let (Some(s), Some(e)) = (start, end) {
        end = Some(e + 1);
        if s > e {
            return Err("start cannot be after end");
        }
    }
    if start.is_none() && end.is_none() {
        return Err("No start or end of range specified");
    }
    Ok((start, end))
}

fn empty(status: u16, headers: Vec<(String, String)>) -> Plan {
    Plan {
        status,
        headers,
        body: None,
    }
}

/// `FileResponse(path, headers=extra)` prepared for a request (`method`, `req` its headers).
pub fn plan(
    path: &Path,
    method: &str,
    req: &[(String, String)],
    extra: &[(String, String)],
) -> Plan {
    let mut headers: Vec<(String, String)> = extra.to_vec();
    let accept = header(req, "accept-encoding")
        .unwrap_or_default()
        .to_lowercase();
    let mut chosen: Option<(PathBuf, Stat, &str)> = None;
    for (ext, enc) in [(".br", "br"), (".gz", "gzip")] {
        if !accept.contains(enc) {
            continue;
        }
        let mut p = path.as_os_str().to_owned();
        p.push(ext);
        let p = PathBuf::from(p);
        if let Ok(m) = std::fs::symlink_metadata(&p)
            && m.is_file()
        {
            chosen = Some((p, Stat::of(&m), enc));
            break;
        }
    }
    let (file, st, encoding) = match chosen {
        Some((p, st, enc)) => (p, st, Some(enc)),
        None => match std::fs::metadata(path) {
            Ok(m) => {
                let mut st = Stat::of(&m);
                // one of Fusion's own, locked (ADR-150): what's sent is its contents
                if fusion_crypt::door::has_key()
                    && st.regular
                    && let Ok(c) = fusion_crypt::door::open(path)
                    && c.is_locked()
                    && let Ok(n) = c.len()
                {
                    st.size = n;
                }
                (path.to_path_buf(), st, None)
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                return empty(403, headers);
            }
            Err(_) => return empty(404, headers),
        },
    };
    if !st.regular {
        return empty(403, headers);
    }
    let etag = st.etag();
    let if_match = etags(header(req, "if-match"));
    if let Some(tags) = &if_match
        && !etag_match(&etag, tags, false)
    {
        headers.push(("Content-Length".into(), "0".into()));
        return empty(412, headers);
    }
    if if_match.is_none()
        && let Some(t) = parse_http_date(header(req, "if-unmodified-since"))
        && st.mtime() > t
    {
        headers.push(("Content-Length".into(), "0".into()));
        return empty(412, headers);
    }
    let if_none = etags(header(req, "if-none-match"));
    let not_modified = match &if_none {
        Some(tags) => etag_match(&etag, tags, true),
        None => parse_http_date(header(req, "if-modified-since")).is_some_and(|t| st.mtime() <= t),
    };
    if not_modified {
        headers.push(("ETag".into(), format!("\"{etag}\"")));
        headers.push(("Last-Modified".into(), http_date(st.mtime())));
        return empty(304, headers);
    }
    let size = st.size as i64;
    let mut status = 200;
    let mut count = size;
    let mut start: Option<i64> = None;
    let if_range = parse_http_date(header(req, "if-range"));
    if if_range.is_none_or(|t| st.mtime() <= t) {
        let (s, e) = match http_range(header(req, "range")) {
            Ok(r) => r,
            Err(_) => {
                headers.push(("Content-Range".into(), format!("bytes */{size}")));
                return empty(416, headers);
            }
        };
        if let Some(mut s0) = s {
            if s0 < 0 && e.is_none() {
                s0 = (s0 + size).max(0);
                count = size - s0;
            } else {
                count = e.unwrap_or(size).min(size) - s0;
            }
            if s0 >= size {
                headers.push(("Content-Range".into(), format!("bytes */{size}")));
                return empty(416, headers);
            }
            start = Some(s0);
            status = 206;
        }
    }
    if header(&headers, "content-type").is_none() {
        let t = crate::mime::AIOHTTP
            .guess_type(&path.to_string_lossy(), true)
            .0
            .unwrap_or_else(|| "application/octet-stream".into());
        headers.push(("Content-Type".into(), t));
    }
    if let Some(enc) = encoding {
        headers.push(("Content-Encoding".into(), enc.into()));
        headers.push(("Vary".into(), "Accept-Encoding".into()));
    }
    headers.push(("ETag".into(), format!("\"{etag}\"")));
    headers.push(("Last-Modified".into(), http_date(st.mtime())));
    headers.push(("Content-Length".into(), count.to_string()));
    headers.push(("Accept-Ranges".into(), "bytes".into()));
    if status == 206 {
        let s0 = start.unwrap_or(0);
        headers.push((
            "Content-Range".into(),
            format!("bytes {s0}-{}/{size}", s0 + count - 1),
        ));
    }
    let body =
        (count > 0 && method != "HEAD").then(|| (file, start.unwrap_or(0) as u64, count as u64));
    Plan {
        status,
        headers,
        body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_ranges_as_aiohttp_reads_them() {
        assert_eq!(http_date(784111777.0), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(
            parse_http_date(Some("Sun, 06 Nov 1994 08:49:37 GMT")),
            Some(784111777.0)
        );
        assert_eq!(
            parse_http_date(Some("Sunday, 06-Nov-94 08:49:37 GMT")),
            Some(784111777.0)
        );
        assert_eq!(
            parse_http_date(Some("Sun Nov  6 08:49:37 1994")),
            Some(784111777.0)
        );
        assert_eq!(parse_http_date(Some("nonsense")), None);
        assert_eq!(http_range(Some("bytes=0-99")), Ok((Some(0), Some(100))));
        assert_eq!(http_range(Some("bytes=-5")), Ok((Some(-5), None)));
        assert!(http_range(Some("bytes=5-3")).is_err());
        assert!(http_range(Some("items=1-2")).is_err());
        assert_eq!(
            etags(Some(r#"W/"a", "b""#)),
            Some(vec![(true, "a".into()), (false, "b".into())])
        );
    }
}
