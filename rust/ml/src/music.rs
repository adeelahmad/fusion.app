//! Music from words (ADR-182): Google DeepMind's Magenta RealTime 2, the small model (230M parameters, weights CC BY
//! 4.0), as ONNX graphs on the ONNX Runtime every other model here runs on.
//!
//! The words become a style of twelve numbers (MusicCoCa). Then, 25 times for each second of music, one step of the
//! large transformer reads the style and what was just played, twelve steps of a small one pick that frame's codes, and
//! the decoder (SpectroStream) turns the codes into 1,920 stereo samples at 48,000 a second. What was played before
//! stays in the graphs' own states, handed from one frame to the next.
//!
//! It learnt from about 71,000 hours of stock music, most of it without singing. It can't sing words.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use ort::session::{Session, SessionInputValue};
use ort::value::{DynValue, Tensor, TensorElementType};

use crate::spm::Pieces;
use crate::{MlError, Model, Result};

/// Samples a second, in each of two channels.
pub const RATE: u32 = 48_000;
/// What a made track's note says.
pub const NAME: &str = "Magenta RealTime 2 (small)";

/// Frames a second, and each one's samples in a channel.
const FRAMES: usize = 25;
const SAMPLES: usize = 1920;

/// Codes of a frame, and how many each is picked from.
const LEVELS: usize = 12;
const CODES: usize = 1024;
/// Numbers of the vocabulary that aren't codes.
const RESERVED: usize = 6;
/// What a condition's number is raised by: -1, "not said", becomes 6.
const RAISED: i32 = 7;

/// The original's own settings.
const TEMPERATURE: f32 = 1.3;
const TOP: usize = 40;
/// The decoder's state that doesn't start at zero: how many frames it holds back.
const HELD_BACK: i32 = 5;
/// The first frames, silence and then a click, which nobody hears.
const WARM_UP: usize = 2;

/// Word pieces the style's model reads at most, the first being its start mark.
const WORDS: usize = 128;

const TEXT: &str = "music-text";
const MAPPER: &str = "music-mapper";
const STYLE: &str = "music-style";
const PIECES: &str = "music-pieces";
const TEMPORAL: &str = "music-temporal";
const DEPTH: &str = "music-depth";
const DECODER: &str = "music-decoder";

/// Every file it needs.
pub const FILES: [&str; 7] = [TEXT, MAPPER, STYLE, PIECES, TEMPORAL, DEPTH, DECODER];

/// A graph that hands its states from one step to the next: `x_state.3` comes out as `x_state_out.3`.
struct Graph {
    session: Session,
    /// (in, out) names.
    names: Vec<(String, String)>,
    states: Vec<DynValue>,
}

impl Graph {
    fn load(id: &str, threads: usize) -> Result<Graph> {
        let path = crate::vision::downloaded(id)?;
        let session = crate::session(Model::File(&path), threads)?;
        let mut g = Graph {
            names: session
                .inputs()
                .iter()
                .filter(|i| i.name().contains("_state."))
                .map(|i| {
                    let n = i.name().to_string();
                    let out = n.replace("_state.", "_state_out.");
                    (n, out)
                })
                .collect(),
            session,
            states: Vec::new(),
        };
        g.start()?;
        Ok(g)
    }

    /// The states as they are before anything was played.
    fn start(&mut self) -> Result<()> {
        let mut states = Vec::with_capacity(self.names.len());
        for i in self.session.inputs() {
            if !i.name().contains("_state.") {
                continue;
            }
            let shape: Vec<usize> = i
                .dtype()
                .tensor_shape()
                .ok_or_else(odd)?
                .iter()
                .map(|d| usize::try_from(*d).map_err(|_| odd()))
                .collect::<Result<_>>()?;
            let n = shape.iter().product();
            states.push(match i.dtype().tensor_type() {
                Some(TensorElementType::Bool) => {
                    Tensor::from_array((shape, vec![false; n]))?.into_dyn()
                }
                Some(TensorElementType::Int32) => {
                    let from = if i.name().starts_with("c_") {
                        HELD_BACK
                    } else {
                        0
                    };
                    Tensor::from_array((shape, vec![from; n]))?.into_dyn()
                }
                _ => Tensor::from_array((shape, vec![0f32; n]))?.into_dyn(),
            });
        }
        self.states = states;
        Ok(())
    }

