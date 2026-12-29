//! The speech model's fine-tuning (ADR-038): whisper.cpp's file read, handed over and merged back on invented
//! models; the word error rate; and the whole loop on a copy of the fixture's catalogue (lines corrected, the
//! dataset, a job folder, an invented trainer's adapter imported and measured with a stand-in whisper.cpp,
//! transcription switched to it and back, deleted). With `FUSION_TEST_WHISPER_MODEL` set to a real whisper.cpp
//! model, its file is read, copied byte for byte and handed over (to `FUSION_TEST_SPEECH_OUT` when set). A run on a
//! compute plugin (ADR-041) goes through a stand-in plugin: the job packed, polled, its result (a tar.gz holding
//! out.tar, as SageMaker gives it back) unpacked and imported; and a run stopped while it waits.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use candle_core::quantized::{GgmlDType, QTensor};
use candle_core::{DType, Device, Tensor};
use fusion_config::Settings;
use serde_json::{Value, json};

use super::{call, dir, fixture, os};
use crate::speech::data::{self, Kind, Split};
use crate::speech::ggml::{self, Hparams};
use crate::speech::wer;

const D: usize = 64;

fn hp(ftype: i32) -> Hparams {
    Hparams {
        n_vocab: 51865,
        n_audio_ctx: 8,
        n_audio_state: D as i32,
        n_audio_head: 2,
        n_audio_layer: 4,
        n_text_ctx: 8,
        n_text_state: D as i32,
        n_text_head: 2,
        n_text_layer: 4,
        n_mels: 80,
        ftype,
    }
}

fn randn(shape: &[usize], seed: u64) -> Vec<f32> {
    let mut r = fastrand::Rng::with_seed(seed);
    (0..shape.iter().product::<usize>())
        .map(|_| r.f32() - 0.5)
        .collect()
}

/// A tensor's bytes in a ggml type, from values in PyTorch's shape.
fn bytes(vals: &[f32], shape: &[usize], t: u32) -> Vec<u8> {
    let x = Tensor::from_vec(vals.to_vec(), shape, &Device::Cpu).unwrap();
    match t {
        0 => vals.iter().flat_map(|v| v.to_le_bytes()).collect(),
        1 => x
            .to_dtype(DType::F16)
            .unwrap()
            .flatten_all()
            .unwrap()
            .to_vec1::<half::f16>()
            .unwrap()
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
        8 => QTensor::quantize(&x, GgmlDType::Q8_0)
            .unwrap()
            .data()
            .unwrap()
            .into_owned(),
        6 => QTensor::quantize(&x, GgmlDType::Q5_0)
            .unwrap()
            .data()
            .unwrap()
            .into_owned(),
        _ => unreachable!(),
    }
}

/// An invented whisper model, one block each side: (whisper.cpp name, PyTorch shape, type).
fn parts(q: u32) -> Vec<(&'static str, Vec<usize>, u32)> {
    vec![
        ("encoder.positional_embedding", vec![8, D], 0),
        ("encoder.conv1.weight", vec![D, 80, 3], 1),
        ("encoder.conv1.bias", vec![D, 1], 0),
        ("encoder.blocks.0.attn.query.weight", vec![D, D], q),
        ("encoder.blocks.0.attn.query.bias", vec![D], 0),
        ("encoder.blocks.0.attn.key.weight", vec![D, D], q),
        ("encoder.blocks.0.mlp.0.weight", vec![4 * D, D], q),
        ("encoder.blocks.0.mlp_ln.weight", vec![D], 0),
        ("encoder.ln_post.weight", vec![D], 0),
        ("decoder.positional_embedding", vec![8, D], 0),
        ("decoder.token_embedding.weight", vec![32, D], q),
        ("decoder.blocks.0.attn.query.weight", vec![D, D], q),
        ("decoder.blocks.0.attn.value.weight", vec![D, D], q),
        ("decoder.blocks.0.cross_attn.out.weight", vec![D, D], q),
        ("decoder.blocks.0.mlp.2.weight", vec![D, 4 * D], q),
        ("decoder.ln.bias", vec![D], 0),
    ]
}

/// The invented model written to `path` with its 2-d weights in type `q`: the values by name.
fn invented(path: &Path, q: u32) -> HashMap<String, Vec<f32>> {
    let mut vals = HashMap::new();
    let mut tensors = Vec::new();
    for (k, (name, shape, t)) in parts(q).into_iter().enumerate() {
        let v = randn(&shape, k as u64 + 7);
        let ne: Vec<usize> = shape.iter().rev().copied().collect();
        tensors.push((name.to_string(), ne, t, bytes(&v, &shape, t)));
        vals.insert(name.to_string(), v);
    }
    let mel = vec![0.25f32; 80 * 201];
    let vocab: Vec<Vec<u8>> = (0..10).map(|i| format!("t{i}").into_bytes()).collect();
    ggml::write(path, &hp(q as i32), (80, 201, &mel), &vocab, &tensors).unwrap();
    vals
}

