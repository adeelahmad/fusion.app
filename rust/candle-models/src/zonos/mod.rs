//! ZONOS3-Mini (Zyphra, Apache-2.0): text read aloud in Punjabi and Urdu, and in a voice it was shown once
//! (ADR-181). Zyphra's own small files of it are read as they are.
//!
//! [`Talker`] turns text and a voice into rows of ten codes, fifteen rows for a second of speech; [`Sound`] turns the
//! rows into sound; [`Listener`] turns a recording of someone into the 192 numbers a voice is.

mod listener;
mod sound;
mod talker;

pub use listener::Listener;
pub use sound::Sound;
pub use talker::{Pieces, Talker};

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use candle_core::quantized::{GgmlDType, QMatMul, QStorage, QTensor, gguf_file};
use candle_core::{Device, Module, Tensor};

use crate::{Error, Result};

/// The samples in a second of its speech.
pub const RATE: usize = 44_100;
/// The numbers a voice is.
pub const VOICE: usize = 192;
/// The codes in a row, and how many each can be.
pub const CODES: usize = 10;
const EACH: usize = 4096;

pub(crate) fn odd(what: &str) -> Error {
    Error(format!("the voice model's file can't be read ({what})"))
}

/// One of its files, open.
struct File {
    file: std::fs::File,
    content: gguf_file::Content,
}