    /// One step: `inputs` beside the states, and the output called `out`.
    fn step(&mut self, inputs: Vec<(&str, SessionInputValue<'_>)>, out: &str) -> Result<DynValue> {
        let mut feed: Vec<(String, SessionInputValue<'_>)> =
            Vec::with_capacity(inputs.len() + self.names.len());
        feed.extend(inputs.into_iter().map(|(n, v)| (n.to_string(), v)));
        for ((name, _), v) in self.names.iter().zip(self.states.drain(..)) {
            feed.push((name.clone(), v.into()));
        }
        let mut got = self.session.run(feed)?;
        for (_, name) in &self.names {
            self.states.push(got.remove(name).ok_or_else(odd)?);
        }
        got.remove(out).ok_or_else(odd)
    }
}

fn odd() -> MlError {
    MlError("the music model isn't made as expected".into())
}

/// The processor's cores, as many as make a difference.
fn threads() -> usize {
    crate::vision::threads()
}

/// The three graphs that play, kept ready between tracks.
struct Player {
    temporal: Graph,
    depth: Graph,
    decoder: Graph,
}

type Kept = Option<(Player, fusion_memory::Resident)>;

fn kept() -> &'static Mutex<Kept> {
    static K: OnceLock<Mutex<Kept>> = OnceLock::new();
    K.get_or_init(Mutex::default)
}

/// Room for a model about to load.
fn room(what: &str, mib: u64) -> Result<fusion_memory::Lease> {
    fusion_memory::admit(
        what,
        mib * fusion_memory::MIB,
        std::time::Duration::from_secs(15 * 60),
    )
    .map_err(|e| MlError(e.to_string()))
}

/// Random numbers that a seed always gives again (SplitMix64).
struct Dice(u64);

impl Dice {
    /// Between 0 and 1, neither of them.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64 + f64::EPSILON / 4.0
    }

    /// From the bell curve.
    fn normal(&mut self) -> f32 {
        let (a, b) = (self.next(), self.next());
        ((-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()) as f32
    }
}

/// The word pieces the style is read from, with the start mark, and which places are empty.
fn pieces_of(p: &Pieces, words: &str) -> (Vec<i32>, Vec<f32>) {
    let mut ids = vec![0i32; WORDS];
    let mut empty = vec![1f32; WORDS];
    ids[0] = 1;
    empty[0] = 0.0;
    for (i, id) in p
        .encode(&words.to_lowercase())
        .into_iter()
        .take(WORDS - 1)
        .enumerate()
    {
        ids[i + 1] = i32::try_from(id).unwrap_or(0);
        empty[i + 1] = 0.0;
    }
    (ids, empty)
}

/// The words as a style. Its models are large and used once for a track, so they go again.
fn style(words: &str, dice: &mut Dice) -> Result<Vec<i32>> {
    let files: Vec<PathBuf> = [TEXT, MAPPER, STYLE, PIECES]
        .iter()
        .map(|id| crate::vision::downloaded(id))
        .collect::<Result<_>>()?;
    let _room = room("the music model's reading of your words", 700)?;
    let file =
        std::fs::read(&files[3]).map_err(|e| MlError(format!("{}: {e}", files[3].display())))?;
    let (ids, empty) = pieces_of(&Pieces::read(&file)?, words);
    let only = |f: &PathBuf, feed: Vec<DynValue>| -> Result<DynValue> {
        let mut s = crate::session(Model::File(f), threads())?;
        let names: Vec<String> = s.inputs().iter().map(|i| i.name().to_string()).collect();
        let out = s.outputs().first().ok_or_else(odd)?.name().to_string();
        let mut got = s.run(names.into_iter().zip(feed).collect::<Vec<_>>())?;
        got.remove(&out).ok_or_else(odd)
    };
    let read = only(
        &files[0],
        vec![
            Tensor::from_array(([1, WORDS], ids))?.into_dyn(),
            Tensor::from_array(([1, WORDS], empty))?.into_dyn(),
        ],
    )?;
    let n = read.try_extract_tensor::<f32>()?.1.len();
    let noise: Vec<f32> = (0..n).map(|_| dice.normal()).collect();
    let heard = only(
        &files[1],
        vec![read, Tensor::from_array(([1, n], noise))?.into_dyn()],
    )?;
    let mut v = heard.try_extract_tensor::<f32>()?.1.to_vec();
    let long = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= long);
    let codes = only(&files[2], vec![Tensor::from_array(([1, n], v))?.into_dyn()])?;
    let codes = codes.try_extract_tensor::<i32>()?.1;
    if codes.len() < LEVELS {
        return Err(odd());
    }
    Ok(codes[..LEVELS].to_vec())
}

