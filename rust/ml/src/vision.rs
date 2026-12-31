//! The picture models (P10, ADR-048) on ONNX Runtime: one session per model, loaded on first use and kept. The app
//! hands [`run`] to fusion-images as its model runner, so the picture nodes never see ort.
//!
//! - `yunet`: face detection (OpenCV's model zoo, MIT), built in (230 KB).
//! - `sface`: face prints for recognition (OpenCV's model zoo, Apache-2.0), 39 MB downloaded into the models folder
//!   ([`set_models_dir`]) the first time it runs, pinned by size and SHA-256 (`models.rs`).
//! - `clip-vision` and, through [`embed_texts`], `clip-text`: OpenAI's CLIP ViT-B/32 (MIT), quantized (89 + 65 MB),
//!   downloaded the same way, for search by words and zero-shot tags.
//! - `yolox`: everyday objects (Megvii's YOLOX-S, OpenCV's model zoo, Apache-2.0), 36 MB, downloaded the same way.
//! - `owlv2`: what a person names, found in a picture (Google's OWLv2, Apache-2.0), quantized (155 MB), through
//!   [`run_prompted`], which reads the words with its own word list.
//! - `nsfw-vit`: whether a picture shows nudity (AdamCodd's ViT, Apache-2.0), quantized (88 MB), downloaded the same
//!   way.
//! - `real-esrgan-x2`, `real-esrgan-x4` (BSD-3-Clause), `gfpgan-1.4` (Apache-2.0) and `codeformer` (S-Lab, non-commercial,
//!   only when picked): the upscalers and face restorers (ADR-059), downloaded the same way. They are large, so each
//!   takes its place in Fusion's memory limit (ADR-053) when it loads and is let go when room is needed or it has sat
//!   idle; the others stay loaded.
//! - `florence-vision`, `florence-embed`, `florence-encoder`, `florence-decoder`: Microsoft's Florence-2 base (MIT),
//!   quantized (275 MB in all), run by [`crate::florence`]; large, so loaded and let go as the upscalers are.
//! - `vitpose`: body pose, 17 points per person (ViTPose base, Apache-2.0), quantized (87 MB); `gaze`: where a face
//!   looks (MobileGaze MobileOne-S0, MIT; 5 MB); `slimsam-encoder` and `slimsam-decoder`: Segment Anything's
//!   cut-outs (SlimSAM-77, Apache-2.0; 14 MB in all). Downloaded the same way (ADR-088).
//! - `mp-...`: Google's MediaPipe models (ADR-135), downloaded the same way, turned into ONNX in memory
//!   ([`crate::litert`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;

use crate::{MlError, Model, Result};

/// YuNet, re-exported upstream with a free height and width (SHA-256 ebafce4e…22f0f0; `models/LICENSE-YUNET`).
pub const YUNET: &[u8] = include_bytes!("../models/face_detection_yunet_2026may.onnx");

/// One tensor: its name, shape and values.
pub type Named = (String, Vec<usize>, Vec<f32>);

type Shared = Arc<Mutex<Session>>;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Where downloaded picture models are kept (`<home>/models`); the first call stays.
pub fn set_models_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// A downloaded model's file, fetched (and checked) the first time.
pub(crate) fn downloaded(id: &str) -> Result<PathBuf> {
    let m =
        crate::models::model(id).ok_or_else(|| MlError(format!("{id} isn't a listed model")))?;
    let dir = DIR
        .get()
        .ok_or_else(|| MlError(format!("{id} has no models folder to be downloaded into")))?;
    let dest = dir.join(m.file);
    // (a file at least this long is taken as whole: a small model's own size)
    let least = match m.source {
        crate::models::Source::Download { size, .. } => size.min(1_000_000),
        _ => 1_000_000,
    };
    crate::models::get(id, &dest, least, &|line| eprintln!("fusion: {line}"))
}

fn sessions() -> &'static Mutex<HashMap<String, Shared>> {
    static S: OnceLock<Mutex<HashMap<String, Shared>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The large picture models, with what running one needs beyond its file (MiB). Every downloaded model loads under
