//! A look at the restorers on a real picture (ADR-059), for a person to check by eye; not a test.
//!
//! `cargo run --release --example restore_probe -- <models folder> <picture> <out folder> [gfpgan|codeformer]`
//!
//! The models folder holds the files fusion-ml would download (real_esrgan_x2.onnx, gfpgan_1.4.onnx,
//! codeformer.onnx); it writes `faces.png` (the faces restored), `face-NNN.png` (each face at 512 × 512) and
//! `upscaled.png` (the picture's middle, a quarter of it, twice as large) into the out folder.

use std::path::PathBuf;
use std::time::Instant;

use fusion_images::image::{DynamicImage, imageops};
use fusion_images::infer::{self, Tensor};
use fusion_images::{decode, enhance, faces};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [models, picture, out, rest @ ..] = args.as_slice() else {
        return Err(
            "restore_probe <models folder> <picture> <out folder> [gfpgan|codeformer]".into(),
        );
    };
    let model = match rest.first().map(String::as_str) {
        Some("codeformer") => enhance::CODEFORMER,
        _ => enhance::GFPGAN,
    };
    fusion_ml::vision::set_models_dir(PathBuf::from(models));
    infer::set_runner(Box::new(|id, inputs| {
        let inputs = inputs
            .into_iter()
            .map(|t| (t.name, t.shape, t.data))
            .collect();
        let got = fusion_ml::vision::run(id, inputs).map_err(|e| e.0)?;
        Ok(got
            .into_iter()
            .map(|(name, shape, data)| Tensor { name, shape, data })
            .collect())
    }));
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let img = decode::first(&PathBuf::from(picture), None).map_err(|e| e.message)?;
    let t = Instant::now();
    let found = faces::detect(&img, &faces::Options::default()).map_err(|e| e.message)?;
    println!("{} faces in {:.1}s", found.len(), t.elapsed().as_secs_f32());
    let marks: Vec<_> = found.iter().map(|f| f.landmarks).collect();
    let t = Instant::now();
    let opts = enhance::Restore {
        model,
        ..enhance::Restore::default()
    };
    let r = enhance::restore_faces(&img.to_rgb8(), &marks, &opts, &|| false, &|_| {})
        .map_err(|e| e.message)?;
    println!("restored with {model} in {:.1}s", t.elapsed().as_secs_f32());
    let save = |i: DynamicImage, name: &str| i.save(out.join(name)).map_err(|e| e.to_string());
    save(DynamicImage::ImageRgb8(r.image), "faces.png")?;
    for (i, f) in r.faces.into_iter().enumerate() {
        if let Some(f) = f {
            save(DynamicImage::ImageRgb8(f), &format!("face-{i:03}.png"))?;
        }
    }
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    let part = imageops::crop_imm(&rgb, w / 4, h / 4, w / 2, h / 2).to_image();
    let t = Instant::now();
    let up = enhance::Upscale {
        scale: 2,
        ..enhance::Upscale::default()
    };
    let big = enhance::upscale(&part, &up, &|| false, &|_| {}).map_err(|e| e.message)?;
    println!(
        "upscaled {}x{} to {}x{} in {:.1}s",
        part.width(),
        part.height(),
        big.width(),
        big.height(),
        t.elapsed().as_secs_f32()
    );
    save(DynamicImage::ImageRgb8(part), "before.png")?;
    save(DynamicImage::ImageRgb8(big), "upscaled.png")
}
