//! Makes `rust/images/data/icons.bin`, or measures it: drawings named `<meaning>.<set>.<theme>.png` (`next_track.lucide.l.png`)
//! in a folder, seen by CLIP's picture half. Meanings with an underscore for a space.
//!
//!   icon_prints make <drawings> <icons.bin>     the table from every set (one theme is enough: they look the same)
//!   icon_prints try <drawings> <others>         each family of sets named by the other families, and what is made of
//!                                               icons that mean something else
//!
//! CLIP's files are looked for in FUSION_MODELS_DIR, and downloaded there if they're missing.

use std::collections::BTreeMap;
use std::path::Path;

use fusion_images::image;
use fusion_images::{clip, icons, infer};

struct Drawing {
    name: String,
    set: String,
    v: Vec<f32>,
}

fn seen(dir: &Path) -> Vec<Drawing> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("the drawings' folder")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "png"))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| {
            let stem = p.file_stem()?.to_string_lossy().to_string();
            let mut parts = stem.split('.');
            let name = parts.next()?.replace('_', " ");
            let set = parts.next().unwrap_or("").to_string();
            let img = image::open(p).expect("a picture");
            let v = clip::embed_image(&icons::alone(&img)?).expect("CLIP");
            Some(Drawing { name, set, v })
        })
        .collect()
}

fn table(all: &[&Drawing]) -> Vec<u8> {
    let mut by: BTreeMap<&str, Vec<&Drawing>> = BTreeMap::new();
    for d in all {
        by.entry(&d.name).or_default().push(d);
    }
    let mut out = by
        .keys()
        .copied()
        .collect::<Vec<_>>()
        .join("|")
        .into_bytes();
    out.push(b'\n');
    for (n, ds) in by.values().enumerate() {
        for d in ds {
            let most = d.v.iter().fold(0f32, |a, x| a.max(x.abs()));
            out.push(n as u8);
            out.extend(
                d.v.iter()
                    .map(|x| ((x / most * 127.0).round() as i8).cast_unsigned()),
            );
        }
    }
    out
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if let Some(d) = std::env::var_os("FUSION_MODELS_DIR") {
        fusion_ml::vision::set_models_dir(d.into());
    }
    infer::set_runner(Box::new(|id, inputs| {
        let inputs = inputs
            .into_iter()
            .map(|t| (t.name, t.shape, t.data))
            .collect();
        let out = fusion_ml::vision::run(id, inputs).map_err(|e| e.0)?;
        Ok(out
            .into_iter()
            .map(|(name, shape, data)| infer::Tensor { name, shape, data })
            .collect())
    }));
    let all = seen(Path::new(&a[2]));
    if a[1] == "make" {
        let one: Vec<&Drawing> = all.iter().collect();
        let t = table(&one);
        println!("{} drawings, {} bytes", one.len(), t.len());
        std::fs::write(&a[3], t).expect("written");
        return;
    }
    let others = seen(Path::new(&a[3]));
    let family = |s: &str| s[..2].to_string();
    for held in ["lu", "ma", "ph"] {
        let refs: Vec<&Drawing> = all.iter().filter(|d| family(&d.set) != held).collect();
        let k = icons::Known::read(&table(&refs));
        let test: Vec<&Drawing> = all.iter().filter(|d| family(&d.set) == held).collect();
        for at in [0.0, 0.01, 0.015, 0.02, 0.03] {
            let said: Vec<(&str, &str)> = test
                .iter()
                .filter_map(|d| {
                    k.nearest(&d.v)
                        .filter(|n| n.1 >= at)
                        .map(|n| (n.0, d.name.as_str()))
                })
                .collect();
            let right = said.iter().filter(|(a, b)| a == b).count();
            let wrongly = others
                .iter()
                .filter(|d| k.nearest(&d.v).is_some_and(|n| n.1 >= at))
                .count();
            println!(
                "{held} at {at}: {} of {} named, {right} right; {wrongly} of {} others named",
                said.len(),
                test.len(),
                others.len()
            );
        }
    }
}