/// Fusion's memory limit and is unloaded when room is needed; the others need about [`EXTRA_MB`].
const HEAVY: &[(&str, u64)] = &[
    ("real-esrgan-x2", 600),
    ("real-esrgan-x4", 700),
    ("gfpgan-1.4", 700),
    ("codeformer", 800),
    // Florence-2's four graphs (ADR-071)
    ("florence-vision", 400),
    ("florence-embed", 50),
    ("florence-encoder", 150),
    ("florence-decoder", 300),
];

/// What running a smaller model needs beyond its file (MiB).
const EXTRA_MB: u64 = 150;

/// The smaller models [`load`] knows.
const SMALL: &[&str] = &[
    "sface",
    "clip-vision",
    "clip-text",
    "siglip2-vision",
    "yolox",
    "owlv2",
    "nsfw-vit",
    "vitpose",
    "gaze",
    "slimsam-encoder",
    "slimsam-decoder",
    "names-english",
    "names-many",
];

type Kept = (Shared, fusion_memory::Resident);

fn kept() -> &'static Mutex<HashMap<String, Kept>> {
    static H: OnceLock<Mutex<HashMap<String, Kept>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Let a model go when the memory limit needs the room: not while it runs (someone holds its session).
fn unload_kept(id: &str) -> bool {
    let Ok(mut map) = kept().try_lock() else {
        return false;
    };
    if map.get(id).is_some_and(|(s, _)| Arc::strong_count(s) > 1) {
        return false;
    }
    map.remove(id).is_some()
}

pub(crate) fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(4)
}

/// A model's session: loaded once there's room for it under the memory limit (waiting up to 15 minutes for
/// other work), kept until the room is needed.
pub(crate) fn load_kept(id: &str, extra_mb: u64) -> Result<Shared> {
    let here = |map: &HashMap<String, Kept>| {
        map.get(id).map(|(s, kept)| {
            kept.touch();
            s.clone()
        })
    };
    if let Some(s) = here(
        &kept()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    ) {
        return Ok(s);
    }
    let path = downloaded(id)?;
    let lease = fusion_memory::admit(
        &format!("the {id} model"),
        fusion_memory::model_size(&path, extra_mb * fusion_memory::MIB),
        std::time::Duration::from_secs(15 * 60),
    )
    .map_err(|e| MlError(e.to_string()))?;
    let mut map = kept()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(s) = here(&map) {
        return Ok(s);
    }
    let s = Arc::new(Mutex::new(crate::session(Model::File(&path), threads())?));
    let key = id.to_string();
    map.insert(
        id.to_string(),
        (s.clone(), lease.keep(move || unload_kept(&key))),
    );
    Ok(s)
}

pub(crate) fn load(id: &str) -> Result<Shared> {
    if let Some(&(_, extra)) = HEAVY.iter().find(|(h, _)| *h == id) {
        return load_kept(id, extra);
    }
    if SMALL.contains(&id) {
        return load_kept(id, EXTRA_MB);
    }
    let mut all = sessions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(s) = all.get(id) {
        return Ok(s.clone());
    }
    let threads = threads();
    let session = match id {
        // (it's in the program and small: kept for good)
        "yunet" => crate::session(Model::Bytes(YUNET), threads)?,
        _ if id.starts_with(crate::litert::PREFIX) => crate::litert::session(id, threads)?,
        _ => return Err(MlError(format!("{id} isn't a picture model Fusion runs"))),
    };
    let s = Arc::new(Mutex::new(session));
    all.insert(id.to_string(), s.clone());
    Ok(s)
}

/// The type a model's input takes when it isn't f32: [`run`] converts the f32 it is handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wide {
    No,
    F64,
    I64,
    I32,
    Bool,
}

