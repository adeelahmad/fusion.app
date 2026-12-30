//! The pairing link: `fusion-phone://pair?c=<code>&k=<its key>&q=<its second key's hash>&a=<address>…`, from Settings › iPhone and iPad's QR code.

use std::net::Ipv4Addr;

use crate::text::decode;

/// The links iOS opens the app with.
pub const SCHEME: &str = "fusion-phone";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub code: String,
    pub addresses: Vec<String>,
    /// Fusion's public key, which calls are locked for (ADR-170). "": a Fusion from before there was one.
    pub key: String,
    /// The hash of its ML-KEM key, which the second lock is for (ADR-227). "": a Fusion from before that.
    pub lock: String,
}

/// An address a phone may send its token to: https anywhere, or plain http only to a private address (the mesh,
/// which encrypts by itself). No path, query or user name.
pub fn address_ok(url: &str) -> bool {
    let bare = |rest: &str| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
    };
    if let Some(rest) = url.strip_prefix("https://") {
        return bare(rest);
    }
    url.strip_prefix("http://").is_some_and(|rest| {
        let host = rest.rsplit_once(':').map_or(rest, |(h, _)| h);
        bare(rest) && host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_private())
    })
}

/// Fusion's public key from its words.
pub(crate) fn key_of(words: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(words)
        .ok()
        .filter(|k| k.len() == 32)
}

/// The link's code and the addresses to try. Err: what to tell the person.
pub fn parse(link: &str) -> Result<Pair, String> {
    let bad = || {
        "This isn't a Fusion pairing code. In Fusion, open Settings › iPhone and iPad and press Pair a device."
            .to_string()
    };
    let (path, query) = link
        .trim()
        .strip_prefix(SCHEME)
        .and_then(|r| r.strip_prefix("://"))
        .and_then(|r| r.split_once('?'))
        .ok_or_else(bad)?;
    if path.trim_end_matches('/') != "pair" {
        return Err(bad());
    }
    let mut code = String::new();
    let mut addresses = Vec::new();
    let (mut key, mut lock) = (String::new(), String::new());
    for (k, v) in query.split('&').filter_map(|p| p.split_once('=')) {
        match k {
            "c" => code = decode(v),
            // (one that can't be read is no reason to go without)
            "k" => {
                key = decode(v);
                if key_of(&key).is_none() {
                    return Err(bad());
                }
            }
            "q" => {
                lock = decode(v);
                if key_of(&lock).is_none() {
                    return Err(bad());
                }
            }
            "a" => {
                let a = decode(v);
                if address_ok(&a) && !addresses.contains(&a) {
                    addresses.push(a);
                }
            }
            _ => {}
        }
    }
    if code.is_empty() || addresses.is_empty() {
        return Err(bad());
    }
    Ok(Pair {
        code,
        addresses,
        key,
        lock,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fusions_link() {
        let p = parse("fusion-phone://pair?c=ab_-1&a=https%3A%2F%2Ff.example.com&a=http%3A%2F%2F10.73.0.1%3A8765\n")
            .unwrap();
        assert_eq!(p.code, "ab_-1");
        assert_eq!(
            p.addresses,
            ["https://f.example.com", "http://10.73.0.1:8765"]
        );
        assert_eq!(p.key, "");
        let k = "A".repeat(43);
        let p = parse(&format!(
            "fusion-phone://pair?c=x&k={k}&a=https%3A%2F%2Ff.example.com"
        ));
        assert_eq!(p.unwrap().key, k);
        let both = |q: &str| {
            parse(&format!(
                "fusion-phone://pair?c=x&k={k}&q={q}&a=https%3A%2F%2Ff.example.com"
            ))
        };
        assert_eq!(both(&k).unwrap().lock, k);
        assert!(both("AA").is_err());
        assert!(
            parse("fusion-phone://pair?c=x&k=AA&a=https%3A%2F%2Ff.example.com").is_err(),
            "a key that can't be one"
        );
    }

    #[test]
    fn refuses_what_would_send_the_token_in_the_open() {
        for a in [
            "http://f.example.com",
            "http://8.8.8.8:80",
            "ftp://10.0.0.1",
            "https://user@evil.example",
            "https://a.example/path",
            "https://",
            "http://10.0.0.1.evil.example",
        ] {
            assert!(!address_ok(a), "{a}");
        }
        for l in [
            "",
            "https://f.example.com",
            "fusion-phone://pair",
            "fusion-phone://pair?c=x",
            "fusion-phone://pair?c=x&a=http%3A%2F%2Fevil.example",
            "fusion-phone://other?c=x&a=https%3A%2F%2Ff.example.com",
        ] {
            assert!(parse(l).is_err(), "{l}");
        }
    }
}
