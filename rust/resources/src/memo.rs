//! Memo keys (ADR-025): what a step's work is remembered by, so the same bytes and parameters never run twice, even
//! under another path. There is one recipe, the engine's: [`fusion_flow::memo`] (its golden test holds it still), and
//! this module only adds what the derived store and the output store need around a key: a key as stored, its folder
//! (`fan`), a file's digest (the `@resource` digest of a file), and the folder name of work that isn't memoized.
//!
//! The recipe, for reading here: the lower-case hex SHA-256 of `<step>|<version>|<params>|<inputs>|<shard>`, where
//! params are the node's own without those equal to their default and inputs are `{"@resource": "sha256:<file>" |
//! "ck:<content_key>", "<port>": "json:<sha256 of the value's canonical JSON>", ...}`, both as canonical JSON (keys
//! sorted by their bytes, no spaces, serde_json's escapes and number text); shard last (`""` for the whole).

use std::io::Read;
use std::path::Path;

use fusion_config::{PyError, Result};
pub use fusion_flow::memo::{MemoKey, canonical, key, sha256_hex, value_digest};

/// Lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 15)] as char);
    }
    out
}

/// The SHA-256 of a file's bytes, in hex (read in 1 MiB pieces).
pub fn file_sha256(path: &Path) -> std::io::Result<String> {
    sha256_of(std::fs::File::open(path)?)
}

/// The SHA-256 of everything this gives, in hex.
pub fn sha256_of(mut f: impl Read) -> std::io::Result<String> {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// Whether `text` is a key as stored: 64 lower-case hex digits.
pub fn is_key(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A key as stored (64 lower-case hex digits); anything else is refused (a key names a folder).
pub fn parse(text: &str) -> Result<MemoKey> {
    if is_key(text) {
        Ok(MemoKey(text.to_string()))
    } else {
        Err(PyError::new(
            "ValueError",
            format!("not a memo key: {text:?}"),
        ))
    }
}

/// Its first two digits: the derived store's folder for it.
pub fn fan(m: &MemoKey) -> &str {
    m.0.get(..2).unwrap_or("")
}

/// The folder key of a step's files when its work isn't memoized (it looks at the file system, or acts): the
/// SHA-256 of `unmemoized|<run>|<item>|<shard>`, so it is a key like any other and the janitor treats it alike.
pub fn for_item(run: &str, item: i64, shard: &str) -> MemoKey {
    MemoKey(sha256_hex(
        format!("unmemoized|{run}|{item}|{shard}").as_bytes(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The recipe is fusion-flow's alone (its golden test pins it); here: the same function, its folder, a key as
    /// stored, and the item keys.
    #[test]
    fn one_recipe_and_what_is_kept_around_it() -> Result<()> {
        let inputs = BTreeMap::from([("@resource".to_string(), "sha256:ab12".to_string())]);
        let k = key(
            "image.thumb",
            1,
            &serde_json::json!({"max": 1280}),
            &inputs,
            "",
        );
        assert_eq!(
            k.0,
            sha256_hex(br#"image.thumb|1|{"max":1280}|{"@resource":"sha256:ab12"}|"#)
        );
        assert_eq!(fan(&k), &k.0[..2]);
        assert_eq!(parse(&k.0)?, k);
        for bad in [
            "",
            "ABC",
            &"A".repeat(64),
            &"a".repeat(63),
            &format!("../{}", "a".repeat(61)),
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        let item = for_item("r1", 7, "");
        assert!(is_key(&item.0));
        assert_ne!(item, for_item("r1", 7, "page=1"));
        assert_eq!(hex(&[0, 15, 255]), "000fff");
        Ok(())
    }
}
