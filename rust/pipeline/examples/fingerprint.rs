//! `fingerprint <file> <kwargs json>`: pipeline.py's fingerprint of a file under Settings(**kwargs).
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let kwargs = pycompat::json_loads(&a[2]).expect("kwargs");
    let cfg =
        fusion_config::settings::Settings::from_kwargs(&kwargs, &fusion_config::settings::PATHS)
            .expect("settings");
    println!(
        "{}",
        fusion_pipeline::markers::fingerprint(&cfg, std::path::Path::new(&a[1])).expect("stat")
    );
}
