//! EmbeddingGemma 2's eyes and ears (ADR-136): a picture, a stretch of video or a stretch of sound as a vector in the
//! same space as the texts of [`textembed`](crate::textembed), so words find any of them.
//!
//! Two encoders from the same pinned export as the text model, 4 bits a weight: one for pictures and video frames
//! (109 MB), one for sound (189 MB). Each downloads the first time it is needed, into the same cache.
//! Gemma 4, which answers in words about what it sees and hears (`fusion-candle`'s `gemma`), has encoders made the same
//! way: [`chat_picture`] and [`chat_sound`] give the rows that go among its words.
//! What goes in is made as Google's processors make it: a picture resized to whole blocks of 48 pixels within its
//! number of tokens and cut into patches of 16; sound at 16 kHz as 128 log-mel bands every 10 ms.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ort::session::Session;
use ort::value::Tensor;
use realfft::RealFftPlanner;

use crate::textembed::{self, Part, Pinned, WIDTH};
use crate::{MlError, Model, Result};

/// The samples a second sound is heard at.
pub const RATE: u32 = 16_000;
/// The longest sound heard at once, in seconds.
pub const LONGEST: f64 = 30.0;
/// The tokens a picture may take, and a frame of a video.
pub const PICTURE: usize = 280;
pub const FRAME: usize = 140;
/// The most frames of one stretch of video, one a second.
pub const FRAMES: usize = 32;

const PATCH: usize = 16;
/// Patches along each side of one token.
const POOL: usize = 3;

const REPO: &str = "onnx-community/embeddinggemma-2-ONNX";
const COMMIT: &str = "daa72c51243991dfcaf9f9137d2c573d8f7790c0";

struct Encoder {
    name: &'static str,
    repo: &'static str,
    /// The numbers it gives a token.
    width: usize,
    file: &'static str,
    pinned: Pinned,
}

const EYES: Encoder = Encoder {
    name: "EmbeddingGemma 2's picture encoder",
    repo: REPO,
    width: WIDTH,
    file: "onnx/vision_encoder_q4.onnx",
    pinned: Pinned {
        commit: COMMIT,
        files: &[
            (
                "onnx/vision_encoder_q4.onnx",
                159_400,
                "7ea284226d4938f0ad921ab091f1d80a9ca699aa802984ef5cd5eec4f4761d96",
            ),
            (
                "onnx/vision_encoder_q4.onnx_data",
                108_957_696,
                "0a9d6c927334f152a33dd90874f65d6ea5228999abe6a450d3f7813677fa704c",
            ),
        ],
    },
};

const EARS: Encoder = Encoder {
    name: "EmbeddingGemma 2's sound encoder",
    repo: REPO,
    width: WIDTH,
    file: "onnx/audio_encoder_q4.onnx",
    pinned: Pinned {
        commit: COMMIT,
        files: &[
            (
                "onnx/audio_encoder_q4.onnx",
                245_543,
                "c4cce3370e72262280d00293cac038896050a03a8e9a27e10b061ca97510296e",
            ),
            (
                "onnx/audio_encoder_q4.onnx_data",
                189_075_968,
                "ba9328e6341360974083085b44b2bba265003bda564740f7c4c23ed9928f17e2",
            ),
        ],
    },
};

const CHAT_REPO: &str = "onnx-community/gemma-4-E2B-it-ONNX";
const CHAT_COMMIT: &str = "6f21c99d7e18237f8d2ce92aadfdbfeba877f63a";
/// The numbers in a row Gemma 4 reads.
pub const CHAT_WIDTH: usize = 1536;

const CHAT_EYES: Encoder = Encoder {
    name: "Gemma 4's picture encoder",
    repo: CHAT_REPO,
    width: CHAT_WIDTH,
    file: "onnx/vision_encoder_q4.onnx",
    pinned: Pinned {
        commit: CHAT_COMMIT,
        files: &[
            (
                "onnx/vision_encoder_q4.onnx",
                200_072,
                "8bc90fb094fca9ea9aec7f2ef069e37ee01cb3b454f571bf46843e056b951182",
            ),
            (
                "onnx/vision_encoder_q4.onnx_data",
                112_105_664,
                "df747f790d1f7f451227124388fef863f09d4fb5a6f7e5052472a4f407cc23b9",
            ),
        ],
    },
};

