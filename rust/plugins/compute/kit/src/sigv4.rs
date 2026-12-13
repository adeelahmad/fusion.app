//! AWS Signature Version 4 (header form), for S3 and S3-compatible stores (with an unsigned body, so a large file
//! needn't be read to be hashed) and for AWS's JSON APIs.

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// The body hash S3 takes for a body it isn't told the hash of (over HTTPS).
pub const UNSIGNED: &str = "UNSIGNED-PAYLOAD";

/// Who signs.
#[derive(Clone, Debug, Default)]
pub struct Keys {
    pub access: String,
    pub secret: String,
    /// A session token, for temporary keys.
    pub token: String,
}

/// One request to sign.
pub struct Request<'a> {
    pub method: &'a str,
    /// The full URL (`https://host[:port]/path[?query]`).
    pub url: &'a str,
    pub region: &'a str,
    pub service: &'a str,
    /// Headers to send and sign besides host and the x-amz ones (lower-case names).
    pub headers: Vec<(String, String)>,
    /// The body's SHA-256 in hex, or [`UNSIGNED`].
    pub payload: String,
    /// Seconds since 1970.
    pub time: u64,
}

/// SHA-256 in hex.
pub fn sha256_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

fn hmac(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
    m.update(msg);
    m.finalize().into_bytes().to_vec()
}

/// `20150830T123600Z` and `20150830` for a time.
pub fn stamps(t: u64) -> (String, String) {
    let days = (t / 86_400) as i64;
    let secs = t % 86_400;
    // days since 1970-01-01 to a civil date (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let date = format!("{y:04}{m:02}{d:02}");
    let full = format!(
        "{date}T{:02}{:02}{:02}Z",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    );
    (full, date)
}

/// RFC 3986 encoding (unreserved kept; `/` kept when `slash`).
pub fn encode(s: &str, slash: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The host (with its port when it has one) and the path and query of a URL.
fn split(url: &str) -> (String, String, String) {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    (host.to_string(), path.to_string(), query.to_string())
}

fn canonical_query(q: &str) -> String {
    let mut pairs: Vec<(String, String)> = q
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (k.to_string(), v.to_string())
        })
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// The headers to send: the request's own, plus `x-amz-date`, `x-amz-content-sha256` (for S3), the session
/// token and `authorization`. (The host is signed; the HTTP client sends it from the URL.)
pub fn sign(keys: &Keys, r: &Request<'_>) -> Vec<(String, String)> {
    let (amz, date) = stamps(r.time);
    let (host, path, query) = split(r.url);
    let mut headers: Vec<(String, String)> = r
        .headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    headers.push(("host".into(), host));
    headers.push(("x-amz-date".into(), amz.clone()));
    if r.service == "s3" {
        headers.push(("x-amz-content-sha256".into(), r.payload.clone()));
    }
    if !keys.token.is_empty() {
        headers.push(("x-amz-security-token".into(), keys.token.clone()));
    }
    headers.sort();
    let signed = headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let canonical = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed}\n{}",
        r.method,
        if path.is_empty() {
            "/".to_string()
        } else {
            path
        },
        canonical_query(&query),
        r.payload
    );
    let scope = format!("{date}/{}/{}/aws4_request", r.region, r.service);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz}\n{scope}\n{}",
        sha256_hex(canonical.as_bytes())
    );
    let mut key = hmac(format!("AWS4{}", keys.secret).as_bytes(), date.as_bytes());
    for part in [r.region, r.service, "aws4_request"] {
        key = hmac(&key, part.as_bytes());
    }
    let signature = hex::encode(hmac(&key, to_sign.as_bytes()));
    let mut out: Vec<(String, String)> = headers.into_iter().filter(|(k, _)| k != "host").collect();
    out.push((
        "authorization".into(),
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
            keys.access
        ),
    ));
    out
}

/// Headers as the host's request JSON takes them.
pub fn headers_json(h: &[(String, String)]) -> serde_json::Value {
    serde_json::Value::Object(
        h.iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(stamps(0).0, "19700101T000000Z");
        assert_eq!(stamps(1_440_938_160).0, "20150830T123600Z");
        assert_eq!(stamps(1_796_342_400).1, "20261204");
        assert_eq!(stamps(951_782_400).1, "20000229");
    }

    /// AWS's own example (the IAM ListUsers request in "Create a signed AWS API request").
    #[test]
    fn signs_as_aws_does() {
        let keys = Keys {
            access: "AKIDEXAMPLE".into(),
            secret: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            token: String::new(),
        };
        let h = sign(
            &keys,
            &Request {
                method: "GET",
                url: "https://iam.amazonaws.com/?Action=ListUsers&Version=2010-05-08",
                region: "us-east-1",
                service: "iam",
                headers: vec![(
                    "content-type".into(),
                    "application/x-www-form-urlencoded; charset=utf-8".into(),
                )],
                payload: sha256_hex(b""),
                time: 1_440_938_160,
            },
        );
        let auth = &h.iter().find(|(k, _)| k == "authorization").unwrap().1;
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request, \
             SignedHeaders=content-type;host;x-amz-date, \
             Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
        );
    }

    #[test]
    fn encodes() {
        assert_eq!(encode("a b/c~", true), "a%20b/c~");
        assert_eq!(encode("a/b", false), "a%2Fb");
    }
}