/// What each frame is told: the style, no notes and no drum part of the person's own, and how closely to keep to them
/// (the original's settings: 3 for the style, 1 for notes and for drums).
fn told(style: &[i32]) -> Vec<i32> {
    let mut c = style.to_vec();
    c.extend(std::iter::repeat_n(-1, 128 + 1));
    c.extend([20, 10, 2]);
    c.iter_mut().for_each(|x| *x += RAISED);
    c
}

/// One of the `TOP` likeliest codes, by chance as their likelihoods say. `row`: a level's likelihoods.
fn pick(row: &[f32], dice: &mut Dice) -> usize {
    let mut by: Vec<usize> = (0..row.len()).collect();
    if by.len() > TOP {
        by.select_nth_unstable_by(TOP - 1, |a, b| row[*b].total_cmp(&row[*a]));
        by.truncate(TOP);
    }
    let mut best = (f32::NEG_INFINITY, 0);
    for i in by {
        let v = row[i] - (-dice.next().ln()).ln() as f32 * TEMPERATURE;
        if v > best.0 {
            best = (v, i);
        }
    }
    best.1
}

impl Player {
    fn load() -> Result<Player> {
        Ok(Player {
            // (the decoder has the most to do, and works beside the other two; the small steps are fastest on one)
            temporal: Graph::load(TEMPORAL, threads().div_ceil(2))?,
            depth: Graph::load(DEPTH, 1)?,
            decoder: Graph::load(DECODER, threads())?,
        })
    }

    fn play(
        &mut self,
        style: &[i32],
        frames: usize,
        dice: &mut Dice,
        told_of: &dyn Fn(f64) -> bool,
    ) -> Result<Vec<f32>> {
        let Player {
            temporal,
            depth,
            decoder,
        } = self;
        temporal.start()?;
        decoder.start()?;
        // composing doesn't wait for the sound: the codes go to the decoder as they come
        std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<i32>>(FRAMES);
            let sound = s.spawn(move || -> Result<Vec<f32>> {
                let mut out = Vec::with_capacity(frames * SAMPLES * 2);
                for codes in rx {
                    let codes = Tensor::from_array(([1, 1, LEVELS], codes))?;
                    let heard = decoder.step(vec![("codes", codes.into())], "audio")?;
                    // (half as loud, as the original gives it, so its peaks fit)
                    out.extend(
                        heard
                            .try_extract_tensor::<f32>()?
                            .1
                            .iter()
                            .map(|x| (x * 0.5).clamp(-1.0, 1.0)),
                    );
                }
                Ok(out)
            });
            let composed = compose(temporal, depth, style, frames, dice, told_of, tx);
            let sound = sound
                .join()
                .map_err(|_| MlError("the music's decoder stopped".into()))?;
            composed.and(sound)
        })
    }
}