impl File {
    fn open(path: &Path) -> Result<File> {
        let mut file =
            std::fs::File::open(path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        let content = gguf_file::Content::read(&mut file)?;
        Ok(File { file, content })
    }

    fn has(&self, name: &str) -> bool {
        self.content.tensor_infos.contains_key(name)
    }

    fn quantized(&mut self, name: &str) -> Result<QTensor> {
        self.content
            .tensor(&mut self.file, name, &Device::Cpu)
            .map_err(|e| odd(&format!("{name}: {e}")))
    }

    fn tensor(&mut self, name: &str) -> Result<Tensor> {
        Ok(self.quantized(name)?.dequantize(&Device::Cpu)?)
    }

    fn numbers(&mut self, name: &str) -> Result<Vec<f32>> {
        Ok(self.tensor(name)?.flatten_all()?.to_vec1()?)
    }

    /// A weight to multiply by, in a quarter of the room it takes as plain numbers.
    fn linear(&mut self, name: &str) -> Result<Linear> {
        let q = self.quantized(name)?;
        let q = if matches!(q.dtype(), GgmlDType::F32 | GgmlDType::F16) {
            QTensor::quantize(&q.dequantize(&Device::Cpu)?, GgmlDType::Q8_0)?
        } else {
            q
        };
        Linear::of(q)
    }

    /// The weights of `count` networks kept in one block, one by one.
    fn stacked(&mut self, name: &str) -> Result<Vec<Linear>> {
        let info = self
            .content
            .tensor_infos
            .get(name)
            .ok_or_else(|| odd(name))?;
        let (count, rows, columns) = info.shape.dims3()?;
        let kind = info.ggml_dtype;
        if columns % kind.block_size() != 0 {
            return Err(odd(name));
        }
        let long = rows * columns / kind.block_size() * kind.type_size();
        self.file
            .seek(SeekFrom::Start(
                self.content.tensor_data_offset + info.offset,
            ))
            .map_err(|e| odd(&format!("{name}: {e}")))?;
        (0..count)
            .map(|_| {
                let mut raw = vec![0u8; long];
                self.file
                    .read_exact(&mut raw)
                    .map_err(|e| odd(&format!("{name}: {e}")))?;
                let held = QStorage::from_data(raw.into(), &Device::Cpu, kind)?;
                Linear::of(QTensor::new(held, (rows, columns))?)
            })
            .collect()
    }

    fn words(&self, key: &str) -> Result<&String> {
        Ok(self
            .content
            .metadata
            .get(key)
            .ok_or_else(|| odd(key))?
            .to_string()?)
    }
}

/// `y = W x` over rows of numbers.
struct Linear {
    by: QMatMul,
    from: usize,
    to: usize,
}

impl Linear {
    fn of(q: QTensor) -> Result<Linear> {
        let (to, from) = q.shape().dims2()?;
        Ok(Linear {
            by: QMatMul::from_qtensor(q)?,
            from,
            to,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        Ok(self.by.forward(x)?)
    }

    fn rows(&self, x: &[f32]) -> Result<Vec<f32>> {
        let x = Tensor::from_slice(x, (x.len() / self.from, self.from), &Device::Cpu)?;
        Ok(self.by.forward(&x)?.flatten_all()?.to_vec1()?)
    }
}

/// `x / sqrt(mean(x²) + eps)` for each row of `width`, times `by` where there is one.
fn rms(x: &mut [f32], width: usize, eps: f32, by: Option<&[f32]>) {
    for row in x.chunks_exact_mut(width) {
        let mean = row.iter().map(|v| v * v).sum::<f32>() / width as f32;
        let scale = 1.0 / (mean + eps).sqrt();
        match by {
            Some(by) => row.iter_mut().zip(by).for_each(|(v, b)| *v *= scale * b),
            None => row.iter_mut().for_each(|v| *v *= scale),
        }
    }
}

fn silu(x: f32) -> f32 {
    x / (1.0 + (-x).exp())
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let (a8, a) = a.as_chunks::<8>();
    let (b8, b) = b.as_chunks::<8>();
    let mut sums = [0f32; 8];
    for (a, b) in a8.iter().zip(b8) {
        for i in 0..8 {
            sums[i] += a[i] * b[i];
        }
    }
    sums.iter().sum::<f32>() + a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>()
}

fn softmax(x: &mut [f32]) {
    let most = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0.0;
    for v in x.iter_mut() {
        *v = (*v - most).exp();
        sum += *v;
    }
    x.iter_mut().for_each(|v| *v /= sum);
}

/// `x`, `from` samples a second, as `to` a second: what the lower of the two rates can't hold is left out.
pub fn resample(x: &[f32], from: usize, to: usize) -> Vec<f32> {
    /// How many turns of the wave each sample is made from, to either side.
    const TURNS: f64 = 16.0;
    if from == to || from == 0 || to == 0 {
        return x.to_vec();
    }
    let cut = (to as f64 / from as f64).min(1.0) * 0.95;
    let reach = TURNS / cut;
    let common = (1..=from.min(to))
        .rev()
        .find(|d| from.is_multiple_of(*d) && to.is_multiple_of(*d))
        .unwrap_or(1);
    let (step, parts) = (from / common, to / common);
    // the samples made fall at one of `parts` places between two of those there are: a filter for each
    let filters: Vec<(isize, Vec<f32>)> = (0..parts)
        .map(|p| {
            let at = (p * step) as f64 / parts as f64;
            let (a, b) = ((at - reach).ceil() as isize, (at + reach).floor() as isize);
            let by: Vec<f64> = (a..=b)
                .map(|i| {
                    let d = (i as f64 - at) * cut;
                    let turn = std::f64::consts::PI * d;
                    let wave = if d.abs() < 1e-9 {
                        1.0
                    } else {
                        turn.sin() / turn
                    };
                    wave * (turn / (2.0 * TURNS)).cos().powi(2)
                })
                .collect();
            let all: f64 = by.iter().sum();
            (a, by.iter().map(|v| (v / all) as f32).collect())
        })
        .collect();
    (0..x.len() * to / from)
        .map(|n| {
            let (a, by) = &filters[n % parts];
            let a = a + (n / parts * step) as isize;
            by.iter()
                .enumerate()
                .filter_map(|(i, w)| {
                    let at = usize::try_from(a + i as isize).ok()?;
                    Some(w * x.get(at)?)
                })
                .sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The model's files and what Zyphra's own code made with them (numbers saved as safetensors), where they are.
    fn reference() -> Option<(std::path::PathBuf, HashMap<String, Tensor>)> {
        let dir = std::path::PathBuf::from(std::env::var_os("FUSION_ZONOS_DIR")?);
        let made = candle_core::safetensors::load(dir.join("ref.safetensors"), &Device::Cpu);
        made.ok().map(|m| (dir, m))
    }

    fn numbers(t: &Tensor) -> Vec<f32> {
        t.flatten_all()
            .and_then(|t| t.to_dtype(candle_core::DType::F32)?.to_vec1())
            .unwrap_or_default()
    }

    fn alike(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len());
        dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_one_too_high_goes() {
        let tone = |hz: f32, rate: usize| -> Vec<f32> {
            (0..rate)
                .map(|i| (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin())
                .collect()
        };
        let low = resample(&tone(440.0, RATE), RATE, 24_000);
        assert_eq!(low.len(), 24_000);
        let off = low[100..23_900]
            .iter()
            .zip(&tone(440.0, 24_000)[100..23_900])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(off < 0.002, "{off}");
        let high = resample(&tone(15_000.0, RATE), RATE, 24_000);
        assert!(high[100..23_900].iter().all(|v| v.abs() < 0.01));
    }

    #[test]
    fn it_reads_as_zyphras_own_does() -> Result<()> {
        let Some((dir, made)) = reference() else {
            return Ok(());
        };
        let t = Talker::load(&dir.join("backbone-ptq.gguf"))?;
        let frames: Vec<Vec<u32>> = made["frames"]
            .to_dtype(candle_core::DType::U32)?
            .to_vec2()?;
        let text = "ਅੱਜ ਮੌਸਮ ਬਹੁਤ ਸੋਹਣਾ ਹੈ, ਚਲੋ ਬਾਹਰ ਘੁੰਮਣ ਚੱਲੀਏ।";
        for (key, frames) in [("logits0", &frames[3..3]), ("logits20", &frames[3..23])] {
            let mine = t.odds_after(text, &numbers(&made["arjun"]), frames)?;
            let near = alike(&mine, &numbers(&made[key]));
            println!("{key}: {near}");
            assert!(near > 0.99, "{key}: {near}");
        }
        Ok(())
    }

    #[test]
    fn it_sounds_as_zyphras_own_does() -> Result<()> {
        let Some((dir, made)) = reference() else {
            return Ok(());
        };
        let frames: Vec<Vec<u32>> = made["frames"]
            .to_dtype(candle_core::DType::U32)?
            .to_vec2()?;
        let came: Vec<[u32; CODES]> = frames
            .iter()
            .map(|r| std::array::from_fn(|i| r[i]))
            .collect();
        let s = Sound::load(&dir.join("zac-keep2.gguf"))?;
        let from = std::time::Instant::now();
        let mine = s.play(&talker::straight(&came))?;
        println!("{} s in {:?}", mine.len() / RATE, from.elapsed());
        let near = alike(&mine, &numbers(&made["wav"]));
        println!("sound: {near}");
        assert!(near > 0.99, "{near}");
        Ok(())
    }

    #[test]
    fn it_hears_a_voice_as_zyphras_own_does() -> Result<()> {
        let Some((dir, made)) = reference() else {
            return Ok(());
        };
        let l = Listener::load(&dir.join("spk-encoder.gguf"))?;
        let from = std::time::Instant::now();
        let near = alike(&l.voice(&numbers(&made["jfk16"]))?, &numbers(&made["jfk"]));
        println!("voice: {near} in {:?}", from.elapsed());
        assert!(near > 0.99, "{near}");
        Ok(())
    }

    /// Not a check: what it makes, to listen to. `FUSION_ZONOS_SAY` is a folder with `texts.json`, texts by language.
    #[test]
    fn it_says_things_to_listen_to() -> Result<()> {
        let (Some((dir, made)), Some(out)) = (reference(), std::env::var_os("FUSION_ZONOS_SAY"))
        else {
            return Ok(());
        };
        let out = std::path::PathBuf::from(out);
        let texts = std::fs::read(out.join("texts.json")).unwrap_or_default();
        let texts: HashMap<String, Vec<String>> =
            serde_json::from_slice(&texts).unwrap_or_default();
        let (t, s) = (
            Talker::load(&dir.join("backbone-ptq.gguf"))?,
            Sound::load(&dir.join("zac-keep2.gguf"))?,
        );
        let mut seed = 1u64;
        let mut chance = || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        // the voices: a file of them beside the texts, or the reference's
        let voices: Vec<(String, Tensor)> =
            match candle_core::safetensors::load(out.join("voices.safetensors"), &Device::Cpu) {
                Ok(v) => v.into_iter().collect(),
                Err(_) => ["arjun", "ananya", "jfk"]
                    .map(|v| (v.into(), made[v].clone()))
                    .into(),
            };
        for (l, texts) in &texts {
            for (i, text) in texts.iter().enumerate() {
                for (who, voice) in &voices {
                    let from = std::time::Instant::now();
                    let rows = t.say(text, &numbers(voice), &mut chance, &|| false)?;
                    let talked = from.elapsed().as_secs_f32();
                    let sound = s.play(&rows)?;
                    let spec = hound::WavSpec {
                        channels: 1,
                        sample_rate: RATE as u32,
                        bits_per_sample: 32,
                        sample_format: hound::SampleFormat::Float,
                    };
                    let name = format!("{l}_{i}_{who}.wav");
                    let wrote =
                        hound::WavWriter::create(out.join(&name), spec).and_then(|mut w| {
                            sound.iter().try_for_each(|v| w.write_sample(*v))?;
                            w.finalize()
                        });
                    assert!(wrote.is_ok());
                    println!(
                        "{name}: {:.1} s of speech, talked in {talked:.1}, all in {:.1}",
                        rows.len() as f32 / 15.0,
                        from.elapsed().as_secs_f32()
                    );
                }
            }
        }
        Ok(())
    }
}
