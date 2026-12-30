//! The tests, in the library's one test binary: the pieces on their own (units), and the flows API end to end over a
//! real runner on a copy of the fixture's catalogue (e2e: one test, since the runner is the process's own); the LLM and
//! HTTP executors against stand-in servers (llm, http; fake), and end to end through a runner of their own
//! (executors_e2e).

mod actions;
mod agent;
mod atoms;
mod bench;
mod budget;
mod caption;
mod data;
mod e2e;
mod evals;
mod executors_e2e;
mod fake;
mod finder;
mod http;
mod images;
mod llm;
mod lookalike;
mod makedata;
mod making;
mod restore;
mod roles;
mod screen_data;
mod search;
mod shelf;
mod shots;
mod suggest;
mod units;
mod video;
mod vision;
mod who;

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use fusion_config::{PyError, Result};
use fusion_flow::step::{Checkpoint, Step, StepCtx, StepEnv, StepOutputs, Values};
use fusion_flow::{ResourceView, RunId, Shard, StepError};
use fusion_reads::api::Api;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::App;

pub fn os(e: std::io::Error) -> PyError {
    PyError::new("OSError", e.to_string())
}

pub fn fail(m: impl Into<String>) -> PyError {
    PyError::new("AssertionError", m)
}

/// A folder of the test's own (under TMPDIR), gone when dropped.
pub struct Dir(pub PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn dir(name: &str) -> Result<Dir> {
    let d = std::env::temp_dir().join(format!(
        "fusion-steps-{name}-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&d).map_err(os)?;
    Ok(Dir(d))
}

pub fn repo() -> PathBuf {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).to_path_buf()
}

/// A home with a copy of the fixture's catalogue whose recordings point at the repo's own copies of them (read only),
/// and an `Api` over it.
pub fn fixture(d: &Dir) -> Result<(PathBuf, Arc<Api>)> {
    let home = d.0.join("home");
    std::fs::create_dir_all(&home).map_err(os)?;
    let fx = repo().join("rust/fixture/home");
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).map_err(os)?;
    std::fs::copy(fx.join("config.yml"), home.join("config.yml")).map_err(os)?;
    std::fs::write(home.join("web.token"), "tok\n").map_err(os)?;
    let media = repo().join("rust/fixture/media");
    let st = fusion_catalogue::Store::new(&home.join("pytts.db").to_string_lossy())?.open()?;
    fusion_reads::db::exec(
        &st,
        "UPDATE media SET path = replace(path, '/tmp/pytts-rust-fixture/media', ?), dir = ?",
        &[
            pycompat::Py::Str(media.to_string_lossy().into_owned()),
            pycompat::Py::Str(media.to_string_lossy().into_owned()),
        ],
    )?;
    fusion_reads::db::commit(&st)?;
    st.close()?;
    let mut env = fusion_config::Env::default();
    env.set("HOME", &d.0.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &d.0.join("cache").to_string_lossy());
    env.set("PATH", &std::env::var("PATH").unwrap_or_default());
    Ok((home, Arc::new(Api::new(env, None, None))))
}

/// The tests that call a model take turns: the gate (llmgate) is the process's own, set from each test's settings.
static MODEL_CALLS: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

pub async fn model_turn() -> tokio::sync::MutexGuard<'static, ()> {
    MODEL_CALLS.lock().await
}

/// The same, for a test without a runtime of its own (yet).
pub fn model_turn_blocking() -> tokio::sync::MutexGuard<'static, ()> {
    MODEL_CALLS.blocking_lock()
}

/// A host that is the app, for steps that reach it through `as_any`.
pub struct AppHost(pub App);

impl fusion_flow::Host for AppHost {
    fn as_any(&self) -> &dyn std::any::Any {
        &self.0
    }
}

/// What steps share, with the app over `api`.
pub fn env_for(api: &Arc<Api>, d: &Dir) -> StepEnv {
    StepEnv {
        host: Arc::new(AppHost(App::bare(api.clone()))),
        work_root: d.0.join("work"),
    }
}

/// A checkpoint kept in memory.
#[derive(Default)]
pub struct Kept(pub Mutex<Option<Value>>);

impl Checkpoint for Kept {
    fn load(&self) -> Option<Value> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn save(&self, state: &Value) -> std::result::Result<(), StepError> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(state.clone());
        Ok(())
    }
}