/// Every frame's codes, sent as they're picked.
fn compose(
    temporal: &mut Graph,
    depth: &mut Graph,
    style: &[i32],
    frames: usize,
    dice: &mut Dice,
    told_of: &dyn Fn(f64) -> bool,
    to: std::sync::mpsc::SyncSender<Vec<i32>>,
) -> Result<()> {
    let cond = told(style);
    let n = cond.len();
    let cond = Tensor::from_array(([1, 1, n], cond))?;
    let mut before = vec![0i32; LEVELS];
    for f in 0..frames {
        if !told_of(f as f64 / frames as f64) {
            break;
        }
        let last = Tensor::from_array(([1, 1, LEVELS], before.clone()))?;
        let hidden = temporal.step(
            vec![("cond", (&cond).into()), ("prev_tokens", last.into())],
            "hidden",
        )?;
        depth.start()?;
        let mut codes = Vec::with_capacity(LEVELS);
        let mut token = 0i32;
        for (level, kept) in before.iter_mut().enumerate() {
            let one = Tensor::from_array(([1, 1], vec![token]))?;
            let first = Tensor::from_array(((), vec![level == 0]))?;
            let row = depth.step(
                vec![
                    ("hidden", (&hidden).into()),
                    ("token", one.into()),
                    ("use_hidden", first.into()),
                ],
                "logits",
            )?;
            let from = RESERVED + level * CODES;
            let row = row.try_extract_tensor::<f32>()?.1;
            let code = pick(row.get(from..from + CODES).ok_or_else(odd)?, dice);
            codes.push(code as i32);
            token = (from + code) as i32;
            *kept = token;
        }
        if to.send(codes).is_err() {
            // (the decoder failed, and says why itself)
            break;
        }
    }
    Ok(())
}

/// Starts at once and ends softly: the last seconds die away.
fn fade(samples: &mut [f32]) {
    let n = samples.len() / 2;
    let rate = RATE as usize;
    let (first, last) = ((rate / 50).min(n / 2), (rate * 4).min(n / 4));
    for i in 0..first {
        let g = i as f32 / first as f32;
        samples[2 * i] *= g;
        samples[2 * i + 1] *= g;
    }
    for i in 0..last {
        let g = (i as f32 / last as f32).powi(2);
        let at = n - 1 - i;
        samples[2 * at] *= g;
        samples[2 * at + 1] *= g;
    }
}

/// Its files are here, or on their way: asked before other work whose end needs the music.
pub fn ready() -> Result<()> {
    for id in FILES {
        crate::vision::downloaded(id)?;
    }
    Ok(())
}