#[test]
fn names_map_both_ways() {
    for (name, _, _) in parts(8) {
        let hf = ggml::to_hf(name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(ggml::to_ggml(&hf).as_deref(), Some(name), "{name} -> {hf}");
    }
    assert_eq!(
        ggml::to_hf("decoder.blocks.3.cross_attn.key.weight").as_deref(),
        Some("model.decoder.layers.3.encoder_attn.k_proj.weight")
    );
    assert_eq!(
        ggml::to_ggml("model.encoder.layers.0.self_attn.k_proj.weight").as_deref(),
        Some("encoder.blocks.0.attn.key.weight")
    );
    assert_eq!(ggml::to_ggml("proj_out.weight"), None);
    assert_eq!(hp(8).processor_repo(), "openai/whisper-tiny");
    let v3 = Hparams {
        n_mels: 128,
        n_vocab: 51866,
        n_audio_layer: 32,
        n_text_layer: 4,
        ..hp(8)
    };
    assert_eq!(v3.processor_repo(), "openai/whisper-large-v3-turbo");
}

#[test]
fn a_model_is_read_and_copied_byte_for_byte() {
    let d = dir("speech-copy").unwrap();
    for q in [1u32, 8, 6] {
        let src = d.0.join(format!("m{q}.bin"));
        let vals = invented(&src, q);
        let m = ggml::open(&src).unwrap();
        assert_eq!(m.hparams, hp(q as i32));
        assert_eq!(m.tensors.len(), parts(q).len());
        let e = m.get("encoder.conv1.bias").unwrap();
        assert_eq!(e.ne, vec![1, D]);
        // values come back (f32 exactly)
        let pe = m
            .tensor(m.get("decoder.positional_embedding").unwrap())
            .unwrap();
        assert_eq!(
            pe.flatten_all().unwrap().to_vec1::<f32>().unwrap(),
            vals["decoder.positional_embedding"]
        );
        let out = d.0.join(format!("copy{q}.bin"));
        let done = ggml::merge(&m, &[], &out).unwrap();
        assert_eq!(done.changed, 0);
        assert_eq!(
            fusion_crypt::door::read(&out).unwrap(),
            std::fs::read(&src).unwrap()
        );
    }
    // not whisper.cpp's: refused with why
    let junk = d.0.join("junk.bin");
    std::fs::write(&junk, b"GGUF....").unwrap();
    let e = ggml::open(&junk).unwrap_err();
    assert!(
        e.message.contains("isn't a whisper.cpp model"),
        "{}",
        e.message
    );
}

#[test]
fn the_weights_are_handed_over_as_safetensors() {
    let d = dir("speech-st").unwrap();
    let src = d.0.join("m.bin");
    let vals = invented(&src, 8);
    let m = ggml::open(&src).unwrap();
    let out = d.0.join("base").join("model.safetensors");
    ggml::export_safetensors(&m, &out).unwrap();
    let st = candle_core::safetensors::load_buffer(
        &fusion_crypt::door::read(&out).unwrap(),
        &Device::Cpu,
    )
    .unwrap();
    assert_eq!(st.len(), parts(8).len());
    let bias = &st["model.encoder.conv1.bias"];
    assert_eq!(bias.dims(), &[D]);
    assert_eq!(bias.dtype(), DType::F32);
    let q = &st["model.decoder.layers.0.self_attn.q_proj.weight"];
    assert_eq!(q.dims(), &[D, D]);
    assert_eq!(q.dtype(), DType::F16);
    let got = q
        .to_dtype(DType::F32)
        .unwrap()
        .flatten_all()
        .unwrap()
        .to_vec1::<f32>()
        .unwrap();
    let want = &vals["decoder.blocks.0.attn.query.weight"];
    let worst = got
        .iter()
        .zip(want)
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(worst < 0.01, "q8_0 then f16 off by {worst}");
    assert_eq!(st["model.encoder.conv1.weight"].dims(), &[D, 80, 3]);
    let about: Value = serde_json::from_slice(
        &fusion_crypt::door::read(d.0.join("base").join("fusion-base.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(about["config"]["encoder_ffn_dim"], json!(4 * D));
    assert_eq!(about["processor_repo"], json!("openai/whisper-tiny"));
}

/// A PEFT adapter on two of the invented model's weights.
fn adapter(dirp: &Path, rank: usize, alpha: f64) -> HashMap<String, (Vec<f32>, Vec<f32>)> {
    std::fs::create_dir_all(dirp).unwrap();
    let mut t = HashMap::new();
    let mut ab = HashMap::new();
    for (k, hf) in [
        "model.decoder.layers.0.self_attn.q_proj",
        "model.decoder.layers.0.fc2",
    ]
    .iter()
    .enumerate()
    {
        let (out, inn) = if hf.ends_with("fc2") {
            (D, 4 * D)
        } else {
            (D, D)
        };
        let a = randn(&[rank, inn], 100 + k as u64);
        let b = randn(&[out, rank], 200 + k as u64);
        t.insert(
            format!("base_model.model.{hf}.lora_A.weight"),
            Tensor::from_vec(a.clone(), (rank, inn), &Device::Cpu).unwrap(),
        );
        t.insert(
            format!("base_model.model.{hf}.lora_B.weight"),
            Tensor::from_vec(b.clone(), (out, rank), &Device::Cpu).unwrap(),
        );
        ab.insert(ggml::to_ggml(&format!("{hf}.weight")).unwrap(), (a, b));
    }
    candle_core::safetensors::save(&t, dirp.join("adapter_model.safetensors")).unwrap();
    std::fs::write(
        dirp.join("adapter_config.json"),
        json!({"r": rank, "lora_alpha": alpha, "peft_type": "LORA", "fan_in_fan_out": false})
            .to_string(),
    )
    .unwrap();
    ab
}

#[test]
fn an_adapter_is_merged_in_each_weights_own_type() {
    let d = dir("speech-merge").unwrap();
    for q in [1u32, 8] {
        let src = d.0.join(format!("m{q}.bin"));
        let vals = invented(&src, q);
        let ab = adapter(&d.0.join(format!("ad{q}")), 4, 8.0);
        let lora = ggml::read_lora(&d.0.join(format!("ad{q}"))).unwrap();
        assert_eq!((lora.rank, lora.scale), (4, 2.0));
        let m = ggml::open(&src).unwrap();
        let out = d.0.join(format!("merged{q}.bin"));
        let done = ggml::merge(&m, &lora.deltas, &out).unwrap();
        assert_eq!(done.changed, 2);
        assert_eq!(
            fusion_crypt::door::open(&out).unwrap().len().unwrap(),
            std::fs::metadata(&src).unwrap().len()
        );
        let m2 = ggml::open(&out).unwrap();
        for e in &m2.tensors {
            let before = m.get(&e.name).unwrap();
            assert_eq!(e.ttype, before.ttype, "{}", e.name);
            if let Some((a, b)) = ab.get(&e.name) {
                let s = e.shape();
                let (out_d, in_d) = (s[0], s[1]);
                let got = m2
                    .tensor(e)
                    .unwrap()
                    .flatten_all()
                    .unwrap()
                    .to_vec1::<f32>()
                    .unwrap();
                let w = &vals[&e.name];
                let mut worst = 0f32;
                for i in 0..out_d {
                    for j in 0..in_d {
                        let delta: f32 =
                            (0..4).map(|r| b[i * 4 + r] * a[r * in_d + j]).sum::<f32>() * 2.0;
                        worst = worst.max((got[i * in_d + j] - (w[i * in_d + j] + delta)).abs());
                    }
                }
                assert!(worst < 0.05, "{} off by {worst}", e.name);
            } else {
                assert_eq!(
                    m2.raw(e).unwrap(),
                    m.raw(before).unwrap(),
                    "{} copied as it was",
                    e.name
                );
            }
        }
    }
    // an adapter for another model is refused
    let src = d.0.join("m8.bin");
    let m = ggml::open(&src).unwrap();
    let bad = vec![(
        "decoder.blocks.9.attn.query.weight".to_string(),
        Tensor::zeros((D, D), DType::F32, &Device::Cpu).unwrap(),
    )];
    assert!(
        ggml::merge(&m, &bad, &d.0.join("bad.bin"))
            .unwrap_err()
            .message
            .contains("another model")
    );
}

#[test]
fn word_error_rate() {
    assert_eq!(
        wer::normalize("Hello, World!  It's   fine."),
        "hello world it's fine"
    );
    assert_eq!(wer::normalize("'quoted' — dash"), "quoted dash");
    let c = wer::words("the cat sat on the mat", "the cat sit on mat");
    assert_eq!((c.n, c.sub, c.del, c.ins), (6, 1, 1, 0));
    assert!((c.rate() - 2.0 / 6.0).abs() < 1e-9);
    let c = wer::words("a b", "a x b c");
    assert_eq!((c.sub, c.del, c.ins), (0, 0, 2));
    assert_eq!(wer::words("", "").rate(), 0.0);
    assert_eq!(
        wer::words("Assalam o alaikum", "assalam o alaikum.").errors(),
        0
    );
    assert_eq!(wer::chars("abc", "abd").sub, 1);
    let mut t = wer::Count::default();
    t.add(wer::words("one two", "one"));
    t.add(wer::words("three", "three"));
    assert_eq!((t.n, t.errors()), (3, 1));
}

#[test]
fn recordings_keep_their_split() {
    let line = |m: i64, key: &str, kind: Kind| data::Line {
        media_id: m,
        idx: 0,
        t0: 0.0,
        t1: 1.0,
        text: "x".into(),
        heard: "y".into(),
        kind,
        path: String::new(),
        key: key.into(),
    };
    let mut lines = Vec::new();
    for m in 0..60 {
        for _ in 0..3 {
            lines.push(line(m, &format!("rec-{m}"), Kind::Corrected));
        }
    }
    let (s1, moved) = data::splits(&lines);
    assert_eq!(moved, 0);
    let test = s1.values().filter(|s| **s == Split::Test).count();
    assert!((3..=20).contains(&test), "{test} of 60 in test");
    // more lines don't move a recording
    lines.push(line(99, "rec-99", Kind::Corrected));
    let (s2, _) = data::splits(&lines);
    for m in 0..60 {
        assert_eq!(s1[&m], s2[&m]);
    }
    // two recordings, both in train by their buckets: one moves to test, the other stays to train on
    let few: Vec<data::Line> = (0..2)
        .flat_map(|m| (0..20).map(move |_| line(m, &format!("k{m}"), Kind::Corrected)))
        .collect();
    let (s, _) = data::splits(&few);
    assert_eq!(s.values().filter(|x| **x == Split::Test).count(), 1);
    assert_eq!(s.values().filter(|x| **x != Split::Test).count(), 1);
    // WAV out and back
    let x: Vec<f32> = (0..400)
        .map(|i| ((i % 50) as f32 - 25.0) / 32768.0)
        .collect();
    assert_eq!(data::unwav(&data::wav(&x)).unwrap(), x);
}

// --- the loop on a fixture copy -------------------------------------------------------------------------

/// (recording, from) -> (heard, corrected): what the stand-in whisper.cpp says for a clip.
static LINES: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);

fn clip_key(samples: &[f32]) -> String {
    samples
        .iter()
        .take(32)
        .map(|v| format!("{}", (v * 32768.0).round() as i32))
        .collect::<Vec<_>>()
        .join(",")
}

/// Invented audio: the clip's length, a pattern from its place (so the stand-in knows which line it is).
fn fake_cut(_cfg: &Settings, path: &str, from: f64, to: f64) -> Result<Vec<f32>, String> {
    let n = ((to - from) * 16000.0) as usize;
    let mut r = fastrand::Rng::with_seed(
        path.bytes()
            .fold(from.to_bits(), |h, b| h.rotate_left(5) ^ u64::from(b)),
    );
    let s: Vec<f32> = (0..n)
        .map(|_| f32::from(r.i16(-3000..3000)) / 32768.0)
        .collect();
    let mut g = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    let key = format!("{path}@{from:.3}");
    let known = g.get_or_insert_with(HashMap::new).get(&key).cloned();
    if let Some(v) = known {
        g.get_or_insert_with(HashMap::new).insert(clip_key(&s), v);
    }
    Ok(s)
}

/// The stand-in whisper.cpp: a fine-tuned model hears the corrected words, the base what it heard first.
fn fake_transcribe(model: &Path, samples: &[f32], _cfg: &Settings) -> Result<String, String> {
    let g = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    let (heard, fixed) = g
        .as_ref()
        .and_then(|m| m.get(&clip_key(samples)))
        .cloned()
        .ok_or("a clip the stand-in doesn't know")?;
    let tuned = model.to_string_lossy().contains("/models/");
    Ok(if tuned { fixed } else { heard })
}

/// What the stand-in compute plugin was asked (action, checkpoint).
static REMOTE: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());
/// While set, the stand-in never finishes.
static HOLD: AtomicBool = AtomicBool::new(false);
/// What the stand-in AI budget has left (USD), and what was written to the stand-in ledger (run, usd).
static LEFT: Mutex<f64> = Mutex::new(100.0);
static SPENT: Mutex<Vec<(String, f64)>> = Mutex::new(Vec::new());

fn fake_check(_run: &str, _plugin: &str, usd: f64) -> Result<(), String> {
    let left = *LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    if usd > left {
        Err(format!("this month's AI budget has ${left:.2} left"))
    } else {
        Ok(())
    }
}

fn fake_record(run: &str, _plugin: &str, _what: &str, usd: f64) {
    SPENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((run.to_string(), usd));
}

fn tar_names(f: &Path) -> Vec<String> {
    let mut a = tar::Archive::new(std::fs::File::open(f).unwrap());
    a.entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect()
}

/// A compute plugin on this computer: checks the job as packed, then "trains" (an invented adapter).
fn fake_plugin(
    _plugin: &str,
    _node: &str,
    params: Value,
    ck: Option<Value>,
    work: &Path,
) -> Result<Value, String> {
    let action = params["action"].as_str().unwrap_or("").to_string();
    REMOTE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((action.clone(), ck.clone().unwrap_or(Value::Null)));
    // started six minutes ago at $2 an hour: $0.20 so far
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        - 360.0;
    let started = ck
        .as_ref()
        .and_then(|c| c["started"].as_f64())
        .unwrap_or(started);
    let waiting = json!({"pending": true, "retry_after_s": 1,
        "checkpoint": {"pod": "p1", "message": "training", "started": started, "usd_per_hour": 2.0}});
    match action.as_str() {
        "check" => Ok(
            json!({"outputs": {"ok": true, "checks": [{"what": "keys", "ok": true, "detail": "fine"}]}}),
        ),
        "quote" => Ok(
            json!({"outputs": {"usd_per_hour": 2.0, "max_hours": 3.0, "estimated": false,
                                         "what": "1 × stand-in GPU"}}),
        ),
        "start" => {
            let names = tar_names(&work.join("job.tar"));
            for want in [
                "job/job.json",
                "job/train.py",
                "job/data/manifest.json",
                "base/model.safetensors",
                "remote.sh",
            ] {
                if !names.iter().any(|n| n == want) {
                    return Err(format!("{want} isn't in the job: {names:?}"));
                }
            }
            if names
                .iter()
                .any(|n| n.starts_with("job/out") || n == "job/state.json")
            {
                return Err(format!("the job holds more than it should: {names:?}"));
            }
            Ok(waiting)
        }
        "poll" if HOLD.load(Ordering::SeqCst) => Ok(waiting),
        "poll" => {
            let made = work.join("made");
            adapter(&made.join("out").join("adapter"), 4, 8.0);
            std::fs::write(made.join("out").join("exit_code"), "0\n").unwrap();
            let inner = work.join("out.tar");
            let mut t = tar::Builder::new(std::fs::File::create(&inner).unwrap());
            t.append_dir_all("out", made.join("out")).unwrap();
            t.into_inner().unwrap();
            let gz = flate2::write::GzEncoder::new(
                std::fs::File::create(work.join("result.tar.gz")).unwrap(),
                flate2::Compression::fast(),
            );
            let mut t = tar::Builder::new(gz);
            t.append_path_with_name(&inner, "out.tar").unwrap();
            t.into_inner().unwrap().finish().unwrap();
            std::fs::remove_file(&inner).unwrap();
            std::fs::remove_dir_all(&made).unwrap();
            Ok(
                json!({"outputs": {"result": "result.tar.gz"}, "facts": {"hours": 0.1, "usd": 0.25}}),
            )
        }
        "stop" => Ok(json!({"outputs": {"stopped": true}})),
        other => Err(format!("unknown action {other}")),
    }
}

fn fake_places() -> Vec<Value> {
    vec![json!({"id": "standin", "node": "train", "name": "Stand-in GPU"})]
}

/// A run's state once it's no longer running (at most 60 s).
fn settled(api: &std::sync::Arc<fusion_reads::api::Api>, name: &str) -> Value {
    for _ in 0..600 {
        let (_, v) = call(
            api,
            "GET /api/tune/speech/runs/{name}",
            &[("name", name)],
            &[],
            "",
        );
        if v["run"]["state"] != json!("running") {
            return v["run"].clone();
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{name} still running after 60 s");
}

#[test]
fn the_whole_loop_on_a_fixture_copy() {
    crate::speech::set_cut(fake_cut);
    crate::speech::set_transcriber(fake_transcribe);
    let h = fixture("speech-loop").unwrap();
    let home = h.home();
    let st = h.api.store().unwrap();
    // the owner's whisper.cpp model, invented, set as the speech model
    let model = home.join("ggml-base-model.bin");
    invented(&model, 8);
    let cfg_file = home.join("config.yml");
    let mut cfg = std::fs::read_to_string(&cfg_file).map_err(os).unwrap();
    cfg.push_str(&format!("model: {}\nlanguage: ur\n", model.display()));
    std::fs::write(&cfg_file, cfg).unwrap();

    // nothing corrected yet: GET says so and makes nothing
    let (code, v) = call(&h.api, "GET /api/tune/speech", &[], &[], "");
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["corrected"], json!(0));
    assert_eq!(v["base"]["processor_repo"], json!("openai/whisper-tiny"));
    assert!(!crate::speech::dir(&home).exists());
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "bundle"}"#,
    );
    assert_eq!(code, 400, "{v}");

    // the owner corrects 3 of every 4 lines, and undoes one correction (it doesn't count)
    let rows = fusion_reads::db::all(&st, "SELECT s.media_id AS m, s.idx AS i, s.t0 AS t0, s.text AS t, md.path AS p FROM segments s JOIN media md ON md.id = s.media_id ORDER BY s.media_id, s.idx", &[]).unwrap();
    let at = fusion_reads::db::at;
    let mut known = HashMap::new();
    let mut fixed = 0;
    for (k, r) in rows.iter().enumerate() {
        let (m, i) = (
            fusion_reads::db::i(at(r, "m")).unwrap(),
            fusion_reads::db::i(at(r, "i")).unwrap(),
        );
        let t0 = match at(r, "t0") {
            pycompat::Py::Float(f) => *f,
            _ => 0.0,
        };
        let heard = at(r, "t").to_str();
        let path = at(r, "p").to_str();
        let now = if k % 4 != 0 {
            let new = format!("{heard} theek hai");
            fusion_reads::catalog::edit_segment(
                &st,
                m,
                i,
                Some(new.clone()),
                None,
                None,
                "owner",
                true,
            )
            .unwrap();
            fixed += 1;
            new
        } else {
            heard.clone()
        };
        known.insert(
            format!("{path}@{:.3}", (t0 - data::PAD).max(0.0)),
            (heard, now),
        );
    }
    *LINES.lock().unwrap_or_else(PoisonError::into_inner) = Some(known);
    let (m0, i0) = {
        let r = &rows[1];
        (
            fusion_reads::db::i(at(r, "m")).unwrap(),
            fusion_reads::db::i(at(r, "i")).unwrap(),
        )
    };
    let back = at(&rows[1], "t").to_str();
    fusion_reads::catalog::edit_segment(&st, m0, i0, Some(back), None, None, "owner", true)
        .unwrap();
    let lines = data::lines(&st, 0.5).unwrap();
    let corrected = lines.iter().filter(|l| l.kind == Kind::Corrected).count();
    assert_eq!(corrected, fixed - 1);
    assert!(
        lines
            .iter()
            .all(|l| !(l.media_id == m0 && l.idx == i0 && l.kind == Kind::Corrected))
    );
    let heard = lines.iter().filter(|l| l.kind == Kind::AsHeard).count();
    assert!(heard > 0 && heard <= corrected / 2 + 5, "{heard} as heard");

    // a bundle: the folder for a computer with a GPU
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "bundle", "name": "first"}"#,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["run"]["state"], json!("prepared"));
    let run = PathBuf::from(v["run"]["folder"].as_str().unwrap());
    for f in [
        "job.json",
        "train.py",
        "requirements.txt",
        "run.sh",
        "README.txt",
        "data/manifest.json",
        "data/train/metadata.jsonl",
        "data/test/metadata.jsonl",
    ] {
        assert!(run.join(f).is_file(), "{f}");
    }
    let job: Value = serde_json::from_slice(&std::fs::read(run.join("job.json")).unwrap()).unwrap();
    assert_eq!(job["language"], json!("ur"));
    assert_eq!(job["ggml"], json!(model.to_string_lossy()));
    let base = PathBuf::from(job["base"].as_str().unwrap());
    assert!(base.join("model.safetensors").is_file());
    let test = data::read_split(&run.join("data"), Split::Test).unwrap();
    assert!(test.iter().filter(|r| r.3 == "corrected").count() >= data::MIN_TEST);
    // no recording in two splits
    let ids = |s: Split| -> std::collections::HashSet<String> {
        data::read_split(&run.join("data"), s)
            .unwrap()
            .iter()
            .map(|r| {
                r.0.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .split('-')
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect()
    };
    assert!(ids(Split::Train).is_disjoint(&ids(Split::Test)));
    // a name taken
    let (code, _) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "bundle", "name": "first"}"#,
    );
    assert_eq!(code, 409);
    // importing before there's an adapter says what to do
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/runs/{name}/import",
        &[("name", "first")],
        &[],
        "",
    );
    assert_eq!(code, 400);
    assert!(v.to_string().contains("no adapter yet"), "{v}");

    // the trainer's out/ copied back (an invented adapter), imported: merged, measured
    adapter(&run.join("out").join("adapter"), 4, 8.0);
    std::fs::write(
        run.join("out").join("result.json"),
        r#"{"best_epoch": 2, "steps": 30}"#,
    )
    .unwrap();
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/runs/{name}/import",
        &[("name", "first")],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    let r = &v["model"];
    assert!(r["before"]["wer"].as_f64().unwrap() > 0.1, "{r}");
    assert_eq!(r["after"]["wer"], json!(0.0));
    assert_eq!(r["after"]["drift"], json!(0.0));
    assert_eq!(r["better"], json!(true));
    assert_eq!(r["lora"]["weights"], json!(2));
    assert!(!r["examples"].as_array().unwrap().is_empty());
    let tuned = crate::speech::models::model_file(&home, "first");
    assert!(ggml::open(&tuned).is_ok());

    // switched: transcription uses it, then back
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/models/{name}/use",
        &[("name", "first")],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        h.api.cfg().unwrap().get("model").to_str(),
        tuned.to_string_lossy()
    );
    let (_, v) = call(&h.api, "GET /api/tune/speech", &[], &[], "");
    assert_eq!(v["in_use"], json!("first"));
    // a new run is trained on the owner's model, not on the fine-tuned one
    assert_eq!(v["base"]["file"], json!(model.to_string_lossy()));
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/models/{name}/use",
        &[("name", "none")],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        h.api.cfg().unwrap().get("model").to_str(),
        model.to_string_lossy()
    );
    let (_, v) = call(&h.api, "GET /api/tune/speech", &[], &[], "");
    assert_eq!(v["in_use"], Value::Null);

    // on a compute plugin: packed, polled, its result unpacked and imported
    crate::speech::remote::set_plugins(fake_plugin, fake_places);
    crate::speech::remote::set_spend(fake_check, fake_record);
    let (_, v) = call(&h.api, "GET /api/tune/speech", &[], &[], "");
    assert_eq!(v["places"][0]["where"], json!("plugin:standin"), "{v}");
    // its price, asked first: nothing made
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "plugin:standin", "quote": true}"#,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["quote"]["usd_per_hour"], json!(2.0), "{v}");
    assert_eq!(v["quote"]["max_usd"], json!(6.0), "{v}");
    // more than the budget has left: refused before anything leaves the computer
    *LEFT.lock().unwrap_or_else(PoisonError::into_inner) = 5.0;
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "plugin:standin", "name": "too-dear"}"#,
    );
    assert_eq!(code, 400, "{v}");
    assert!(v.to_string().contains("may cost up to $6.00"), "{v}");
    assert!(v.to_string().contains("$5.00 left"), "{v}");
    *LEFT.lock().unwrap_or_else(PoisonError::into_inner) = 100.0;
    REMOTE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "plugin:nowhere"}"#,
    );
    assert_eq!(code, 400);
    assert!(v.to_string().contains("Settings › Plugins"), "{v}");
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "plugin:standin", "name": "second"}"#,
    );
    assert_eq!(code, 200, "{v}");
    let r = settled(&h.api, "second");
    assert_eq!(r["state"], json!("imported"), "{r}");
    // what the provider billed, written once
    assert_eq!(r["cost"]["spent"], json!(0.25), "{r}");
    assert_eq!(r["cost"]["max_usd"], json!(6.0), "{r}");
    assert_eq!(
        SPENT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        [("second".to_string(), 0.25)]
    );
    let asked: Vec<String> = REMOTE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|a| a.0.clone())
        .collect();
    assert_eq!(asked, ["quote", "start", "poll"]);
    assert_eq!(
        REMOTE.lock().unwrap_or_else(PoisonError::into_inner)[2].1["pod"],
        json!("p1")
    );
    assert!(ggml::open(&crate::speech::models::model_file(&home, "second")).is_ok());
    let second_run = crate::speech::job::run_dir(&home, "second");
    assert!(!second_run.join("remote").join("job.tar").exists());
    assert!(!second_run.join("remote").join("result.tar.gz").exists());

    // stopped while it waits: the plugin is told, with its checkpoint
    HOLD.store(true, Ordering::SeqCst);
    REMOTE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "plugin:standin", "name": "third"}"#,
    );
    assert_eq!(code, 200, "{v}");
    for _ in 0..100 {
        if REMOTE.lock().unwrap_or_else(PoisonError::into_inner).len() >= 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/runs/{name}/stop",
        &[("name", "third")],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    let r = settled(&h.api, "third");
    assert_eq!(r["state"], json!("stopped"), "{r}");
    let last = REMOTE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .last()
        .cloned()
        .unwrap();
    assert_eq!(last.0, "stop");
    assert_eq!(last.1["pod"], json!("p1"));
    // the time it ran, at its hourly rate (about six minutes at $2)
    let spent = SPENT.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let third: f64 = spent.iter().filter(|s| s.0 == "third").map(|s| s.1).sum();
    assert!((0.19..0.3).contains(&third), "{spent:?}");
    assert!(r["cost"]["spent"].as_f64().unwrap() >= 0.19, "{r}");
    HOLD.store(false, Ordering::SeqCst);

    // the plugin's settings checked, nothing made
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/train",
        &[],
        &[],
        r#"{"where": "plugin:standin", "check": true}"#,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["check"]["ok"], json!(true), "{v}");
    // a trial: invented clips and the model, trained there, brought back and read; nothing imported
    let before = crate::speech::models::list(&home).len();
    let stop = AtomicBool::new(false);
    let mut said = Vec::new();
    let out = crate::speech::trial::run(
        &home,
        "standin",
        &model,
        json!({"max_hours": 0.25}),
        &stop,
        &mut |m| said.push(m.to_string()),
    )
    .unwrap();
    assert!(out.ok, "{out:?}");
    assert_eq!(out.exit_code, "0");
    assert_eq!(out.usd, 0.25);
    assert!(said[0].contains("at most $6.00"), "{said:?}");
    assert_eq!(crate::speech::models::list(&home).len(), before);
    assert!(
        SPENT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|s| s.0.starts_with("trial-") && s.1 == 0.25)
    );
    let asked: Vec<(String, Value)> = REMOTE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let start = asked.iter().rev().find(|a| a.0 == "start").unwrap();
    assert_eq!(start.1, Value::Null);
    // over the budget: refused before anything is made
    *LEFT.lock().unwrap_or_else(PoisonError::into_inner) = 1.0;
    let e = crate::speech::trial::run(&home, "standin", &model, json!({}), &stop, &mut |_| {})
        .unwrap_err();
    assert!(e.contains("may cost up to $6.00"), "{e}");
    *LEFT.lock().unwrap_or_else(PoisonError::into_inner) = 100.0;

    // deleted while in use: transcription goes back first
    call(
        &h.api,
        "POST /api/tune/speech/models/{name}/use",
        &[("name", "first")],
        &[],
        "",
    );
    let (code, _) = call(
        &h.api,
        "DELETE /api/tune/speech/models/{name}",
        &[("name", "first")],
        &[],
        "",
    );
    assert_eq!(code, 200);
    assert_eq!(
        h.api.cfg().unwrap().get("model").to_str(),
        model.to_string_lossy()
    );
    assert!(!crate::speech::models::folder(&home, "first").exists());
    assert!(!run.exists());
    let (code, _) = call(
        &h.api,
        "DELETE /api/tune/speech/models/{name}",
        &[("name", "first")],
        &[],
        "",
    );
    assert_eq!(code, 404);
    // this build has no VM: asking for one says so
    if !crate::speech::job::can_run() {
        let (code, v) = call(&h.api, "POST /api/tune/speech/train", &[], &[], "{}");
        assert_eq!(code, 400);
        assert!(v.to_string().contains("without the sandbox"), "{v}");
    }
}