/// Runs a step once as the runner would: its params with their defaults, the inputs given.
pub async fn run_step(
    step: &dyn Step,
    env: &StepEnv,
    r: &ResourceView,
    params: Value,
    inputs: Values,
    kept: &Kept,
) -> std::result::Result<StepOutputs, StepError> {
    let full = fusion_flow::params::with_defaults(&step.spec().params, &params);
    let shard = Shard::whole();
    let run = RunId("test-run".into());
    let progress = |_: f64| {};
    let ctx = StepCtx {
        resource: r,
        params: &full,
        shard: &shard,
        run: &run,
        node: "n",
        item: 1,
        attempt: 1,
        cancel: CancellationToken::new(),
        work_dir: env.work_root.join("n"),
        env,
        progress: &progress,
        checkpoint: kept,
    };
    let out = step.run(ctx, inputs).await?;
    // as the engine does: a node that writes more than its role may fails for good
    step.spec()
        .role
        .allows(&out)
        .map_err(|why| StepError::permanent(why).with_kind("role"))?;
    Ok(out)
}

/// config.yml with `from` changed to `to`; a moment later, so the settings' cache sees a new time on it.
pub fn reconfigure(home: &Path, from: &str, to: &str) -> Result<()> {
    let cfg = home.join("config.yml");
    let text = std::fs::read_to_string(&cfg).map_err(os)?;
    if !text.contains(from) {
        return Err(fail(format!("config.yml has no {from}")));
    }
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(&cfg, text.replace(from, to)).map_err(os)?;
    std::thread::sleep(std::time::Duration::from_millis(30));
    Ok(())
}

/// The picture models stood in for (registered once for the whole test run, so every test that needs one uses
/// these): CLIP's picture side gives a picture's mean colour; YOLOX a dog in its first cell; the nudity model never;
/// YuNet one face in the first stride-32 cell; SFace a face's mean colour.
pub fn stand_in_models() {
    fusion_images::infer::set_runner(Box::new(|id, inputs| {
        if id == "clip-vision" {
            // CLIP stood in for: a picture's vector is its mean colour (as CLIP's normalised pixels give it)
            let d = &inputs[0].data;
            let plane = d.len() / 3;
            let mean = |c: usize| d[c * plane..(c + 1) * plane].iter().sum::<f32>() / plane as f32;
            let v = vec![mean(0), mean(1), mean(2)];
            let mut t = fusion_images::infer::Tensor::new(vec![1, 3], v);
            t.name = "image_embeds".into();
            return Ok(vec![t]);
        }
        if id == "yolox" {
            // YOLOX stood in for: a dog of 64 × 32 input px at (32, 16), in stride 32's first cell
            let mut out = vec![0.0f32; 8400 * 85];
            let row = 80 * 80 + 40 * 40;
            out[row * 85..row * 85 + 5].copy_from_slice(&[1.0, 1.0, 2f32.ln(), 0.0, 0.9]);
            out[row * 85 + 5 + 16] = 0.9;
            return Ok(vec![fusion_images::infer::Tensor::new(
                vec![1, 8400, 85],
                out,
            )]);
        }
        if id == "nsfw-vit" {
            // the nudity model stood in for: never
            let mut t = fusion_images::infer::Tensor::new(vec![1, 2], vec![4.0, -4.0]);
            t.name = "logits".into();
            return Ok(vec![t]);
        }
        if id == "sface" {
            let d = &inputs[0].data;
            let plane = d.len() / 3;
            let mean = |c: usize| d[c * plane..(c + 1) * plane].iter().sum::<f32>() / plane as f32;
            let v = vec![mean(0) + 1.0, mean(1) + 1.0, mean(2) + 1.0];
            return Ok(vec![fusion_images::infer::Tensor::new(vec![1, 3], v)]);
        }
        assert_eq!(id, "yunet");
        let (h, w) = (inputs[0].shape[2], inputs[0].shape[3]);
        let mut out = Vec::new();
        for per in [1, 1, 4, 10] {
            for s in [8, 16, 32] {
                out.push(vec![0.0f32; (w / s) * (h / s) * per]);
            }
        }
        out[2][0] = 1.0;
        out[5][0] = 1.0;
        // a face 64 px across (big enough to be matched, ADR-091)
        out[8][..4].copy_from_slice(&[0.5, 0.5, 2f32.ln(), 2f32.ln()]);
        out[11][..10].copy_from_slice(&[0.1, 0.5, 0.9, 0.5, 0.5, 0.9, 0.2, 1.3, 0.8, 1.3]);
        Ok(out
            .into_iter()
            .map(|d| fusion_images::infer::Tensor::new(vec![d.len()], d))
            .collect())
    }));
}

/// CLIP's text side stood in for: words with "dog", "red" or "gun" read as red, "cat" or "blue" as blue, the rest
/// green.
pub fn stand_in_words() {
    fusion_images::infer::set_text_runner(Box::new(|id, texts| {
        assert_eq!(id, "clip-text");
        Ok(texts
            .iter()
            .map(|t| {
                if t.contains("dog") || t.contains("red") || t.contains("gun") {
                    vec![1.0, -1.0, -1.0]
                } else if t.contains("cat") || t.contains("blue") {
                    vec![-1.0, -1.0, 1.0]
                } else {
                    vec![-1.0, 1.0, -1.0]
                }
            })
            .collect())
    }));
}