const CHAT_EARS: Encoder = Encoder {
    name: "Gemma 4's sound encoder",
    repo: CHAT_REPO,
    width: CHAT_WIDTH,
    file: "onnx/audio_encoder_q4.onnx",
    pinned: Pinned {
        commit: CHAT_COMMIT,
        files: &[
            (
                "onnx/audio_encoder_q4.onnx",
                261_229,
                "c8a1d1f7821ef93809155448e4e441aadf14a4a159da5e6ce9ca7468f80b44dc",
            ),
            (
                "onnx/audio_encoder_q4.onnx_data",
                190_083_584,
                "ae533f4fd4103b2f76b0d60082bf0de8567c2225d65dfe34461662b20d4da320",
            ),
        ],
    },
};

type Key = (&'static str, PathBuf);
type Kept = HashMap<Key, (Arc<Mutex<Session>>, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

fn load(e: &'static Encoder, cache: &Path) -> Result<Arc<Mutex<Session>>> {
    let key = (e.name, cache.to_path_buf());
    let mut all = kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((s, room)) = all.get(&key) {
        room.touch();
        return Ok(s.clone());
    }
    let size: u64 = e.pinned.files.iter().map(|(_, n, _)| n).sum();
    let lease = fusion_memory::admit(
        e.name,
        size * 3 / 2 + 200 * fusion_memory::MIB,
        std::time::Duration::from_secs(15 * 60),
    )
    .map_err(|e| MlError(e.to_string()))?;
    let repo_dir = cache.join(format!("models--{}", e.repo.replace('/', "--")));
    let dir = textembed::pinned_files(e.repo, &e.pinned, &repo_dir, &|l| eprintln!("{l}"))?;
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let s = Arc::new(Mutex::new(crate::session(
        Model::File(&dir.join(e.file)),
        threads,
    )?));
    let k = key.clone();
    let room = lease.keep(move || {
        kept()
            .try_lock()
            .is_ok_and(|mut all| all.remove(&k).is_some())
    });
    all.insert(key, (s.clone(), room));
    Ok(s)
}

/// The size (width, height) to resize a picture to, so that it takes at most `tokens` tokens and keeps its shape.
pub fn fits(width: u32, height: u32, tokens: usize) -> (u32, u32) {
    let block = (PATCH * POOL) as f64;
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let scale = ((tokens as f64 * block * block) / (w * h)).sqrt();
    let blocks = |x: f64| (x * scale / block).floor();
    let (mut bw, mut bh) = (blocks(w), blocks(h));
    if bh < 1.0 {
        bh = 1.0;
        bw = (w / h).floor().min(tokens as f64);
    } else if bw < 1.0 {
        bw = 1.0;
        bh = (h / w).floor().min(tokens as f64);
    }
    ((bw * block) as u32, (bh * block) as u32)
}

/// A picture, or a video's frame, resized as [`fits`] says: its pixels row by row, red, green and blue.
pub struct Seen {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// What a picture encoder makes of one picture: `width` numbers a token.
fn look(eyes: &Mutex<Session>, width: usize, p: &Seen) -> Result<Vec<f32>> {
    let (w, h) = (p.width as usize, p.height as usize);
    if w == 0 || h == 0 || p.rgb.len() != w * h * 3 || w % PATCH != 0 || h % PATCH != 0 {
        return Err(MlError("the picture isn't the size it says".into()));
    }
    let (across, down) = (w / PATCH, h / PATCH);
    let n = across * down;
    let mut patches = Vec::with_capacity(n * PATCH * PATCH * 3);
    let mut places: Vec<i64> = Vec::with_capacity(n * 2);
    for y in 0..down {
        for x in 0..across {
            for row in 0..PATCH {
                let from = ((y * PATCH + row) * w + x * PATCH) * 3;
                patches.extend(
                    p.rgb[from..from + PATCH * 3]
                        .iter()
                        .map(|v| f32::from(*v) / 255.0),
                );
            }
            places.extend([i64::try_from(x).unwrap_or(0), i64::try_from(y).unwrap_or(0)]);
        }
    }
    let feed: Vec<(&str, ort::session::SessionInputValue<'_>)> = vec![
        (
            "pixel_values",
            Tensor::from_array(([1, n, PATCH * PATCH * 3], patches))?.into(),
        ),
        (
            "pixel_position_ids",
            Tensor::from_array(([1, n, 2], places))?.into(),
        ),
    ];
    let mut session = eyes.lock().unwrap_or_else(PoisonError::into_inner);
    let res = session.run(feed)?;
    let (_, v) = res[0].try_extract_tensor::<f32>()?;
    if v.len() != n / (POOL * POOL) * width {
        return Err(MlError(format!(
            "the picture encoder gave {} numbers for {n} patches",
            v.len()
        )));
    }
    Ok(v.to_vec())
}

const FRAME_LEN: usize = 320;
const HOP: usize = 160;
const FFT: usize = 512;
const BINS: usize = FFT / 2 + 1;
const MELS: usize = 128;

/// The mel filters over the spectrum's bins (HTK's scale, 0 to 8,000 Hz, triangles as tall as each other).
fn filters() -> &'static Vec<f64> {
    static F: OnceLock<Vec<f64>> = OnceLock::new();
    F.get_or_init(|| {
        let mel = |hz: f64| 2595.0 * (1.0 + hz / 700.0).log10();
        let hz = |mel: f64| 700.0 * (10f64.powf(mel / 2595.0) - 1.0);
        let top = mel(8000.0);
        let edges: Vec<f64> = (0..MELS + 2)
            .map(|i| hz(top * i as f64 / (MELS + 1) as f64))
            .collect();
        let mut out = vec![0f64; BINS * MELS];
        for b in 0..BINS {
            let at = 8000.0 * b as f64 / (BINS - 1) as f64;
            for m in 0..MELS {
                let up = (at - edges[m]) / (edges[m + 1] - edges[m]);
                let down = (edges[m + 2] - at) / (edges[m + 2] - edges[m + 1]);
                out[b * MELS + m] = up.min(down).max(0.0);
            }
        }
        out
    })
}

/// A sound's log-mel frames, and how many there are.
fn heard(x: &[f32]) -> (Vec<f32>, usize) {
    // half a frame of silence first, so that the first frame is centred on the start
    let lead = FRAME_LEN / 2;
    let total = lead + x.len();
    if total < FRAME_LEN + 1 {
        return (Vec::new(), 0);
    }
    let frames = (total - FRAME_LEN - 1) / HOP + 1;
    let window: Vec<f64> = (0..FRAME_LEN)
        .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / FRAME_LEN as f64).cos())
        .collect();
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(FFT);
    let (mut input, mut bins) = (fft.make_input_vec(), fft.make_output_vec());
    let filters = filters();
    let mut out = Vec::with_capacity(frames * MELS);
    for f in 0..frames {
        input.fill(0.0);
        for (i, w) in window.iter().enumerate() {
            let at = f * HOP + i;
            if at >= lead {
                input[i] = f64::from(x[at - lead]) * w;
            }
        }
        if fft.process(&mut input, &mut bins).is_err() {
            bins.fill(Default::default());
        }
        for m in 0..MELS {
            let e: f64 = bins
                .iter()
                .enumerate()
                .map(|(b, c)| c.norm() * filters[b * MELS + m])
                .sum();
            out.push((e + 0.001).ln() as f32);
        }
    }
    (out, frames)
}