/// A real whisper.cpp model (`FUSION_TEST_WHISPER_MODEL`): read, copied byte for byte, and handed over as
/// safetensors (to `FUSION_TEST_SPEECH_OUT`, when set, for train.py).
#[test]
fn a_real_model_when_given() {
    let Ok(p) = std::env::var("FUSION_TEST_WHISPER_MODEL") else {
        return;
    };
    let m = ggml::open(Path::new(&p)).unwrap();
    let d = dir("speech-real").unwrap();
    let copy = d.0.join("copy.bin");
    ggml::merge(&m, &[], &copy).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&p).unwrap());
    let out = std::env::var("FUSION_TEST_SPEECH_OUT").map_or(d.0.join("base"), PathBuf::from);
    ggml::export_safetensors(&m, &out.join("model.safetensors")).unwrap();
    if let Ok(a) = std::env::var("FUSION_TEST_SPEECH_ADAPTER") {
        let lora = ggml::read_lora(Path::new(&a)).unwrap();
        let done = ggml::merge(&m, &lora.deltas, &out.join("merged.bin")).unwrap();
        assert!(done.changed > 0);
    }
}

/// Passages picked from Search: added (the words given or the line's own), cleaned (words, times), the transcript
/// fixed only when asked, counted, in the dataset once (as picked, over a correction of the same line), removed.
#[test]
fn picked_passages_join_the_dataset() {
    let h = fixture("speech-picked").unwrap();
    let home = h.home();
    let st = h.api.store().unwrap();
    let at = fusion_reads::db::at;
    let rows = fusion_reads::db::all(
        &st,
        "SELECT media_id AS m, idx AS i, text AS t, t1 - t0 AS d FROM segments \
         WHERE t1 - t0 BETWEEN 0.5 AND 25 ORDER BY media_id, idx LIMIT 4",
        &[],
    )
    .unwrap();
    assert_eq!(rows.len(), 4, "the fixture has lines to pick");
    let mi = |r: &pycompat::Dict| {
        (
            fusion_reads::db::i(at(r, "m")).unwrap(),
            fusion_reads::db::i(at(r, "i")).unwrap(),
        )
    };
    let (m0, i0) = mi(&rows[0]);
    let (m1, i1) = mi(&rows[1]);
    let (m2, i2) = mi(&rows[2]);
    let first_text = at(&rows[0], "t").to_str();

    // three lines picked: one as it is, one with new words (the transcript left alone), one with new words that
    // go into the transcript too; and one that isn't there
    let body = json!({"passages": [
        {"media_id": m0, "idx": i0},
        {"media_id": m1, "idx": i1, "text": "  bilkul   theek hai  "},
        {"media_id": 999_999, "idx": 0},
    ]});
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/picked",
        &[],
        &[],
        &body.to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["added"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(v["skipped"].as_array().unwrap().len(), 1, "{v}");
    assert!(v["fixed"].as_array().unwrap().is_empty());
    let id1 = format!("{m1}-{i1}");
    let p1 = v["passages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!(id1))
        .unwrap();
    assert_eq!(p1["text"], json!("bilkul theek hai"));
    assert!(p1["recording"].is_string());
    let line_text = |m: i64, i: i64| {
        fusion_reads::db::one(
            &st,
            "SELECT text FROM segments WHERE media_id = ? AND idx = ?",
            &[pycompat::Py::Int(m.into()), pycompat::Py::Int(i.into())],
        )
        .unwrap()
        .map(|r| at(&r, "text").to_str())
        .unwrap()
    };
    assert_ne!(
        line_text(m1, i1),
        "bilkul theek hai",
        "the transcript is untouched unless asked"
    );

    let body = json!({"passages": [{"media_id": m2, "idx": i2, "text": "sahi alfaaz"}], "fix_transcript": true});
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/picked",
        &[],
        &[],
        &body.to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["fixed"], json!([format!("{m2}-{i2}")]));
    assert_eq!(line_text(m2, i2), "sahi alfaaz");

    // the cleaning step: the words changed, the clip trimmed; times that make no clip are refused
    let (code, v) = call(
        &h.api,
        "PATCH /api/tune/speech/picked/{id}",
        &[("id", &id1)],
        &[],
        r#"{"text": "bilkul theek hai yaar", "fix_transcript": true}"#,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["fixed"], json!(true));
    assert_eq!(line_text(m1, i1), "bilkul theek hai yaar");
    let (code, _) = call(
        &h.api,
        "PATCH /api/tune/speech/picked/{id}",
        &[("id", &id1)],
        &[],
        r#"{"t0": 5, "t1": 4}"#,
    );
    assert_eq!(code, 400);

    // counted on the page; in the dataset once each, as picked (m2's line was corrected too: still once)
    let (code, v) = call(&h.api, "GET /api/tune/speech", &[], &[], "");
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["picked"], json!(3));
    let lines = data::all_lines(&st, &home, 1.0).unwrap();
    let picked: Vec<_> = lines.iter().filter(|l| l.kind == Kind::Picked).collect();
    assert_eq!(picked.len(), 3);
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.media_id == m2 && l.idx == i2)
            .count(),
        1
    );
    let first = picked
        .iter()
        .find(|l| l.media_id == m0 && l.idx == i0)
        .unwrap();
    assert_eq!(
        first.text,
        first_text.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    let out = dir("speech-picked-export").unwrap();
    let decode = |_: &str, a: f64, b: f64| Ok(vec![0.01f32; ((b - a) * 16000.0) as usize]);
    let ex = data::export(&lines, &out.0, &decode).unwrap();
    let total: usize = Split::ALL.iter().map(|s| ex.checked(*s)).sum();
    assert_eq!(total, lines.iter().filter(|l| l.kind.checked()).count());
    let all_picked: u64 = Split::ALL
        .iter()
        .map(|s| ex.counts[s.name()]["picked"].as_u64().unwrap())
        .sum();
    assert_eq!(all_picked, 3);

    // removed (the transcript keeps its fix), and put back from what the answer holds
    let (code, v) = call(
        &h.api,
        "DELETE /api/tune/speech/picked/{id}",
        &[("id", &id1)],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(line_text(m1, i1), "bilkul theek hai yaar");
    let (_, l) = call(&h.api, "GET /api/tune/speech/picked", &[], &[], "");
    assert_eq!(l["passages"].as_array().unwrap().len(), 2);
    let back = json!({"passages": [v["removed"].clone()]});
    let (code, v) = call(
        &h.api,
        "POST /api/tune/speech/picked",
        &[],
        &[],
        &back.to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["added"], json!([id1]));
    let (code, _) = call(
        &h.api,
        "DELETE /api/tune/speech/picked/{id}",
        &[("id", "1-99999")],
        &[],
        "",
    );
    assert_eq!(code, 404);
}
