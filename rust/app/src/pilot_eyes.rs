//! What Fusion sees on the screen where an app names nothing (ADR-218): the words on the window's picture, read by
//! macOS's own text recognition, and what an icon means, by a small picture model on this computer. A picture is kept
//! only until the next one. Without the permission to see the screen, names come from the apps alone.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use fusion_images::icons;
use fusion_images::image::{DynamicImage, RgbImage, imageops};
use fusion_pilot::eyes::Eyes;
use fusion_pilot::screen::Frame;
use fusion_recorder::source::mac::still;

/// The picture of the window looked at last, and where it is.
struct Seen {
    img: RgbImage,
    at: Frame,
}

#[derive(Default)]
pub struct Sight {
    seen: Option<Seen>,
    /// What each icon was found to mean, by its app and its picture.
    known: HashMap<u64, Option<&'static str>>,
}

impl Sight {
    fn look(&mut self, at: Frame) -> Result<Option<&Seen>, String> {
        self.seen = still(at)?.and_then(|s| {
            RgbImage::from_raw(s.size.0, s.size.1, s.rgb).map(|img| Seen { img, at: s.at })
        });
        Ok(self.seen.as_ref())
    }
}

impl Eyes for Sight {
    fn words(&mut self, at: Frame) -> Result<Vec<(String, Frame)>, String> {
        let Some(s) = self.look(at)? else {
            return Ok(Vec::new());
        };
        let lines = fusion_vision::apple::read_rgb(s.img.as_raw(), s.img.dimensions())
            .map_err(|e| e.to_string())?;
        Ok(lines
            .into_iter()
            .map(|l| {
                let [x, y, w, h] = l.bbox;
                let f = [
                    s.at[0] + x * s.at[2],
                    s.at[1] + y * s.at[3],
                    w * s.at[2],
                    h * s.at[3],
                ];
                (l.text, f)
            })
            .collect())
    }

    fn icon(&mut self, app: &str, at: Frame) -> Option<String> {
        let s = self.seen.as_ref()?;
        let (kx, ky) = (
            f64::from(s.img.width()) / s.at[2],
            f64::from(s.img.height()) / s.at[3],
        );
        let (x, y) = ((at[0] - s.at[0]) * kx, (at[1] - s.at[1]) * ky);
        let (w, h) = (at[2] * kx, at[3] * ky);
        if x < 0.0
            || y < 0.0
            || x + w > f64::from(s.img.width())
            || y + h > f64::from(s.img.height())
        {
            return None;
        }
        let cut = imageops::crop_imm(&s.img, x as u32, y as u32, w as u32, h as u32).to_image();
        let mut key = DefaultHasher::new();
        (app, cut.dimensions(), cut.as_raw()).hash(&mut key);
        if self.known.len() > 2000 {
            self.known.clear();
        }
        self.known
            .entry(key.finish())
            .or_insert_with(|| icons::name(&DynamicImage::ImageRgb8(cut)))
            .map(String::from)
    }
}
