//! The prints crate from the command line, for rust/tools/prints_parity.py (the original's answers
//! side by side with these). JSON out, as json.dumps writes it.
//!
//!   printscan compute WAV                  {"h": [...], "t": [...], "seconds": s}
//!   printscan log10 < f32s > f32s          numpy's float32 log10 (SVML's algorithm), raw little-endian
//!   printscan save DIR MEDIA_ID KEY WAV    the print saved (KEY "-": None); its entries
//!   printscan find DIR WAV [EXCLUDE...]    [[media_id, start, end, shift], ...]
//!   printscan hits DIR WAV                 [[doc, theirs, ours], ...] sorted
//!   printscan compact DIR [nowait]       merged as due (false: another process is merging)
//!   printscan flush DIR | stats DIR | due DIR | ids DIR | forget DIR ID...

use std::io::{Read, Write};
use std::path::Path;

use fusion_config::{PyError, Result};
use fusion_prints::{Print, Prints, Source};
use pycompat::{Dict, Py};

/// A WAV read whole (16-bit PCM or 32-bit float, as soundfile gives them as float32).
struct Wav {
    rate: u32,
    channels: usize,
    samples: Vec<f32>,
}

impl Wav {
    fn open(path: &str) -> Result<Wav> {
        let bad = |e: hound::Error| {
            PyError::new("LibsndfileError", format!("Error opening {path:?}: {e}"))
        };
        let mut r = hound::WavReader::open(path).map_err(bad)?;
        let spec = r.spec();
        let samples: std::result::Result<Vec<f32>, hound::Error> =
            match (spec.sample_format, spec.bits_per_sample) {
                (hound::SampleFormat::Int, 16) => r
                    .samples::<i16>()
                    .map(|x| x.map(|v| f32::from(v) * (1.0 / 32768.0)))
                    .collect(),
                (hound::SampleFormat::Float, 32) => r.samples::<f32>().collect(),
                _ => {
                    return Err(PyError::new(
                        "ValueError",
                        "only 16-bit PCM and float WAVs here",
                    ));
                }
            };
        let samples = samples.map_err(bad)?;
        Ok(Wav {
            rate: spec.sample_rate,
            channels: usize::from(spec.channels.max(1)),
            samples,
        })
    }
}

impl Source for Wav {
    fn samplerate(&self) -> u32 {
        self.rate
    }
    fn frames(&self) -> u64 {
        (self.samples.len() / self.channels) as u64
    }
    fn read(&mut self, start: u64, n: u64) -> Result<Vec<f32>> {
        let total = self.frames();
        let (a, b) = (start.min(total) as usize, (start + n).min(total) as usize);
        Ok(fusion_prints::mono(
            &self.samples[a * self.channels..b * self.channels],
            self.channels,
        ))
    }
}

fn compute(path: &str) -> Result<Print> {
    fusion_prints::compute(path, &mut Wav::open(path)?)
}

fn ints(v: &[u32]) -> Py {
    Py::List(v.iter().map(|x| Py::Int(i64::from(*x).into())).collect())
}

fn arg(args: &[String], i: usize) -> Result<&str> {
    args.get(i)
        .map(String::as_str)
        .ok_or_else(|| PyError::new("SystemExit", "usage: printscan COMMAND ..."))
}

fn run(args: &[String]) -> Result<Py> {
    let cmd = arg(args, 1)?;
    if cmd == "compute" {
        let p = compute(arg(args, 2)?)?;
        let mut d = Dict::new();
        d.insert(Py::Str("h".into()), ints(&p.h));
        d.insert(Py::Str("t".into()), ints(&p.t));
        d.insert(Py::Str("seconds".into()), Py::Float(p.seconds));
        return Ok(Py::Dict(d));
    }
    if cmd == "log10" {
        let mut raw = Vec::new();
        std::io::stdin()
            .read_to_end(&mut raw)
            .map_err(|e| PyError::new("OSError", e.to_string()))?;
        let out: Vec<u8> = raw
            .chunks_exact(4)
            .flat_map(|c| {
                fusion_prints::landmarks::svml_log10f(f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .to_le_bytes()
            })
            .collect();
        std::io::stdout()
            .write_all(&out)
            .map_err(|e| PyError::new("OSError", e.to_string()))?;
        return Ok(Py::None);
    }
    let prints = Prints::new(Path::new(arg(args, 2)?));
    let int = |i: usize| -> Result<i64> {
        arg(args, i)?
            .parse()
            .map_err(|_| PyError::new("ValueError", format!("not a number: {:?}", args.get(i))))
    };
    let out = match cmd {
        "save" => {
            let key = match arg(args, 4)? {
                "-" => Py::None,
                k => Py::Str(k.into()),
            };
            let n = prints.save(int(3)?, &key, &compute(arg(args, 5)?)?)?;
            Py::Int((n as i64).into())
        }
        "find" => {
            let exclude = (4..args.len()).map(int).collect::<Result<Vec<_>>>()?;
            let found = fusion_prints::find(&prints, &compute(arg(args, 3)?)?, &exclude)?;
            Py::List(
                found
                    .iter()
                    .map(|f| {
                        Py::List(vec![
                            Py::Int(f.media_id.into()),
                            Py::Float(f.start),
                            Py::Float(f.end),
                            Py::Float(f.shift),
                        ])
                    })
                    .collect(),
            )
        }
        "hits" => {
            let p = compute(arg(args, 3)?)?;
            let mut hits = prints.hits(&p.h, &p.t)?;
            hits.sort_unstable();
            Py::List(
                hits.iter()
                    .map(|(d, a, b)| {
                        Py::List(vec![
                            Py::Int((*d).into()),
                            Py::Int((*a).into()),
                            Py::Int((*b).into()),
                        ])
                    })
                    .collect(),
            )
        }
        "flush" => {
            prints.flush()?;
            Py::None
        }
        "compact" => Py::Bool(prints.compact(args.get(3).is_none_or(|w| w != "nowait"))?),
        "stats" => Py::Dict(prints.stats()?),
        "due" => Py::Bool(prints.due()?),
        "ids" => {
            let mut ids = prints.ids()?;
            ids.sort_unstable();
            Py::List(ids.into_iter().map(|i| Py::Int(i.into())).collect())
        }
        "forget" => {
            prints.forget(&(3..args.len()).map(int).collect::<Result<Vec<_>>>()?)?;
            Py::None
        }
        _ => return Err(PyError::new("SystemExit", format!("unknown command {cmd}"))),
    };
    prints.close();
    Ok(out)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match run(&args) {
        Ok(Py::None) => {}
        Ok(v) => println!("{}", pycompat::json_dumps(&v, false).unwrap_or_default()),
        Err(e) => {
            eprintln!("{}: {}", e.kind, e.message);
            std::process::exit(1);
        }
    }
}
