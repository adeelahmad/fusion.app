//! A cut-out followed from frame to frame (EdgeTAM, a small Segment Anything 2): shown a thing once, by its
//! cut-out, a box around it or places on it, it cuts the same thing out of each frame after, and says when it is out
//! of sight. It remembers the first frame and the last, so a look-alike beside the thing isn't taken for it.

use image::{DynamicImage, RgbImage};

use super::{Outside, Region, cutouts, odd};
use crate::Result;
use crate::infer::{self, Tensor};
use crate::masks::Mask;

/// The name the cut-outs are stored under.
pub const MODEL_NAME: &str = "edgetam-512";

/// Which of the model's sizes looks: what a frame is made to fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Size {
    /// 256 pixels a side: several times quicker, for a live camera.
    Quick,
    /// 512 pixels a side: finer edges, and small things.
    #[default]
    Fine,
}

impl Size {
    pub fn model_name(self) -> &'static str {
        match self {
            Size::Quick => "edgetam-256",
            Size::Fine => MODEL_NAME,
        }
    }

    fn side(self) -> usize {
        match self {
            Size::Quick => 256,
            Size::Fine => 512,
        }
    }

    /// The side of the mask the model gives.
    fn low(self) -> usize {
        self.side() / 4
    }

    /// The side of the grid it thinks in.
    fn grid(self) -> usize {
        self.side() / 16
    }

    fn part(self, name: &str) -> String {
        let id = match self {
            Size::Quick => "mp-tracker-quick",
            Size::Fine => "mp-tracker",
        };
        format!("{id}/mask_tracker.xpak/{name}")
    }
}

/// How much it remembers: this many pieces of 64 numbers.
const KEPT: usize = 1088;

/// What to follow, in the picture's pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    /// A box around it: x, y, width, height.
    Box(f32, f32, f32, f32),
    /// Places on it (true) and on what isn't it.
    Places(Vec<(f32, f32, bool)>),
    /// Its cut-out in this frame.
    Mask(Mask),
}

/// A frame as the model sees it, read once however many things are followed in it.
pub struct Frame {
    size: Size,
    img: RgbImage,
    vision: Tensor,
    fine: Tensor,
    finer: Tensor,
}

impl Frame {
    pub fn see(img: &DynamicImage) -> Result<Frame> {
        Frame::sized(img, Size::Fine)
    }

    pub fn sized(img: &DynamicImage, size: Size) -> Result<Frame> {
        let id = size.part("image_encoder.tflite");
        let side = size.side();
        let img = img.to_rgb8();
        let input = Region::whole(&img).cut(&img, side, side, (0.0, 255.0), Outside::Edge);
        let mut seen = infer::run(&id, vec![input])?;
        Ok(Frame {
            vision: take(&mut seen, "vision_features", &id)?,
            fine: take(&mut seen, "high_res_feats_0", &id)?,
            finer: take(&mut seen, "high_res_feats_1", &id)?,
            img,
            size,
        })
    }
}

/// A thing being followed.
pub struct Followed {
    label: String,
    memory: Tensor,
    held: Tensor,
}

fn named(name: &str, shape: &[usize], data: Vec<f32>) -> Tensor {
    Tensor {
        name: name.into(),
        shape: shape.to_vec(),
        data,
    }
}

fn take(out: &mut Vec<Tensor>, name: &str, id: &str) -> Result<Tensor> {
    let at = out
        .iter()
        .position(|t| t.name == name)
        .ok_or_else(|| odd(id))?;
    Ok(out.swap_remove(at))
}

fn called(mut t: Tensor, name: &str) -> Tensor {
    t.name = name.into();
    t
}

impl Followed {
    /// Starts on the frame where the thing is shown; gives the thing and its cut-out there (None: nothing there).
    pub fn start(frame: &Frame, shown: &Shown, label: &str) -> Result<Option<(Followed, Mask)>> {
        let mut thing = Followed {
            label: label.to_string(),
            memory: named("", &[1, KEPT, 64], vec![0.0; KEPT * 64]),
            held: named("", &[1, KEPT], vec![0.0; KEPT]),
        };
        let mask = thing.look(frame, Some(shown))?;
        Ok(mask.map(|m| (thing, m)))
    }

    /// The same thing put right on a frame: what is at each place joins its cut-out (true) or leaves it. It is
    /// followed from here as it looks now.
    pub fn better(&mut self, frame: &Frame, places: &[(f32, f32, bool)]) -> Result<Option<Mask>> {
        // (a cut-out of a large picture has fewer dots than the picture)
        let mut cut = self.look(frame, None)?;
        for &(x, y, on) in places {
            let at = Shown::Places(vec![(x, y, true)]);
            let Some((_, there)) = Followed::start(frame, &at, &self.label)? else {
                continue;
            };
            let Some(now) = &cut else {
                cut = on.then_some(there);
                continue;
            };
            let rows: Vec<bool> = now
                .decode()
                .iter()
                .zip(there.decode())
                .map(|(was, here)| if on { *was || here } else { *was && !here })
                .collect();
            // (what's there is all of the thing: taking it away would leave nothing to follow)
            if let Some(next) = Mask::of(&self.label, 1.0, &rows, now.size) {
                cut = Some(next);
            }
        }
        let Some(cut) = cut else {
            return Ok(None);
        };
        let again = Followed::start(frame, &Shown::Mask(cut), &self.label)?;
        Ok(again.map(|(thing, mask)| {
            *self = thing;
            mask
        }))
    }

