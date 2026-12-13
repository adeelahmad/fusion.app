//! `pytts graph dbpedia-import LABELS [TYPES]` (dbpedia.py `import_labels`): DBpedia's labels
//! (N-Triples / Turtle lines: `<uri> rdfs:label "name"@en .`), optionally its instance types, or a TSV
//! (uri, label, classes), plain or .bz2 / .gz, put in the local copy beside the catalogue so lookups
//! answer from it with nothing sent.
//!
//! The files are read as Python reads text: UTF-8 with bad bytes as U+FFFD, `\r\n` and `\r` ending a
//! line as `\n` does, every bz2 stream and gzip member in turn. A label with an escape in it is read
//! as JSON (`json.loads`), so a line the original stops on stops this too, with the same error.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};

use fusion_config::{PyError, Result};
use fusion_reads::dbpedia::{self, DBpedia};
use pycompat::Py;

/// Rows put in the cache at a time (and a progress report after each).
const BATCH: usize = 5000;

/// What a compressed file says when it is cut short (`_compression.DecompressReader`).
const CUT_SHORT: &str = "Compressed file ended before the end-of-stream marker was reached";

#[derive(Clone, Copy)]
enum Kind {
    Plain,
    Bz2,
    Gz,
}

/// `opened(path)`: a file's lines as Python's text mode gives them.
struct Lines {
    read: Box<dyn BufRead>,
    kind: Kind,
    path: String,
    ready: VecDeque<String>,
    buf: Vec<u8>,
}

fn opened(path: &str) -> Result<Lines> {
    let kind = if path.ends_with(".bz2") {
        Kind::Bz2
    } else if path.ends_with(".gz") {
        Kind::Gz
    } else {
        Kind::Plain
    };
    let file = std::fs::File::open(path).map_err(|e| fusion_config::path::os_error(&e, path))?;
    if file.metadata().is_ok_and(|m| m.is_dir()) {
        let e = std::io::Error::from_raw_os_error(21);
        return Err(fusion_config::path::os_error(&e, path));
    }
    let mut raw = BufReader::with_capacity(1 << 20, file);
    let read: Box<dyn BufRead> = match kind {
        Kind::Plain => Box::new(raw),
        // (an empty .gz reads as nothing; an empty .bz2 is cut short, as Python's are)
        _ if raw
            .fill_buf()
            .map_err(|e| fusion_config::path::os_error(&e, path))?
            .is_empty() =>
        {
            if matches!(kind, Kind::Bz2) {
                return Err(PyError::new("EOFError", CUT_SHORT));
            }
            Box::new(std::io::empty())
        }
        Kind::Bz2 => Box::new(BufReader::with_capacity(
            1 << 20,
            bzip2::read::MultiBzDecoder::new(raw),
        )),
        Kind::Gz => {
            let head = raw
                .fill_buf()
                .map_err(|e| fusion_config::path::os_error(&e, path))?;
            if !head.starts_with(&[0x1f, 0x8b]) {
                let first: Vec<u8> = head.iter().copied().take(2).collect();
                return Err(PyError::new(
                    "gzip.BadGzipFile",
                    format!("Not a gzipped file ({})", bytes_repr(&first)),
                ));
            }
            Box::new(BufReader::with_capacity(
                1 << 20,
                flate2::read::MultiGzDecoder::new(raw),
            ))
        }
    };
    Ok(Lines {
        read,
        kind,
        path: path.to_string(),
        ready: VecDeque::new(),
        buf: Vec::new(),
    })
}

/// Python's `repr(b"..")` of a few bytes.
fn bytes_repr(b: &[u8]) -> String {
    let mut out = String::from("b'");
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\'' => out.push_str("\\'"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            0x20..=0x7e => out.push(c as char),
            _ => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push('\'');
    out
}

impl Lines {
    /// A read that failed, as Python's file object would have said it.
    fn failed(&self, e: &std::io::Error) -> PyError {
        let short = e.kind() == std::io::ErrorKind::UnexpectedEof;
        match self.kind {
            Kind::Plain => fusion_config::path::os_error(e, &self.path),
            _ if short => PyError::new("EOFError", CUT_SHORT),
            Kind::Bz2 => PyError::new("OSError", "Invalid data stream"),
            Kind::Gz => PyError::new(
                "zlib.error",
                format!("Error -3 while decompressing data: {e}"),
            ),
        }
    }

    /// The next line, with its `\n` (the last one may have none); None at the end.
    fn next_line(&mut self) -> Result<Option<String>> {
        loop {
            if let Some(line) = self.ready.pop_front() {
                return Ok(Some(line));
            }
            self.buf.clear();
            let n = match self.read.read_until(b'\n', &mut self.buf) {
                Ok(n) => n,
                Err(e) => return Err(self.failed(&e)),
            };
            if n == 0 {
                return Ok(None);
            }
            // universal newlines: a lone \r and \r\n end a line as \n does (read as \n)
            let b = &self.buf;
            let (mut start, mut i) = (0, 0);
            while i < b.len() {
                if b[i] == b'\r' || b[i] == b'\n' {
                    let mut line = String::from_utf8_lossy(&b[start..i]).into_owned();
                    line.push('\n');
                    self.ready.push_back(line);
                    i += if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') {
                        2
                    } else {
                        1
                    };
                    start = i;
                } else {
                    i += 1;
                }
            }
            if start < b.len() {
                self.ready
                    .push_back(String::from_utf8_lossy(&b[start..]).into_owned());
            }
        }
    }
}

