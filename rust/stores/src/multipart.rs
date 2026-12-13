//! What aiohttp's `request.multipart()` gives the upload route: the parts of a multipart body, each
//! with its file name as `content_disposition_filename` reads it (filename*, filename, or
//! filename*0, filename*1...), and `urllib.parse.unquote` for the names.

use fusion_config::{PyError, Result};

pub struct Part {
    pub filename: Option<String>,
    pub body: Vec<u8>,
}

/// RFC 9110's token characters (aiohttp's TOKEN).
fn is_token(t: &str) -> bool {
    !t.is_empty()
        && t.chars()
            .all(|c| c.is_ascii() && !c.is_ascii_control() && !"()<>@,;:\\\"/[]?={} \t".contains(c))
}

fn is_quoted(t: &str) -> bool {
    t.len() >= 2 && t.starts_with('"') && t.ends_with('"')
}

/// `\x` -> `x` for every ASCII x.
fn unescape(t: &str) -> String {
    let mut out = String::new();
    let mut it = t.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\'
            && let Some(&n) = it.peek()
            && n.is_ascii()
        {
            out.push(n);
            it.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// `urllib.parse.unquote_to_bytes`.
fn unquote_bytes(t: &str) -> Vec<u8> {
    let b = t.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |x: u8| (x as char).to_digit(16);
    while i < b.len() {
        if b[i] == b'%'
            && i + 3 <= b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// `urllib.parse.unquote(text)`: %XX in runs of ASCII, each run read as UTF-8 (errors replaced).
pub fn unquote(t: &str) -> String {
    if !t.contains('%') {
        return t.to_string();
    }
    let mut out = String::new();
    let mut run = String::new();
    for c in t.chars() {
        if c.is_ascii() {
            run.push(c);
        } else {
            if !run.is_empty() {
                out.push_str(&String::from_utf8_lossy(&unquote_bytes(&run)));
                run.clear();
            }
            out.push(c);
        }
    }
    if !run.is_empty() {
        out.push_str(&String::from_utf8_lossy(&unquote_bytes(&run)));
    }
    out
}

/// `unquote(value, encoding, "strict")` for an RFC 5987 value (None when it can't be read).
fn unquote_strict(value: &str, encoding: &str) -> Option<String> {
    if !value.contains('%') {
        return Some(value.to_string()); // (unquote's fast path: the encoding isn't even looked up)
    }
    let enc = encoding.to_ascii_lowercase().replace('_', "-");
    let bytes: Vec<u8> = value
        .chars()
        .map(|c| if c.is_ascii() { Ok(c) } else { Err(()) })
        .collect::<std::result::Result<String, ()>>()
        .map(|a| unquote_bytes(&a))
        .ok()?;
    match enc.as_str() {
        "utf-8" | "utf8" => String::from_utf8(bytes).ok(),
        "latin-1" | "latin1" | "iso-8859-1" | "iso8859-1" => {
            Some(bytes.iter().map(|b| *b as char).collect())
        }
        "ascii" | "us-ascii" => bytes
            .is_ascii()
            .then(|| String::from_utf8_lossy(&bytes).to_string()),
        _ => None,
    }
}

/// `parse_content_disposition(header)`: its parameters (empty for a header that can't be read).
fn disposition(header: &str) -> Vec<(String, String)> {
    let mut parts: Vec<&str> = header.split(';').collect();
    let disptype = parts.remove(0).trim();
    if !is_token(disptype) {
        return Vec::new();
    }
    let mut params: Vec<(String, String)> = Vec::new();
    while !parts.is_empty() {
        let item = parts.remove(0);
        if item.is_empty() {
            continue;
        }
        let Some((key, value)) = item.split_once('=') else {
            return Vec::new();
        };
        let key = key.to_lowercase().trim().to_string();
        let mut value = value.trim_start().to_string();
        if params.iter().any(|(k, _)| *k == key) {
            return Vec::new();
        }
        if !is_token(&key) {
            continue;
        }
        let star = key.find('*').map(|i| i + 1);
        let continuous = star.is_some_and(|p| {
            // (Python's slices: past the end, nothing)
            let end = if key.ends_with('*') {
                key.len() - 1
            } else {
                key.len()
            };
            let sub = key.get(p..end.max(p)).unwrap_or("");
            !sub.is_empty() && sub.chars().all(|c| c.is_ascii_digit())
        });
        if continuous {
            if is_quoted(&value) {
                value = unescape(&value[1..value.len() - 1]);
            } else if !is_token(&value) {
                continue;
            }
        } else if key.ends_with('*') {
            if !(is_token(&value) && value.matches('\'').count() == 2) {
                continue;
            }
            let mut it = value.splitn(3, '\'');
            let encoding = it.next().unwrap_or("").to_string();
            let _lang = it.next();
            let rest = it.next().unwrap_or("").to_string();
            let encoding = if encoding.is_empty() {
                "utf-8".to_string()
            } else {
                encoding
            };
            match unquote_strict(&rest, &encoding) {
                Some(v) => value = v,
                None => continue,
            }
        } else {
            let mut failed = true;
            let rstripped = value.trim_end().to_string();
            if is_quoted(&rstripped) {
                failed = false;
                value = unescape(rstripped[1..rstripped.len() - 1].trim_start_matches(['\\', '/']));
            } else if is_token(&value) {
                failed = false;
            } else if !parts.is_empty() {
                // maybe just ; in filename
                let joined = format!("{value};{}", parts[0]);
                if is_quoted(&joined) {
                    parts.remove(0);
                    value = unescape(joined[1..joined.len() - 1].trim_start_matches(['\\', '/']));
                    failed = false;
                }
            }
            if failed {
                return Vec::new();
            }
        }
        params.push((key, value));
    }
    params
}

/// `content_disposition_filename(params, "filename")`.
fn filename(params: &[(String, String)]) -> Option<String> {
    let find = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    if params.is_empty() {
        return None;
    }
    if let Some(v) = find("filename*") {
        return Some(v);
    }
    if let Some(v) = find("filename") {
        return Some(v);
    }
    let mut numbered: Vec<&(String, String)> = params
        .iter()
        .filter(|(k, _)| k.starts_with("filename*"))
        .collect();
    numbered.sort();
    let mut pieces = Vec::new();
    for (num, (key, value)) in numbered.iter().enumerate() {
        let tail = key.split_once('*').map_or("", |(_, t)| t);
        let tail = tail.strip_suffix('*').unwrap_or(tail);
        if tail == num.to_string() {
            pieces.push(value.clone());
        } else {
            break;
        }
    }
    if pieces.is_empty() {
        return None;
    }
    let value = pieces.concat();
    if value.contains('\'') {
        let mut it = value.splitn(3, '\'');
        let encoding = it.next().unwrap_or("");
        let _ = it.next();
        let rest = it.next().unwrap_or("");
        return unquote_strict(
            rest,
            if encoding.is_empty() {
                "utf-8"
            } else {
                encoding
            },
        );
    }
    Some(value)
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

/// The parts of a multipart body, as aiohttp's reader goes through them.
pub fn parts(content_type: &str, body: &[u8]) -> Result<Vec<Part>> {
    let boundary = boundary_of(content_type)?;
    let open = format!("--{boundary}").into_bytes();
    let mut out = Vec::new();
    let Some(mut at) = find(body, &open, 0) else {
        return Ok(out);
    };
    loop {
        at += open.len();
        if body[at..].starts_with(b"--") {
            break; // the closing boundary
        }
        if body[at..].starts_with(b"\r\n") {
            at += 2;
        }
        // (a part with no headers: its body right after the blank line)
        let (head, start) = if body[at..].starts_with(b"\r\n") {
            (String::new(), at + 2)
        } else {
            let Some(head_end) = find(body, b"\r\n\r\n", at) else {
                break;
            };
            (
                String::from_utf8_lossy(&body[at..head_end]).to_string(),
                head_end + 4,
            )
        };
        let close = format!("\r\n--{boundary}").into_bytes();
        let Some(end) = find(body, &close, start) else {
            return Err(PyError::new("ValueError", "multipart: no closing boundary"));
        };
        let mut disp = String::new();
        let mut ctype = String::new();
        for line in head.split("\r\n") {
            if let Some((k, v)) = line.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "content-disposition" => disp = v.trim().to_string(),
                    "content-type" => ctype = v.trim().to_ascii_lowercase(),
                    _ => {}
                }
            }
        }
        let name = if ctype.starts_with("multipart/") {
            None
        } else {
            filename(&disposition(&disp))
        };
        out.push(Part {
            filename: name,
            body: body[start..end].to_vec(),
        });
        at = end + 2;
    }
    Ok(out)
}

/// The boundary of a multipart body, as aiohttp's MultipartReader takes it (parse_mimetype): a multipart type
/// (AssertionError), a boundary parameter (ValueError), 70 characters at most.
fn boundary_of(content_type: &str) -> Result<String> {
    let mut items = content_type.split(';');
    let full = items.next().unwrap_or_default().trim().to_ascii_lowercase();
    let full = if full == "*" { "*/*".to_string() } else { full };
    if full.split('/').next().unwrap_or_default() != "multipart" {
        return Err(PyError::new(
            "AssertionError",
            "multipart/* content type expected",
        ));
    }
    let boundary = items
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, v)| v.trim_matches(|c| c == ' ' || c == '"').to_string())
        .ok_or_else(|| {
            PyError::new(
                "ValueError",
                format!("boundary missed for Content-Type: {content_type}"),
            )
        })?;
    if boundary.chars().count() > 70 {
        return Err(PyError::new(
            "ValueError",
            format!(
                "boundary {} is too long (70 chars max)",
                pycompat::Py::Str(boundary).repr()
            ),
        ));
    }
    Ok(boundary)
}

/// Headers and preambles are short: past this much without what ends them, the body isn't read further.
const MAX_HEAD: usize = 1 << 20;

/// `parts`, a part at a time from a stream (aiohttp's `request.multipart()` reader): each part's body is handed
/// on as it comes, so an upload of any size is never held in memory.
pub struct PartReader<R: std::io::Read> {
    r: R,
    buf: Vec<u8>,
    eof: bool,
    open: Vec<u8>,
    close: Vec<u8>,
    started: bool,
    done: bool,
}

impl<R: std::io::Read> PartReader<R> {
    pub fn new(content_type: &str, r: R) -> Result<PartReader<R>> {
        let b = boundary_of(content_type)?;
        Ok(PartReader {
            r,
            buf: Vec::new(),
            eof: false,
            open: format!("--{b}").into_bytes(),
            close: format!("\r\n--{b}").into_bytes(),
            started: false,
            done: false,
        })
    }

    /// More of the stream into the buffer; false at its end.
    fn fill(&mut self) -> Result<bool> {
        if self.eof {
            return Ok(false);
        }
        let mut chunk = vec![0u8; 256 * 1024];
        let n = self
            .r
            .read(&mut chunk)
            .map_err(|e| PyError::new("OSError", e.to_string()))?;
        if n == 0 {
            self.eof = true;
            return Ok(false);
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(true)
    }

    /// At least n bytes buffered (fewer at the stream's end).
    fn have(&mut self, n: usize) -> Result<()> {
        while self.buf.len() < n && self.fill()? {}
        Ok(())
    }

    /// Where `pat` starts in the buffer (reading on until it's there, the end, or `cap` bytes).
    fn seek(&mut self, pat: &[u8], cap: usize) -> Result<Option<usize>> {
        let mut from = 0;
        loop {
            if let Some(i) = find(&self.buf, pat, from) {
                return Ok(Some(i));
            }
            from = self.buf.len().saturating_sub(pat.len() - 1);
            if self.buf.len() > cap || !self.fill()? {
                return Ok(None);
            }
        }
    }

    /// The next part: Some(its file name, if it has one) with its body next; None after the last.
    pub fn next_part(&mut self) -> Result<Option<Option<String>>> {
        if self.done {
            return Ok(None);
        }
        if !self.started {
            // (a preamble before the first boundary is let go of as it's read)
            loop {
                if let Some(i) = find(&self.buf, &self.open, 0) {
                    self.buf.drain(..i);
                    break;
                }
                let keep = self.buf.len().saturating_sub(self.open.len() - 1);
                self.buf.drain(..keep);
                if !self.fill()? {
                    self.done = true;
                    return Ok(None);
                }
            }
            self.started = true;
        }
        self.have(self.open.len() + 4)?;
        self.buf.drain(..self.open.len().min(self.buf.len()));
        if self.buf.starts_with(b"--") {
            self.done = true; // the closing boundary
            return Ok(None);
        }
        if self.buf.starts_with(b"\r\n") {
            self.buf.drain(..2);
        }
        self.have(2)?;
        // (a part with no headers: its body right after the blank line)
        let head = if self.buf.starts_with(b"\r\n") {
            self.buf.drain(..2);
            String::new()
        } else {
            let Some(end) = self.seek(b"\r\n\r\n", MAX_HEAD)? else {
                self.done = true;
                return Ok(None);
            };
            let head = String::from_utf8_lossy(&self.buf[..end]).to_string();
            self.buf.drain(..end + 4);
            head
        };
        let mut disp = String::new();
        let mut ctype = String::new();
        for line in head.split("\r\n") {
            if let Some((k, v)) = line.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "content-disposition" => disp = v.trim().to_string(),
                    "content-type" => ctype = v.trim().to_ascii_lowercase(),
                    _ => {}
                }
            }
        }
        Ok(Some(if ctype.starts_with("multipart/") {
            None
        } else {
            filename(&disposition(&disp))
        }))
    }

    /// The part's body, handed to `sink` a piece at a time; its size. The stream ending before the part does is
    /// the ValueError `parts` gives.
    pub fn body(&mut self, sink: &mut dyn FnMut(&[u8])) -> Result<u64> {
        let mut n = 0u64;
        loop {
            if let Some(i) = find(&self.buf, &self.close, 0) {
                sink(&self.buf[..i]);
                n += i as u64;
                self.buf.drain(..i + 2); // the next "--boundary" stays
                return Ok(n);
            }
            let safe = self.buf.len().saturating_sub(self.close.len() - 1);
            if safe > 0 {
                sink(&self.buf[..safe]);
                n += safe as u64;
                self.buf.drain(..safe);
            }
            if !self.fill()? {
                // (what came is handed on, as aiohttp's read_chunk hands it, before the read after the end fails)
                sink(&self.buf);
                self.buf.clear();
                return Err(PyError::new("ValueError", "Reading after EOF"));
            }
        }
    }

    /// The rest of the stream read and let go of (the request read to its end).
    pub fn drain(&mut self) {
        self.buf.clear();
        while matches!(self.fill(), Ok(true)) {
            self.buf.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pycompat::Py;

    /// MULTIPART_CASES=<json from rust/tools/multipart_cases.py>: aiohttp's answers for crafted bodies.
    #[test]
    #[ignore]
    fn as_aiohttp() {
        use base64::Engine as _;
        let Ok(path) = std::env::var("MULTIPART_CASES") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let Ok(Py::List(cases)) = pycompat::json_loads(&text) else {
            panic!("no cases");
        };
        let b64 = base64::engine::general_purpose::STANDARD;
        let mut bad = 0;
        for c in &cases {
            let Py::Dict(c) = c else { continue };
            let ct = c.get_str("ct").map(Py::to_str).unwrap_or_default();
            let body = b64
                .decode(c.get_str("body").map(Py::to_str).unwrap_or_default())
                .unwrap_or_default();
            let got: Vec<(Option<String>, String)> = match parts(&ct, &body) {
                Ok(ps) => ps
                    .into_iter()
                    .map(|p| (p.filename, b64.encode(&p.body)))
                    .collect(),
                Err(_) => Vec::new(),
            };
            let want: Vec<(Option<String>, String)> = match c.get_str("parts") {
                Some(Py::List(ps)) => ps
                    .iter()
                    .map(|p| match p {
                        Py::Dict(p) => (
                            match p.get_str("filename") {
                                Some(Py::Str(n)) => Some(n.clone()),
                                _ => None,
                            },
                            p.get_str("body").map(Py::to_str).unwrap_or_default(),
                        ),
                        _ => (None, String::new()),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            if got != want {
                bad += 1;
                eprintln!("{ct}\n  want {want:?}\n  got  {got:?}");
            }
        }
        assert_eq!(bad, 0, "{bad} of {} differ", cases.len());
    }

    #[test]
    fn names_as_aiohttp_reads_them() {
        assert_eq!(
            filename(&disposition("form-data; name=\"f\"; filename=\"a b.m4a\"")).as_deref(),
            Some("a b.m4a")
        );
        assert_eq!(
            filename(&disposition(
                "form-data; filename*=utf-8''%C3%A9t%C3%A9.wav"
            ))
            .as_deref(),
            Some("été.wav")
        );
        assert_eq!(filename(&disposition("form-data; name=x")), None);
        assert_eq!(unquote("a%20b%zz%C3%A9"), "a b%zzé");
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x.txt\"\r\n\r\nhello\r\n--XX\r\nContent-Disposition: form-data; name=\"f2\"\r\n\r\nv\r\n--XX--\r\n";
        let got = parts("multipart/form-data; boundary=XX", body).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].filename.as_deref(), Some("x.txt"));
        assert_eq!(got[0].body, b"hello");
        assert_eq!(got[1].filename, None);
    }
}