/// Runs the picture model `id`: each input goes to the model's input of its name (an empty name: the input in that
/// place); the outputs come back in the model's order, with their names.
pub fn run(id: &str, inputs: Vec<Named>) -> Result<Vec<Named>> {
    if id.starts_with(crate::litert::PREFIX)
        && let Some(tables) = crate::litert::tables(id)?
    {
        return Ok(tables);
    }
    let shared = load(id)?;
    let mut session = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // each input's name and the type it takes when that isn't f32
    let names: Vec<(String, Wide)> = session
        .inputs()
        .iter()
        .map(|i| {
            let wide = match i.dtype().tensor_type() {
                Some(ort::value::TensorElementType::Float64) => Wide::F64,
                Some(ort::value::TensorElementType::Int64) => Wide::I64,
                Some(ort::value::TensorElementType::Int32) => Wide::I32,
                Some(ort::value::TensorElementType::Bool) => Wide::Bool,
                _ => Wide::No,
            };
            (i.name().to_string(), wide)
        })
        .collect();
    let mut feed: Vec<(String, ort::value::DynValue)> = Vec::with_capacity(inputs.len());
    for (n, (name, shape, data)) in inputs.into_iter().enumerate() {
        let name = if name.is_empty() {
            names
                .get(n)
                .map(|(name, _)| name.clone())
                .ok_or_else(|| MlError(format!("{id} takes {} inputs", names.len())))?
        } else {
            name
        };
        // (an input the model takes as f64, CodeFormer's `weight`, is widened; one it takes as i64, Segment
        // Anything's point labels, is rounded)
        let wide = names
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(Wide::No, |(_, w)| *w);
        let value = match wide {
            Wide::F64 => {
                let wide: Vec<f64> = data.into_iter().map(f64::from).collect();
                Tensor::from_array((shape, wide))?.into_dyn()
            }
            Wide::I64 => {
                let whole: Vec<i64> = data.into_iter().map(|v| v.round() as i64).collect();
                Tensor::from_array((shape, whole))?.into_dyn()
            }
            Wide::I32 => {
                let whole: Vec<i32> = data.into_iter().map(|v| v.round() as i32).collect();
                Tensor::from_array((shape, whole))?.into_dyn()
            }
            Wide::Bool => {
                let yes: Vec<bool> = data.into_iter().map(|v| v != 0.0).collect();
                Tensor::from_array((shape, yes))?.into_dyn()
            }
            Wide::No => Tensor::from_array((shape, data))?.into_dyn(),
        };
        feed.push((name, value));
    }
    let out = session.run(feed)?;
    let mut got = Vec::with_capacity(out.len());
    for (name, v) in out.iter() {
        let (shape, data) = v.try_extract_tensor::<f32>()?;
        let shape = shape
            .iter()
            .map(|&d| usize::try_from(d).unwrap_or(0))
            .collect();
        got.push((name.to_string(), shape, data.to_vec()));
    }
    Ok(got)
}

/// A word list, read once: `max` tokens at most, padded to `max` when `pad` (OWLv2 takes a fixed 16).
pub(crate) fn tokenizer(
    id: &'static str,
    max: usize,
    pad: bool,
) -> Result<&'static tokenizers::Tokenizer> {
    static T: OnceLock<Mutex<HashMap<&'static str, &'static tokenizers::Tokenizer>>> =
        OnceLock::new();
    let all = T.get_or_init(|| Mutex::new(HashMap::new()));
    let mut all = all
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(t) = all.get(id) {
        return Ok(t);
    }
    let path = downloaded(id)?;
    let mut t = tokenizers::Tokenizer::from_file(&path)
        .map_err(|e| MlError(format!("{id} ({}): {e}", path.display())))?;
    t.with_truncation(Some(tokenizers::TruncationParams {
        max_length: max,
        ..tokenizers::TruncationParams::default()
    }))
    .map_err(|e| MlError(format!("{id}: {e}")))?;
    t.with_padding(pad.then(|| tokenizers::PaddingParams {
        strategy: tokenizers::PaddingStrategy::Fixed(max),
        pad_id: 0,
        ..tokenizers::PaddingParams::default()
    }));
    let t: &'static tokenizers::Tokenizer = Box::leak(Box::new(t));
    all.insert(id, t);
    Ok(t)
}

