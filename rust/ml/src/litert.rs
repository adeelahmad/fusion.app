//! MediaPipe's models (ADR-135): Google's own `.tflite` files and bundles, downloaded once and pinned, turned into
//! ONNX in memory (`fusion-litert`) and run by the ONNX Runtime every other model here runs on.
//!
//! A model's id starts with `mp-` (`models.rs`). One inside a bundle is named after it: `mp-hands/hand_detector.tflite`.

use ort::session::Session;

use crate::{MlError, Model, Result};

/// What every such model's id starts with.
pub const PREFIX: &str = "mp-";

impl From<fusion_litert::Error> for MlError {
    fn from(e: fusion_litert::Error) -> MlError {
        MlError(e.0)
    }
}

/// Gives `f` the bytes of `id`: a model file, or a part of a bundle.
pub(crate) fn with<T>(id: &str, f: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
    let (file, part) = id.split_once('/').map_or((id, None), |(f, p)| (f, Some(p)));
    let path = crate::vision::downloaded(file)?;
    let bytes = std::fs::read(&path).map_err(|e| MlError(format!("{}: {e}", path.display())))?;
    let model = match part {
        None => &bytes[..],
        Some(part) => fusion_litert::bundle::file(&bytes, part)?,
    };
    f(model)
}

/// The ONNX form of the first graph of model `id`.
fn onnx(id: &str) -> Result<Vec<u8>> {
    with(id, |b| Ok(fusion_litert::to_onnx(b, 0)?))
}

/// The numbers a bundle keeps beside its models (`.pb` and `.binarypb` parts), None for a model.
pub(crate) fn tables(id: &str) -> Result<Option<Vec<crate::vision::Named>>> {
    if id.ends_with(".binarypb") {
        return with(id, |b| {
            let rest = fusion_litert::bundle::resting_face(b)?;
            let n = rest.points.len();
            Ok(Some(vec![
                ("mesh".into(), vec![rest.mesh.len() / 3, 3], rest.mesh),
                ("points".into(), vec![n], rest.points),
                ("weights".into(), vec![n], rest.weights),
            ]))
        });
    }
    if id.ends_with(".pb") {
        return with(id, |b| {
            let (shape, v) = fusion_litert::bundle::tensor(b)?;
            Ok(Some(vec![("table".into(), shape, v)]))
        });
    }
    Ok(None)
}

/// Model `id`, ready to run.
pub(crate) fn session(id: &str, threads: usize) -> Result<Session> {
    crate::session(Model::Bytes(&onnx(id)?), threads)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ort::value::Tensor;

    /// Every model under `FUSION_LITERT_DIR` (`.tflite` files, any depth) is converted, loaded and run on
    /// a stripy input, and gives finite numbers.
    #[test]
    fn every_model_converts_and_runs() {
        let Some(dir) = std::env::var_os("FUSION_LITERT_DIR") else {
            return;
        };
        let mut todo = vec![std::path::PathBuf::from(dir)];
        let mut failed = Vec::new();
        while let Some(p) = todo.pop() {
            if p.is_dir() {
                todo.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            if p.extension().is_none_or(|e| e != "tflite") {
                continue;
            }
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let started = std::time::Instant::now();
            match try_one(&std::fs::read(&p).unwrap()) {
                Ok(line) => println!("{name}: {line} {:?}", started.elapsed()),
                Err(e) => {
                    println!(
                        "{name}: FAILED {}",
                        e.0.chars().take(600).collect::<String>()
                    );
                    failed.push(name);
                }
            }
        }
        assert!(failed.is_empty(), "{failed:?}");
    }

    fn try_one(b: &[u8]) -> Result<String> {
        if fusion_litert::signatures(b)?.len() > 1 {
            return Ok("a language model, tested in slm.rs".into());
        }
        let mut s = crate::session(Model::Bytes(&fusion_litert::to_onnx(b, 0)?), 4)?;
        let mut feed: Vec<(String, ort::value::DynValue)> = Vec::new();
        for i in s.inputs() {
            let shape: Vec<usize> = i
                .dtype()
                .tensor_shape()
                .unwrap()
                .iter()
                .map(|d| (*d).max(1) as usize)
                .collect();
            let n = shape.iter().product();
            let whole = i.dtype().tensor_type() == Some(ort::value::TensorElementType::Int32);
            feed.push((
                i.name().to_string(),
                if whole {
                    Tensor::from_array((shape, vec![1i32; n]))?.into_dyn()
                } else {
                    Tensor::from_array((
                        shape,
                        (0..n).map(|i| (i % 97) as f32 / 97.0).collect::<Vec<_>>(),
                    ))?
                    .into_dyn()
                },
            ));
        }
        let out = s.run(feed)?;
        let mut line = String::new();
        for (name, v) in out.iter() {
            let (shape, data) = v.try_extract_tensor::<f32>()?;
            if !data.iter().all(|x| x.is_finite()) {
                return Err(MlError(format!("{name} isn't finite")));
            }
            let (lo, hi) = data
                .iter()
                .fold((f32::MAX, f32::MIN), |a, x| (a.0.min(*x), a.1.max(*x)));
            line += &format!("{name}{shape:?} {lo:.3}..{hi:.3}; ");
        }
        Ok(line)
    }
}
