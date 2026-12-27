mod data;
mod input;
mod list;
mod source;

use std::process::ExitCode;

/// This input method's bundle id, which names its connection and its input source too.
const ID: &str = "local.fusion.inputmethod.Keyboard";

pub fn main() -> ExitCode {
    let said = if std::env::args().any(|a| a == "--register") {
        source::register().map(|on| println!("{}", if on { "on" } else { "registered" }))
    } else {
        input::run()
    };
    match said {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