/// `f"{n:,}"`.
fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// `json.loads('"' + text + '"')`: a label with escapes in it.
fn unescaped(text: &str) -> Result<String> {
    match pycompat::json_loads(&format!("\"{text}\"")) {
        Ok(Py::Str(s)) => Ok(s),
        Ok(other) => Ok(other.to_str()),
        Err(e) => {
            let m = e.split_once(": ").map_or(e.as_str(), |(_, m)| m);
            Err(PyError::new("json.decoder.JSONDecodeError", m))
        }
    }
}

/// `import_labels(labels, types, progress)`: how many labels were put in the local copy.
pub fn import_labels(
    dbp: &DBpedia,
    labels: &str,
    types: Option<&str>,
    progress: &dyn Fn(i64),
) -> Result<i64> {
    let mut kinds: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(types) = types.filter(|t| !t.is_empty()) {
        let rx = pycompat::re!(
            r"^<([^>]+)>\s+<http://www\.w3\.org/1999/02/22-rdf-syntax-ns#type>\s+<http://dbpedia\.org/ontology/([^>]+)>"
        );
        let mut f = opened(types)?;
        while let Some(line) = f.next_line()? {
            if let Some(m) = rx.match_start(&line) {
                kinds
                    .entry(m.group(1).unwrap_or_default().to_string())
                    .or_default()
                    .push(m.group(2).unwrap_or_default().to_string());
            }
        }
    }
    let lab = pycompat::re!(
        r#"^<([^>]+)>\s+<http://www\.w3\.org/2000/01/rdf-schema#label>\s+"((?:[^"\\]|\\.)*)""#
    );
    let (mut n, mut batch) = (0i64, Vec::with_capacity(BATCH));
    let mut f = opened(labels)?;
    while let Some(line) = f.next_line()? {
        let (uri, label, cls) = if let Some(m) = lab.match_start(&line) {
            let uri = m.group(1).unwrap_or_default().to_string();
            let raw = m.group(2).unwrap_or_default();
            let label = if raw.contains('\\') {
                unescaped(raw)?
            } else {
                raw.to_string()
            };
            let cls = kinds.get(&uri).cloned().unwrap_or_default();
            (uri, label, cls)
        } else if line.contains('\t') && !line.starts_with('<') {
            let parts: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
            if parts.len() < 2 {
                continue;
            }
            let wanted: Vec<&str> = parts.get(2).copied().unwrap_or("").split(',').collect();
            (
                parts[0].to_string(),
                parts[1].to_string(),
                dbpedia::classes_of(&wanted),
            )
        } else {
            continue;
        };
        let k = dbpedia::key(&label);
        if k.is_empty() || !uri.contains("/resource/") {
            continue;
        }
        batch.push(vec![
            Py::Str(k),
            Py::Str(label),
            Py::Str(uri),
            Py::Str(cls.join(",")),
        ]);
        if batch.len() >= BATCH {
            n += dbp.put_labels(&batch)?;
            batch.clear();
            progress(n);
        }
    }
    n += dbp.put_labels(&batch)?;
    Ok(n)
}

/// The progress line: `\r  12,345 labels` on stderr.
pub fn note(n: i64) {
    use std::io::Write as _;
    eprint!("\r  {} labels", grouped(n));
    let _ = std::io::stderr().flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(bytes: &[u8], name: &str) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("pytts-dbpi-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap_or_default();
        let out = match opened(&p.to_string_lossy()) {
            Ok(mut f) => {
                let mut out = Vec::new();
                while let Ok(Some(l)) = f.next_line() {
                    out.push(l);
                }
                out
            }
            Err(e) => vec![format!("{}: {}", e.kind, e.message)],
        };
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn lines_read_as_python_text_mode_reads_them() {
        assert_eq!(
            lines_of(b"a\r\nb\rc\nd", "plain.ttl"),
            vec!["a\n", "b\n", "c\n", "d"]
        );
        assert_eq!(
            lines_of(b"\xe2\x82\nok\n", "bad.ttl"),
            vec!["\u{fffd}\n", "ok\n"]
        );
        assert_eq!(lines_of(b"", "empty.tsv.gz"), Vec::<String>::new());
        assert_eq!(
            lines_of(b"", "empty.ttl.bz2"),
            vec![format!("EOFError: {CUT_SHORT}")]
        );
        assert_eq!(
            lines_of(b"hello", "not.gz"),
            vec!["gzip.BadGzipFile: Not a gzipped file (b'he')"]
        );
    }

    #[test]
    fn compressed_files_read_through_every_stream() {
        use std::io::Write as _;
        let mut both = Vec::new();
        for part in ["one\n", "two\n"] {
            let mut z = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
            z.write_all(part.as_bytes()).unwrap_or_default();
            both.extend(z.finish().unwrap_or_default());
        }
        assert_eq!(lines_of(&both, "two.ttl.bz2"), vec!["one\n", "two\n"]);
        let mut gz = Vec::new();
        for part in ["x\n", "y"] {
            let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(part.as_bytes()).unwrap_or_default();
            gz.extend(z.finish().unwrap_or_default());
        }
        assert_eq!(lines_of(&gz, "two.tsv.gz"), vec!["x\n", "y"]);
    }

    #[test]
    fn numbers_grouped_and_escapes_read_as_json() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(5000), "5,000");
        assert_eq!(grouped(1234567), "1,234,567");
        assert_eq!(
            unescaped(r#"Caf\u00e9 \"x\""#).ok(),
            Some("Café \"x\"".to_string())
        );
        let bad = unescaped(r"a\'b")
            .err()
            .map(|e| format!("{}: {}", e.kind, e.message));
        assert_eq!(
            bad.as_deref(),
            Some("json.decoder.JSONDecodeError: Invalid \\escape: line 1 column 3 (char 2)")
        );
    }
}
