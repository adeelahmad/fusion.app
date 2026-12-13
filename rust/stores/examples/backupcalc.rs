//! What rust/stores' backups decide, for rust/tools/backup_parity.py: a JSON case a line in, a JSON
//! answer a line out (`{"fn": "kept", "names", "keep"}`, `{"fn": "next_at", "dest", "last", "now"}`,
//! `{"fn": "clean", "dest"}`, `{"fn": "stamp", "t"}`, `{"fn": "recovery", "text"}`).

use std::io::{BufRead as _, Write as _};

use fusion_reads::py::{dict, get_or_none as at, list, number, s};
use fusion_stores::backup;
use pycompat::Py;

fn answer(case: &Py) -> Py {
    match at(case, "fn").to_str().as_str() {
        "kept" => {
            let names: Vec<String> = match at(case, "names") {
                Py::List(v) => v.iter().map(Py::to_str).collect(),
                _ => Vec::new(),
            };
            let mut k: Vec<String> = backup::kept(&names, at(case, "keep")).into_iter().collect();
            k.sort();
            list(k.into_iter().map(s).collect())
        }
        "next_at" => backup::next_at(at(case, "dest"), at(case, "last"), number(at(case, "now")))
            .map_or(Py::None, Py::Float),
        "clean" => match backup::clean_destination(at(case, "dest"), true) {
            Ok(d) => d,
            Err(e) => dict([("error", s(e.message))]),
        },
        "stamp" => s(backup::stamp_name(number(at(case, "t")).unwrap_or(0.0))),
        "recovery" => match backup::recovery_bytes(&at(case, "text").to_str()) {
            Ok(b) => s(b.iter().map(|x| format!("{x:02x}")).collect::<String>()),
            Err(e) => dict([("error", s(e.message))]),
        },
        _ => Py::None,
    }
}

fn main() {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let a = pycompat::json_loads(&line).map_or(Py::None, |c| answer(&c));
        let _ = writeln!(
            out,
            "{}",
            pycompat::json_dumps(&a, true).unwrap_or_default()
        );
    }
}