fn clip_tokenizer() -> Result<&'static tokenizers::Tokenizer> {
    tokenizer("clip-tokenizer", 77, false)
}

/// Runs a model that reads words beside a picture (`owlv2`): the texts go in as its `input_ids` and
/// `attention_mask` (one row each, read with its own word list), the other inputs as [`run`] takes them; the outputs
/// come back as [`run`] gives them.
pub fn run_prompted(id: &str, texts: &[String], inputs: Vec<Named>) -> Result<Vec<Named>> {
    let tok = match id {
        "owlv2" => tokenizer("owlv2-tokenizer", 16, true)?,
        _ => {
            return Err(MlError(format!(
                "{id} isn't a picture model Fusion runs with words"
            )));
        }
    };
    if texts.is_empty() {
        return Err(MlError(format!(
            "{id} needs at least one thing to look for"
        )));
    }
    let mut ids = Vec::new();
    let mut mask = Vec::new();
    for text in texts {
        let enc = tok
            .encode(text.as_str(), true)
            .map_err(|e| MlError(format!("{id}'s word list: {e}")))?;
        ids.extend(enc.get_ids().iter().map(|&x| i64::from(x)));
        mask.extend(enc.get_attention_mask().iter().map(|&x| i64::from(x)));
    }
    let width = ids.len() / texts.len();
    let shared = load(id)?;
    let mut session = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut feed: Vec<(String, ort::value::DynValue)> = vec![
        (
            "input_ids".to_string(),
            Tensor::from_array(([texts.len(), width], ids))?.into_dyn(),
        ),
        (
            "attention_mask".to_string(),
            Tensor::from_array(([texts.len(), width], mask))?.into_dyn(),
        ),
    ];
    for (name, shape, data) in inputs {
        feed.push((name, Tensor::from_array((shape, data))?.into_dyn()));
    }
    let out = session.run(feed)?;
    let mut got = Vec::with_capacity(out.len());
    for (name, v) in out.iter() {
        let (shape, data) = v.try_extract_tensor::<f32>()?;
        let shape = shape
            .iter()
            .map(|&d| usize::try_from(d).unwrap_or(0))
            .collect();
        got.push((name.to_string(), shape, data.to_vec()));
    }
    Ok(got)
}