/// `seconds` of music as `words` describe it, left and right in turn, [`RATE`] a second each. The same `seed` gives the
/// same track. `told` hears how far it is, from 0 to 1, before every frame, and answers whether to go on; stopped, what
/// was made so far comes back.
pub fn make(words: &str, seconds: f64, seed: u64, told: &dyn Fn(f64) -> bool) -> Result<Vec<f32>> {
    let mut dice = Dice(seed);
    let style = style(words, &mut dice)?;
    if !told(0.0) {
        return Ok(Vec::new());
    }
    // (downloaded before room is asked for)
    for id in [TEMPORAL, DEPTH, DECODER] {
        crate::vision::downloaded(id)?;
    }
    let hold = || kept().lock().unwrap_or_else(PoisonError::into_inner);
    let lease = if hold().is_some() {
        None
    } else {
        Some(room("the music model", 1000)?)
    };
    let mut k = hold();
    if k.is_none() {
        let lease = match lease {
            Some(l) => l,
            None => room("the music model", 1000)?,
        };
        let player = Player::load()?;
        let room = lease.keep(|| kept().try_lock().is_ok_and(|mut k| k.take().is_some()));
        *k = Some((player, room));
    }
    let (player, room) = k.as_mut().ok_or_else(odd)?;
    room.touch();
    let frames = ((seconds * FRAMES as f64).round() as usize).max(1);
    let made = player.play(&style, frames + WARM_UP, &mut dice, told);
    room.touch();
    if made.is_err() {
        // (its states went with the step that failed)
        *k = None;
    }
    let mut made = made?;
    made.drain(..(WARM_UP * SAMPLES * 2).min(made.len()));
    fade(&mut made);
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_told_the_style_and_nothing_else() {
        let c = told(&[3; LEVELS]);
        assert_eq!(c.len(), 144);
        assert_eq!((c[0], c[11], c[12], c[140]), (10, 10, 6, 6));
        assert_eq!(c[141..], [27, 17, 9]);
    }

    #[test]
    fn only_the_likeliest_are_picked_and_a_seed_gives_them_again() {
        let row: Vec<f32> = (0..CODES).map(|i| (i % 100) as f32).collect();
        let picks = |seed| {
            let mut d = Dice(seed);
            (0..200).map(|_| pick(&row, &mut d)).collect::<Vec<_>>()
        };
        assert!(picks(1).iter().all(|i| row[*i] >= 96.0));
        assert_eq!(picks(1), picks(1));
        assert_ne!(picks(1), picks(2));
    }

    #[test]
    fn it_ends_softly() {
        let mut s = vec![1f32; RATE as usize * 2 * 20];
        fade(&mut s);
        assert_eq!((s[0], s[s.len() - 1]), (0.0, 0.0));
        assert_eq!(s[RATE as usize * 10], 1.0);
        fade(&mut []);
    }

    /// `FUSION_MUSIC_DIR`: a models folder with the real files (or an empty one, to download them).
    #[test]
    fn real_music() {
        let Some(dir) = std::env::var_os("FUSION_MUSIC_DIR") else {
            return;
        };
        crate::vision::set_models_dir(dir.clone().into());
        let p = Pieces::read(&std::fs::read(crate::vision::downloaded(PIECES).unwrap()).unwrap());
        // (as Google's own SentencePiece cuts them)
        let (ids, empty) = pieces_of(&p.unwrap(), "Upbeat lo-fi hip hop, 90 bpm");
        assert_eq!(
            ids[..14],
            [
                1, 365, 459, 264, 399, 334, 344, 259, 455, 288, 638, 4042, 1574, 0
            ]
        );
        assert_eq!(empty.iter().filter(|e| **e == 0.0).count(), 13);
        let words =
            std::env::var("FUSION_MUSIC_WORDS").unwrap_or_else(|_| "calm acoustic guitar".into());
        let long: f64 = std::env::var("FUSION_MUSIC_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(4.0);
        let start = std::time::Instant::now();
        let first = std::cell::Cell::new(None);
        let s = make(&words, long, 7, &|at| {
            if at > 0.0 && first.get().is_none() {
                first.set(Some(start.elapsed()));
            }
            true
        })
        .unwrap();
        println!(
            "{long} s of music in {:?}, the first frame after {:?}",
            start.elapsed(),
            first.get()
        );
        assert_eq!(s.len(), (long * 25.0) as usize * SAMPLES * 2);
        let loud = (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        println!("loudness {loud}");
        assert!(loud > 0.003, "it's silent: {loud}");
        // CLAP, which hears what a sound is, finds it closest to what was asked for
        let mono: Vec<f32> = s.chunks(2).map(|c| (c[0] + c[1]) / 2.0).collect();
        let heard = crate::clap::embed_audio(&mono).unwrap();
        let all: Vec<String> = [
            words.as_str(),
            "a person talking",
            "white noise",
            "silence",
            "calm acoustic guitar",
            "solo piano",
            "heavy metal with electric guitars",
            "electronic dance music",
            "orchestral strings",
        ]
        .map(String::from)
        .to_vec();
        let like: Vec<f32> = crate::clap::embed_texts(&all)
            .unwrap()
            .iter()
            .map(|w| w.iter().zip(&heard).map(|(a, b)| a * b).sum())
            .collect();
        for (w, l) in all.iter().zip(&like) {
            println!("{l:.3} {w}");
        }
        assert!(like[1..4].iter().all(|l| *l < like[0]), "{like:?}");
        let bytes: Vec<u8> = s
            .iter()
            .flat_map(|x| ((x * 32767.0) as i16).to_le_bytes())
            .collect();
        std::fs::write(
            std::path::Path::new(&dir).join(format!("{}.pcm", words.replace(' ', "-"))),
            bytes,
        )
        .unwrap();
    }
}
