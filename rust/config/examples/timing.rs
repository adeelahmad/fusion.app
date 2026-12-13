//! Rough timings of the cheap calls (cargo run --release --example timing).
use std::time::Instant;

use fusion_config::Env;
use fusion_config::path::{PurePath, which};
use fusion_config::settings::resolve_path;
use pycompat::Py;

fn time(label: &str, n: u32, mut f: impl FnMut()) {
    let t = Instant::now();
    for _ in 0..n {
        f();
    }
    println!(
        "{label:<20} {:>8.1} us",
        t.elapsed().as_secs_f64() * 1e6 / f64::from(n)
    );
}

fn main() {
    time("Env::process", 2000, || {
        std::hint::black_box(Env::process());
    });
    let env = Env::process();
    for p in ["a/b", "~/x", "~nouser/x", "~root/x"] {
        time(&format!("resolve {p}"), 2000, || {
            std::hint::black_box(resolve_path(&Py::Str(p.into()), &PurePath::new("/r"), &env).ok());
        });
    }
    time("which whisper-cli", 2000, || {
        std::hint::black_box(which("whisper-cli", &env));
    });
    time("one stat", 2000, || {
        std::hint::black_box(std::fs::metadata("/nonexistent/whisper-cli").is_ok());
    });
    println!(
        "PATH entries {}",
        env.get("PATH").unwrap_or("").split(':').count()
    );
    let paths = &*fusion_config::settings::PATHS;
    let root = PurePath::new("/tmp");
    time("find_whisper env", 500, || {
        std::hint::black_box(
            fusion_config::settings::find_whisper(
                &Py::Str("/usr/bin/env".into()),
                &root,
                paths,
                &env,
            )
            .ok(),
        );
    });
    time("find_whisper ''", 500, || {
        std::hint::black_box(
            fusion_config::settings::find_whisper(&Py::Str("".into()), &root, paths, &env).ok(),
        );
    });
    let home = paths.home.join("whisper.cpp");
    time("built_whisper", 500, || {
        std::hint::black_box(fusion_config::settings::built_whisper(&home));
    });
    time("which whisper-cpp", 500, || {
        std::hint::black_box(which("whisper-cpp", &env));
    });
    time("Env::only", 2000, || {
        std::hint::black_box(Env::only(&["HOME", "PATH"]));
    });
}
