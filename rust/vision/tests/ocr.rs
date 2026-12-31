//! Reading real text: needs the three model files in `FUSION_TEST_OCR_DIR` (checked against their pins), ffmpeg and a
//! font to draw the picture with; without them the test says so and passes.

use std::path::{Path, PathBuf};
use std::process::Command;

use fusion_vision::models;
use fusion_vision::ocr::Ocr;

fn font() -> Option<PathBuf> {
    [
        "/usr/share/fonts/truetype/crosextra/Carlito-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
}

fn picture(dir: &Path, font: &Path) -> Option<PathBuf> {
    let out = dir.join("slide.png");
    let draw = format!(
        "drawtext=fontfile={}:text='Quarterly budget review':fontsize=48:fontcolor=black:x=60:y=80,\
         drawtext=fontfile={}:text='Invoice 4721 approved':fontsize=48:fontcolor=black:x=60:y=220",
        font.display(),
        font.display()
    );
    let ok = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=white:size=900x360",
            "-frames:v",
            "1",
            "-vf",
        ])
        .arg(draw)
        .arg(&out)
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some(out)
}

#[test]
fn reads_the_lines_on_a_slide() {
    let Some(dir) = std::env::var_os("FUSION_TEST_OCR_DIR").map(PathBuf::from) else {
        eprintln!("skipped: FUSION_TEST_OCR_DIR isn't set");
        return;
    };
    assert!(
        models::present(&dir),
        "the models aren't in {}",
        dir.display()
    );
    for (p, _) in [models::FINDER, models::READER, models::LETTERS] {
        assert_eq!(
            models::sha256_of(&dir.join(p.name)).ok().as_deref(),
            Some(p.sha256)
        );
    }
    let Some(font) = font() else {
        eprintln!("skipped: no font to draw with");
        return;
    };
    let work = std::env::temp_dir().join(format!("fusion_vision_ocr_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&work);
    let Some(img) = picture(&work, &font) else {
        eprintln!("skipped: ffmpeg couldn't draw the picture");
        return;
    };
    let ocr = Ocr::shared(&dir, false).map_err(|e| e.0);
    assert!(ocr.is_ok(), "{ocr:?}", ocr = ocr.as_ref().err());
    let Ok(ocr) = ocr else { return };
    let lines = ocr.read_file(&img).map_err(|e| e.0);
    let _ = std::fs::remove_dir_all(&work);
    let Ok(lines) = lines else {
        panic!("{lines:?}");
    };
    let text: Vec<String> = lines.iter().map(|l| l.text.to_lowercase()).collect();
    let at = |w: &str| text.iter().position(|t| t.contains(w));
    let (Some(a), Some(b)) = (at("quarterly budget review"), at("invoice 4721 approved")) else {
        panic!("{text:?}");
    };
    assert!(a < b, "reading order: {text:?}");
    assert!(lines[a].bbox[1] < lines[b].bbox[1]);
    for l in &lines {
        assert!(
            l.bbox.iter().all(|v| (0.0..=1.0).contains(v)),
            "{:?}",
            l.bbox
        );
    }
}
