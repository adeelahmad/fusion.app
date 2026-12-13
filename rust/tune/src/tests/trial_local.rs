//! The training trial end to end on this computer (2026-12-08): `trial::run` (quote, invented clips, whisper
//! handed over as safetensors, packed as a compute plugin takes it, start, poll, the result unpacked) with a
//! stand-in plugin that runs the job here as `remote.sh` would on a GPU, but on the CPU: the real `train.py` with
//! its pinned packages, then the adapter merged back into the whisper.cpp model. What a RunPod, AWS, Lambda or
//! Azure trial adds on top is only the provider's own part (the plugins' tests and their APIs' published specs).
//!
//! Skipped unless both are set: `FUSION_TEST_TRAIN_PYTHON` (a Python with speech/requirements.txt installed, torch
//! from PyTorch's CPU wheels) and `FUSION_TEST_WHISPER_MODEL` (whisper.cpp's ggml-tiny.bin).

use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::speech::{ggml, remote, trial};

fn list() -> Vec<Value> {
    vec![json!({"id": "here", "node": "train", "name": "This computer (test)"})]
}

/// The stand-in plugin: `start` unpacks job.tar and runs the trainer (blocking), as remote.sh does on its GPU;
/// `poll` hands the result back.
fn call(
    _plugin: &str,
    _node: &str,
    params: Value,
    _ck: Option<Value>,
    work: &Path,
) -> Result<Value, String> {
    match params["action"].as_str().unwrap_or("") {
        "quote" => Ok(
            json!({"outputs": {"usd_per_hour": 0.0, "max_hours": 0.5, "estimated": false,
                                         "what": "this computer's CPU (test)"}}),
        ),
        "start" => {
            let run = work.join("run");
            let _ = std::fs::remove_dir_all(&run);
            std::fs::create_dir_all(&run).map_err(|e| e.to_string())?;
            let f = std::fs::File::open(work.join("job.tar")).map_err(|e| e.to_string())?;
            tar::Archive::new(f)
                .unpack(&run)
                .map_err(|e| e.to_string())?;
            assert!(
                run.join("remote.sh").is_file() && run.join("base/model.safetensors").is_file()
            );
            let job = run.join("job");
            std::fs::create_dir_all(job.join("out")).map_err(|e| e.to_string())?;
            let py = std::env::var("FUSION_TEST_TRAIN_PYTHON").map_err(|e| e.to_string())?;
            let out = std::process::Command::new(py)
                .args([
                    "train.py", "--job", ".", "--base", "../base", "--device", "cpu",
                ])
                .current_dir(&job)
                .output()
                .map_err(|e| e.to_string())?;
            let mut log = out.stdout;
            log.extend(out.stderr);
            std::fs::write(job.join("out/train.log"), log).map_err(|e| e.to_string())?;
            std::fs::write(
                job.join("out/exit_code"),
                format!("{}\n", out.status.code().unwrap_or(-1)),
            )
            .map_err(|e| e.to_string())?;
            let mut t = tar::Builder::new(
                std::fs::File::create(work.join("out.tar")).map_err(|e| e.to_string())?,
            );
            t.append_dir_all("out", job.join("out"))
                .map_err(|e| e.to_string())?;
            t.into_inner().map_err(|e| e.to_string())?;
            Ok(json!({"pending": true, "retry_after_s": 5,
                      "checkpoint": {"message": "trained here", "usd_per_hour": 0.0}}))
        }
        "poll" => Ok(json!({"outputs": {"result": "out.tar"}, "facts": {"usd": 0.0}})),
        "stop" => Ok(json!({})),
        other => Err(format!("unexpected action {other}")),
    }
}

#[test]
fn a_trial_trains_whisper_here_and_its_adapter_merges() {
    let (Ok(_), Ok(model)) = (
        std::env::var("FUSION_TEST_TRAIN_PYTHON"),
        std::env::var("FUSION_TEST_WHISPER_MODEL"),
    ) else {
        return;
    };
    let d = super::dir("trial-local").unwrap();
    let home = d.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    remote::set_plugins(call, list);
    let stop = AtomicBool::new(false);
    let mut said = Vec::new();
    let out = trial::run(
        &home,
        "here",
        Path::new(&model),
        json!({}),
        &stop,
        &mut |s: &str| said.push(s.to_string()),
    )
    .unwrap();
    eprintln!("said: {said:#?}\noutcome: {out:#?}");
    assert!(out.ok, "{out:#?}");
    assert_eq!(out.exit_code, "0");

    // the adapter the real trainer wrote merges into the whisper.cpp model, changing it
    let run = std::fs::read_dir(trial::dir(&home))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.join("out/adapter/adapter_model.safetensors").is_file())
        .expect("the run's folder with the adapter");
    let result: Value =
        serde_json::from_slice(&std::fs::read(run.join("out/result.json")).unwrap()).unwrap();
    eprintln!("result.json: {result}");
    let m = ggml::open(Path::new(&model)).unwrap();
    let lora = ggml::read_lora(&run.join("out/adapter")).unwrap();
    let merged = d.0.join("merged.bin");
    let done = ggml::merge(&m, &lora.deltas, &merged).unwrap();
    assert!(done.changed > 0, "the adapter changed nothing");
    assert!(ggml::open(&merged).is_ok(), "the merged model reads back");
}
