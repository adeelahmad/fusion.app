//! Fusion's secret store by hand: `vault_try <home>`, then a line at a time on stdin, an answer a line.
//!
//! `probe`, `enable`, `disable`, `seal`, `read <file>`, `write <file> <hex>`, `remove <file>`. Bytes are in
//! hex, both ways. For `rust/tools/secret_service_e2e.py`, with invented secrets only.

use std::io::{BufRead as _, Write as _};
use std::path::Path;

use fusion_config::vault;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks(2)
        .filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}

fn answer(home: &Path, words: &[&str]) -> std::io::Result<String> {
    Ok(match words {
        ["probe"] => vault::probe().map(|()| "ok".to_string())?,
        ["enable"] => vault::enable(home)?.join(" "),
        ["disable"] => vault::disable(home)?.join(" "),
        ["seal"] => vault::seal(home)?.join(" "),
        ["read", rel] => vault::read(home, rel)?.map_or_else(|| "none".into(), |b| hex(&b)),
        ["write", rel, data] => vault::write(home, rel, &unhex(data))?.to_string(),
        ["remove", rel] => vault::remove(home, rel).map(|()| "ok".to_string())?,
        _ => "what?".into(),
    })
}

fn main() -> std::io::Result<()> {
    let home = std::env::args_os().nth(1).unwrap_or_default();
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let words: Vec<&str> = line.split_whitespace().collect();
        match answer(Path::new(&home), &words) {
            Ok(a) => writeln!(out, "= {a}")?,
            Err(e) => writeln!(out, "! {e}")?,
        }
        out.flush()?;
    }
    Ok(())
}