/// What a sound encoder makes of a sound: a row for each token, a token every 40 ms.
fn listen(ears: &Mutex<Session>, x: &[f32]) -> Result<Vec<f32>> {
    let x = &x[..x.len().min((LONGEST * f64::from(RATE)) as usize)];
    let (mels, frames) = heard(x);
    if frames == 0 {
        return Err(MlError("the sound is too short to hear".into()));
    }
    let feed: Vec<(&str, ort::session::SessionInputValue<'_>)> = vec![
        (
            "input_features",
            Tensor::from_array(([1, frames, MELS], mels))?.into(),
        ),
        (
            "input_features_mask",
            Tensor::from_array(([1, frames], vec![true; frames]))?.into(),
        ),
    ];
    let mut session = ears.lock().unwrap_or_else(PoisonError::into_inner);
    let res = session.run(feed)?;
    let (_, v) = res[0].try_extract_tensor::<f32>()?;
    Ok(v.to_vec())
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

/// A picture's vector, unit length. `model` is EmbeddingGemma 2's name, or one of its shorter ones.
pub fn picture(model: &str, cache: &Path, p: &Seen) -> Result<Vec<f32>> {
    let v = look(&*load(&EYES, cache)?, EYES.width, p)?;
    textembed::parts(model, cache, vec![Part::Media("image", vec![v])]).map(unit)
}

/// The vector of a stretch of video, unit length: its frames in order, all the same size, one a second.
pub fn video(model: &str, cache: &Path, frames: &[Seen]) -> Result<Vec<f32>> {
    let eyes = load(&EYES, cache)?;
    let blocks = frames
        .iter()
        .take(FRAMES)
        .map(|f| look(&eyes, EYES.width, f))
        .collect::<Result<Vec<_>>>()?;
    if blocks.is_empty() {
        return Err(MlError("the video has no frames to see".into()));
    }
    textembed::parts(model, cache, vec![Part::Media("video", blocks)]).map(unit)
}

/// The vector of a stretch of sound (16 kHz mono, at most [`LONGEST`] seconds of it), unit length.
pub fn sound(model: &str, cache: &Path, x: &[f32]) -> Result<Vec<f32>> {
    let v = listen(&*load(&EARS, cache)?, x)?;
    textembed::parts(model, cache, vec![Part::Media("audio", vec![v])]).map(unit)
}

/// One vector, unit length, for words, a picture and a sound read together, each when it's there: what is looked for
/// when someone gives a photo and says "but at night".
pub fn together(
    model: &str,
    cache: &Path,
    words: &str,
    picture: Option<&Seen>,
    sound: Option<&[f32]>,
) -> Result<Vec<f32>> {
    let mut all = Vec::new();
    if !words.trim().is_empty() {
        all.push(Part::Words(format!(
            "task: search result | query: {} ",
            words.trim()
        )));
    }
    if let Some(p) = picture {
        let v = look(&*load(&EYES, cache)?, EYES.width, p)?;
        all.push(Part::Media("image", vec![v]));
    }
    if let Some(x) = sound {
        all.push(Part::Media(
            "audio",
            vec![listen(&*load(&EARS, cache)?, x)?],
        ));
    }
    if all.is_empty() {
        return Err(MlError("there is nothing to look for".into()));
    }
    textembed::parts(model, cache, all).map(unit)
}

/// A picture as Gemma 4 reads one among words: [`CHAT_WIDTH`] numbers a token.
pub fn chat_picture(cache: &Path, p: &Seen) -> Result<Vec<f32>> {
    look(&*load(&CHAT_EYES, cache)?, CHAT_EYES.width, p)
}

/// A stretch of sound (16 kHz mono, at most [`LONGEST`] seconds of it) as Gemma 4 reads one among words.
pub fn chat_sound(cache: &Path, x: &[f32]) -> Result<Vec<f32>> {
    listen(&*load(&CHAT_EARS, cache)?, x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_in_whole_blocks_within_its_tokens() {
        for (w, h) in [(4000, 3000), (100, 100), (1920, 1080), (5000, 20), (3, 900)] {
            let (a, b) = fits(w, h, PICTURE);
            assert!(a % 48 == 0 && b % 48 == 0 && a > 0 && b > 0, "{a}x{b}");
            assert!((a / 48 * (b / 48)) as usize <= PICTURE, "{a}x{b}");
        }
        assert_eq!(fits(1000, 1000, PICTURE), (768, 768));
    }

    #[test]
    fn a_tone_is_loudest_in_its_band() {
        let x: Vec<f32> = (0..16_000)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / 16_000.0).sin())
            .collect();
        let (m, frames) = heard(&x);
        // (16,000 + 160 - 321) / 160 + 1
        assert_eq!((frames, m.len()), (99, 99 * MELS));
        let row = &m[50 * MELS..51 * MELS];
        let top = (0..MELS).max_by(|a, b| row[*a].total_cmp(&row[*b]));
        // 1,000 Hz is 1,000 mel of 2,840: band 45 of 129, counted from 1
        assert!(top.is_some_and(|t| (43..=46).contains(&t)), "{top:?}");
        assert_eq!(heard(&[0.0; 100]).1, 0);
    }
}
