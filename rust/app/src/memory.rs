//! Fusion's memory limit in the app (ADR-053): applied as the process starts, the flows' gate over the
//! budget, and `fusion memory [status|limit <size>|idle <minutes>|unload]`.

use std::process::ExitCode;

use fusion_config::env::Env;
use fusion_config::settings::Paths;
use fusion_flow::{MemoryGate, Room};

/// What the owner set, applied to this process (a transcription run started by the app takes the limit it
/// was given instead).
pub fn start() {
    fusion_server::memory::start(&Paths::from_env(&Env::process()));
}

/// The flows' view of the budget: an item that fits now runs, one that fits once other work ends waits,
/// one bigger than the whole limit fails with why.
pub struct Gate;

impl MemoryGate for Gate {
    fn admit(&self, what: &str, mb: u64) -> Room {
        match fusion_memory::try_admit(what, mb.saturating_mul(fusion_memory::MIB)) {
            Ok(lease) => Room::Held(Box::new(lease)),
            Err(e) if e.too_big => Room::Never(e.to_string()),
            Err(e) => Room::Wait(e.to_string()),
        }
    }
}

/// `8G`, `512M`, `8192` (MB), `off`: MB.
fn parse_size(s: &str) -> Option<u64> {
    let t = s.trim().to_ascii_lowercase();
    if matches!(t.as_str(), "off" | "none" | "0") {
        return Some(0);
    }
    let (num, unit) = t
        .find(|c: char| c.is_ascii_alphabetic())
        .map_or((t.as_str(), ""), |i| t.split_at(i));
    let n: f64 = num.trim().parse().ok()?;
    let mb = match unit.trim() {
        "" | "m" | "mb" | "mib" => n,
        "g" | "gb" | "gib" => n * 1024.0,
        _ => return None,
    };
    (mb >= 0.0).then(|| mb.round() as u64)
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: fusion memory [status|limit <size>|idle <minutes>|unload]\n  status         the limit, what's in use, \
         the models kept (the default)\n  limit 8G       Fusion's memory limit (512M at least; off: no limit)\n  \
         idle 10        unload a model unused this many minutes while there's a limit (0: never)\n  unload         \
         let every model nobody is using go (in the running app: Settings › Memory)"
    );
    ExitCode::from(2)
}

pub fn command(words: &[String]) -> ExitCode {
    use fusion_config::memory as prefs;
    let paths = Paths::from_env(&Env::process());
    let mut m = prefs::load(&paths);
    match (words.first().map(String::as_str), words.get(1)) {
        (None | Some("status"), _) => {}
        (Some("limit"), Some(v)) => match parse_size(v) {
            Some(mb) => m.limit_mb = mb,
            None => return usage(),
        },
        (Some("idle"), Some(v)) => match v.trim().parse() {
            Ok(n) => m.idle_minutes = n,
            Err(_) => return usage(),
        },
        (Some("unload"), _) => {
            eprintln!(
                "fusion memory: models are unloaded in the running app: Settings › Memory, or POST /api/memory/unload"
            );
            return ExitCode::SUCCESS;
        }
        _ => return usage(),
    }
    if !words.is_empty() && words[0] != "status" {
        match prefs::save(&paths, m) {
            Ok(saved) => m = saved,
            Err(e) => {
                eprintln!("fusion memory: {}", e.message);
                return ExitCode::FAILURE;
            }
        }
        println!(
            "(a running Fusion takes it at its next start, or set it in Settings › Memory to apply it now)"
        );
    }
    let limit = if m.limit_mb == 0 {
        "no limit".to_string()
    } else {
        fusion_memory::size(m.limit_mb * fusion_memory::MIB)
    };
    let idle = if m.idle_minutes == 0 {
        "never".to_string()
    } else {
        format!("after {} min unused", m.idle_minutes)
    };
    println!(
        "memory limit: {limit}; models unloaded: {idle}; this computer has {}; kept in {}",
        fusion_memory::size(fusion_memory::total_memory()),
        prefs::location(&paths)
    );
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::parse_size;

    #[test]
    fn sizes_as_typed() {
        assert_eq!(parse_size("8G"), Some(8192));
        assert_eq!(parse_size("1.5gb"), Some(1536));
        assert_eq!(parse_size("512M"), Some(512));
        assert_eq!(parse_size("4096"), Some(4096));
        assert_eq!(parse_size("off"), Some(0));
        assert_eq!(parse_size("lots"), None);
    }
}
