//! What a node of another platform gets to build Fusion (crossbuild.rs), for trying it by hand:
//! `cargo run --example print_build_script -- <install folder> <device> | sh` prints the build script;
//! `... -- --source out.tar.gz` writes the source bundle instead and prints its size.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--source") {
        let out = args.get(2).map(String::as_str).unwrap_or("source.tar.gz");
        match fusion_nodes::crossbuild::source_bundle(&fusion_nodes::crossbuild::source_root()) {
            Ok(gz) => match std::fs::write(out, &gz) {
                Ok(()) => println!("{out}: {} bytes", gz.len()),
                Err(e) => eprintln!("{out}: {e}"),
            },
            Err(e) => eprintln!("{}", e.message),
        }
        return;
    }
    let target = args.get(1).map(String::as_str).unwrap_or("$HOME/pytts");
    let device = args.get(2).map(String::as_str).unwrap_or("auto");
    print!("{}", fusion_nodes::crossbuild::build_script(target, device));
}
