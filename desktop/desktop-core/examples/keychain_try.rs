//! The web app's keychain entries by hand: `keychain_try <service>`, then a line at a time on stdin:
//! `read <name>`, `write <name> <value>`, `remove <name>`. For `rust/tools/secret_service_e2e.py`, with
//! invented secrets only.

use desktop_core::wrapper::{keychain_get, keychain_set};
use std::io::{BufRead as _, Write as _};

fn main() -> std::io::Result<()> {
    let service = std::env::args().nth(1).unwrap_or_default();
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let words: Vec<&str> = line.split_whitespace().collect();
        let answer = match words[..] {
            ["read", name] => keychain_get(&service, name),
            ["write", name, value] => keychain_set(&service, name, Some(value)).map(|()| "ok".into()),
            ["remove", name] => keychain_set(&service, name, None).map(|()| "ok".into()),
            _ => Ok("what?".into()),
        };
        match answer {
            Ok(a) => writeln!(out, "= {a}")?,
            Err(e) => writeln!(out, "! {e}")?,
        }
        out.flush()?;
    }
    Ok(())
}