    /// The thing cut out of the next frame, None when it is out of sight (it is looked for again in the frame
    /// after).
    pub fn next(&mut self, frame: &Frame) -> Result<Option<Mask>> {
        self.look(frame, None)
    }

    fn look(&mut self, frame: &Frame, shown: Option<&Shown>) -> Result<Option<Mask>> {
        let img = &frame.img;
        let whole = Region::whole(img);
        let size = frame.size;
        let (low, grid) = (size.low(), size.grid());
        let side = size.side() as f32;

        // where it is shown: up to eight places, each with what it is (1 on it, 0 not, 2 and 3 a box's corners)
        let (kx, ky) = (side / img.width() as f32, side / img.height() as f32);
        let mut places: Vec<(f32, f32, f32)> = match shown {
            None | Some(Shown::Mask(_)) => Vec::new(),
            Some(Shown::Box(x, y, w, h)) => vec![(*x, *y, 2.0), (x + w, y + h, 3.0)],
            Some(Shown::Places(p)) => p
                .iter()
                .take(8)
                .map(|p| (p.0, p.1, f32::from(u8::from(p.2))))
                .collect(),
        };
        places.resize(8, (0.0, 0.0, -1.0));
        let places_id = size.part("prompt_encoder_sparse.tflite");
        let sparse = infer::run(
            &places_id,
            vec![
                named(
                    "points",
                    &[1, 8, 2],
                    places.iter().flat_map(|p| [p.0 * kx, p.1 * ky]).collect(),
                ),
                named(
                    "point_labels",
                    &[1, 8],
                    places.iter().map(|p| p.2).collect(),
                ),
            ],
        )?
        .pop()
        .ok_or_else(|| odd(&places_id))?;
        // its cut-out, as the model's square sees it: 1 on it, 0 elsewhere
        let given = match shown {
            Some(Shown::Mask(m)) => Some(m.square(size.side())),
            _ => None,
        };
        let dense_id = size.part("prompt_encoder_dense.tflite");
        let dense = match &given {
            Some(on) => {
                infer::run(
                    &dense_id,
                    vec![Tensor::new(
                        vec![1, size.side(), size.side(), 1],
                        on.clone(),
                    )],
                )?
                .pop()
                .ok_or_else(|| odd(&dense_id))?
                .data
            }
            None => table(&size.part("no_mask_embed.pb"))?
                .data
                .repeat(grid * grid),
        };
        let first = vec![f32::from(u8::from(shown.is_some()))];

        let cut_id = size.part("mask_decoder.tflite");
        let mut out = infer::run(
            &cut_id,
            vec![
                called(frame.vision.clone(), "vision_features"),
                called(table(&size.part("vision_pos_enc.pb"))?, "vision_pos_enc"),
                called(frame.fine.clone(), "high_res_feats_0"),
                called(frame.finer.clone(), "high_res_feats_1"),
                called(self.memory.clone(), "memory_features"),
                // (the model has these places built in, and reads nothing here)
                named(
                    "memory_position_encoding",
                    &[1, KEPT, 64],
                    vec![0.0; KEPT * 64],
                ),
                called(self.held.clone(), "memory_mask"),
                called(sparse, "sparse_embeddings"),
                named("dense_embeddings", &[1, grid, grid, 256], dense),
                named("is_reference_frame", &[1], first.clone()),
            ],
        )?;
        let mut logits = take(&mut out, "low_res_mask_logits", &cut_id)?;
        let sure = take(&mut out, "iou_predictions", &cut_id)?;
        let mut sight = take(&mut out, "object_score_logits", &cut_id)?;
        let token = take(&mut out, "sam_output_token", &cut_id)?;
        if logits.data.len() != low * low || sight.data.is_empty() || sure.data.is_empty() {
            return Err(odd(&cut_id));
        }
        if let Some(Shown::Mask(m)) = shown {
            // the cut-out given is the truth: it is what is remembered
            logits.data = m.square(low).iter().map(|v| v * 20.0 - 10.0).collect();
            sight.data[0] = 10.0;
        }
        let mask = (sight.data[0] > 0.0).then(|| {
            let mut m = cutouts::paste(img, whole, &logits.data, low, low, 0.0);
            m.label.clone_from(&self.label);
            m.score = sure.data[0].clamp(0.0, 1.0);
            m
        });

        let keep_id = size.part("memory_encoder.tflite");
        let mut kept = infer::run(
            &keep_id,
            vec![
                frame.vision.clone(),
                called(logits, "mask_logits"),
                called(token, "sam_output_token"),
                called(sight, "object_score_logits"),
                named("is_reference_frame", &[1], first),
                called(self.memory.clone(), "current_memories"),
                called(self.held.clone(), "current_memory_mask"),
            ],
        )?;
        self.memory = take(&mut kept, "updated_memories", &keep_id)?;
        self.held = take(&mut kept, "updated_memory_mask", &keep_id)?;
        Ok(mask.filter(|m| m.area > 0.0))
    }
}

/// A table of numbers kept in the bundle.
fn table(id: &str) -> Result<Tensor> {
    infer::run(id, Vec::new())?.pop().ok_or_else(|| odd(id))
}