/// One vector per text from a text model (`clip-text`): its `text_embeds`, as the model gives it.
pub fn embed_texts(id: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
    if id != "clip-text" {
        return Err(MlError(format!(
            "{id} isn't a text model Fusion runs for pictures"
        )));
    }
    let tok = clip_tokenizer()?;
    let shared = load(id)?;
    let mut session = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let names: Vec<String> = session
        .inputs()
        .iter()
        .map(|i| i.name().to_string())
        .collect();
    let mut out = Vec::with_capacity(texts.len());
    for text in texts {
        let enc = tok
            .encode(text.as_str(), true)
            .map_err(|e| MlError(format!("CLIP's word list: {e}")))?;
        let ids: Vec<i64> = enc.get_ids().iter().map(|&x| i64::from(x)).collect();
        let shape = [1, ids.len()];
        let mut feed = vec![(
            "input_ids".to_string(),
            Tensor::from_array((shape, ids.clone()))?,
        )];
        if names.iter().any(|n| n == "attention_mask") {
            feed.push((
                "attention_mask".to_string(),
                Tensor::from_array((shape, vec![1i64; ids.len()]))?,
            ));
        }
        let res = session.run(feed)?;
        let v = match res.get("text_embeds") {
            Some(v) => v,
            None => &res[0],
        };
        let (_, data) = v.try_extract_tensor::<f32>()?;
        out.push(data.to_vec());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yunet_runs_and_finds_no_face_in_a_grey_picture() {
        let (w, h) = (64usize, 32usize);
        let out = run(
            "yunet",
            vec![(String::new(), vec![1, 3, h, w], vec![128.0; 3 * w * h])],
        )
        .unwrap();
        assert_eq!(
            out.len(),
            12,
            "{:?}",
            out.iter().map(|o| &o.0).collect::<Vec<_>>()
        );
        // cls_8 and obj_8 have a score per stride-8 cell; no cell is a face on a flat grey picture
        assert_eq!(out[0].2.len(), (w / 8) * (h / 8));
        let faces = out[0].2.iter().zip(&out[3].2);
        assert!(
            faces
                .clone()
                .all(|(c, o)| (c.clamp(0.0, 1.0) * o.clamp(0.0, 1.0)).sqrt() < 0.5),
            "{:?}",
            faces.collect::<Vec<_>>()
        );
        assert!(run("nope", vec![]).is_err());
    }

    /// SFace from a folder that already holds it (`FUSION_SFACE_DIR`): CI doesn't download 39 MB for this.
    #[test]
    fn sface_gives_128_numbers_for_a_crop() {
        let Some(dir) = std::env::var_os("FUSION_SFACE_DIR") else {
            return;
        };
        set_models_dir(PathBuf::from(dir));
        let out = run(
            "sface",
            vec![(
                String::new(),
                vec![1, 3, 112, 112],
                vec![128.0; 3 * 112 * 112],
            )],
        )
        .unwrap();
        assert_eq!(out[0].2.len(), 128, "{:?}", out[0].1);
    }

    /// CLIP from a folder that already holds it (`FUSION_CLIP_DIR`): a red square reads as red, not as a dog.
    #[test]
    fn clip_reads_a_picture_and_words() {
        let Some(dir) = std::env::var_os("FUSION_CLIP_DIR") else {
            return;
        };
        set_models_dir(PathBuf::from(dir));
        let words = embed_texts(
            "clip-text",
            &["a red square".into(), "a photo of a dog".into()],
        )
        .unwrap();
        assert_eq!(words[0].len(), 512);
        // a red 224 px picture, normalised as CLIP's preprocessor does
        let (mean, std) = (
            [0.481_454_66f32, 0.457_827_5, 0.408_210_73],
            [0.268_629_54f32, 0.261_302_6, 0.275_777_1],
        );
        let mut px = Vec::with_capacity(3 * 224 * 224);
        for (c, v) in [1.0f32, 0.0, 0.0].iter().enumerate() {
            px.extend(std::iter::repeat_n((v - mean[c]) / std[c], 224 * 224));
        }
        let out = run(
            "clip-vision",
            vec![(String::new(), vec![1, 3, 224, 224], px)],
        )
        .unwrap();
        let img = &out.iter().find(|o| o.0 == "image_embeds").unwrap().2;
        let cos = |a: &[f32], b: &[f32]| {
            let d: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
            d / (a.iter().map(|x| x * x).sum::<f32>().sqrt()
                * b.iter().map(|x| x * x).sum::<f32>().sqrt())
        };
        assert!(
            cos(img, &words[0]) > cos(img, &words[1]),
            "{} {}",
            cos(img, &words[0]),
            cos(img, &words[1])
        );
    }

    /// YOLOX and OWLv2 from a folder that already holds them (`FUSION_DETECT_DIR`): the shapes they give.
    #[test]
    fn yolox_and_owlv2_answer_in_their_shapes() {
        let Some(dir) = std::env::var_os("FUSION_DETECT_DIR") else {
            return;
        };
        set_models_dir(PathBuf::from(dir));
        let out = run(
            "yolox",
            vec![(
                String::new(),
                vec![1, 3, 640, 640],
                vec![114.0; 3 * 640 * 640],
            )],
        )
        .unwrap();
        assert_eq!(out[0].1, vec![1, 8400, 85]);
        let out = run_prompted(
            "owlv2",
            &["a cat".into(), "a red square".into()],
            vec![(
                "pixel_values".into(),
                vec![1, 3, 960, 960],
                vec![0.0; 3 * 960 * 960],
            )],
        )
        .unwrap();
        let logits = out.iter().find(|o| o.0 == "logits").unwrap();
        assert_eq!(logits.1, vec![1, 3600, 2]);
        let boxes = out.iter().find(|o| o.0 == "pred_boxes").unwrap();
        assert_eq!(boxes.1, vec![1, 3600, 4]);
        assert!(run_prompted("yolox", &["x".into()], vec![]).is_err());
    }

    /// ViTPose, MobileGaze and SlimSAM from a folder that already holds them (`FUSION_BODY_DIR`): the shapes they
    /// give, and Segment Anything's point labels go in as i64.
    #[test]
    fn pose_gaze_and_sam_answer_in_their_shapes() {
        let Some(dir) = std::env::var_os("FUSION_BODY_DIR") else {
            return;
        };
        set_models_dir(PathBuf::from(dir));
        let out = run(
            "vitpose",
            vec![(
                String::new(),
                vec![1, 3, 256, 192],
                vec![0.0; 3 * 256 * 192],
            )],
        )
        .unwrap();
        assert_eq!(out[0].1, vec![1, 17, 64, 48]);
        let out = run(
            "gaze",
            vec![(
                String::new(),
                vec![1, 3, 448, 448],
                vec![0.0; 3 * 448 * 448],
            )],
        )
        .unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].2.len(), 90);
        let enc = run(
            "slimsam-encoder",
            vec![(
                String::new(),
                vec![1, 3, 1024, 1024],
                vec![0.0; 3 * 1024 * 1024],
            )],
        )
        .unwrap();
        assert_eq!(enc[0].1, vec![1, 256, 64, 64]);
        let mut feed = vec![
            (
                "input_points".to_string(),
                vec![1, 1, 1, 2],
                vec![512.0, 512.0],
            ),
            ("input_labels".to_string(), vec![1, 1, 1], vec![1.0]),
        ];
        feed.extend(enc);
        let dec = run("slimsam-decoder", feed).unwrap();
        let masks = dec.iter().find(|o| o.0 == "pred_masks").unwrap();
        assert_eq!(masks.1, vec![1, 1, 3, 256, 256]);
    }

    /// The upscalers and face restorers on their real files, when a folder holding them is given
    /// (`FUSION_TEST_PICTURE_MODELS`: real_esrgan_x2.onnx, gfpgan_1.4.onnx, codeformer.onnx); skipped otherwise, so
    /// CI downloads nothing.
    #[test]
    fn restorers_and_upscalers_run_on_their_real_files() {
        let Some(dir) = std::env::var_os("FUSION_TEST_PICTURE_MODELS") else {
            return;
        };
        set_models_dir(PathBuf::from(dir));
        let out = run(
            "real-esrgan-x2",
            vec![(String::new(), vec![1, 3, 16, 24], vec![0.5; 3 * 16 * 24])],
        )
        .unwrap();
        assert_eq!(out[0].1, vec![1, 3, 32, 48]);
        assert!(
            out[0].2.iter().all(|v| (v - 0.5).abs() < 0.1),
            "a flat grey stays grey"
        );
        let face = vec![0.0; 3 * 512 * 512];
        let out = run(
            "gfpgan-1.4",
            vec![(String::new(), vec![1, 3, 512, 512], face.clone())],
        )
        .unwrap();
        assert_eq!(out[0].1, vec![1, 3, 512, 512]);
        // CodeFormer's weight is a f64 scalar: widened here
        let out = run(
            "codeformer",
            vec![
                ("input".into(), vec![1, 3, 512, 512], face),
                ("weight".into(), vec![], vec![0.5]),
            ],
        )
        .unwrap();
        assert_eq!(out[0].1, vec![1, 3, 512, 512]);
        assert!(kept().lock().unwrap().contains_key("codeformer"));
        // nothing runs now: each can be let go
        assert!(unload_kept("codeformer"));
        assert!(!kept().lock().unwrap().contains_key("codeformer"));
    }
}
