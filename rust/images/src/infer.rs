//! Running a model on a picture, without this crate knowing how: the app registers a runner once at start-up (ONNX
//! Runtime through fusion-ml, ADR-048), and the nodes ask for a model by its id (`yunet`, `sface`, ...). Tests register
//! a stand-in. With no runner, a node that needs a model says so ([`ErrorKind::Needs`](crate::ErrorKind::Needs)).

use std::sync::OnceLock;

use crate::{Error, Result};

/// One tensor in or out: its name (empty: the model's first input), shape and values.
#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    pub name: String,
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

impl Tensor {
    pub fn new(shape: Vec<usize>, data: Vec<f32>) -> Tensor {
        Tensor {
            name: String::new(),
            shape,
            data,
        }
    }
}

/// Runs the model `id` on the inputs and gives back its outputs in the model's order (Err in words).
pub type Runner =
    Box<dyn Fn(&str, Vec<Tensor>) -> std::result::Result<Vec<Tensor>, String> + Send + Sync>;

static RUNNER: OnceLock<Runner> = OnceLock::new();

/// Runs models with `f` from now on (the first registration stays).
pub fn set_runner(f: Runner) {
    let _ = RUNNER.set(f);
}

/// Whether a runner is registered.
pub fn ready() -> bool {
    RUNNER.get().is_some()
}

/// Runs the model `id` (Needs when no runner is registered; a model that fails is Unreadable for this picture).
pub fn run(id: &str, inputs: Vec<Tensor>) -> Result<Vec<Tensor>> {
    let Some(f) = RUNNER.get() else {
        return Err(Error::needs(format!(
            "the {id} model can't run here: this build has no model runner"
        )));
    };
    f(id, inputs).map_err(|e| Error::needs(format!("the {id} model didn't run: {e}")))
}

/// Turns texts into vectors with the text model `id` (one each; Err in words).
pub type TextRunner =
    Box<dyn Fn(&str, &[String]) -> std::result::Result<Vec<Vec<f32>>, String> + Send + Sync>;

static TEXT_RUNNER: OnceLock<TextRunner> = OnceLock::new();

/// Embeds texts with `f` from now on (the first registration stays).
pub fn set_text_runner(f: TextRunner) {
    let _ = TEXT_RUNNER.set(f);
}

/// The texts as the text model `id` reads them (Needs when no runner is registered or the model can't run).
pub fn embed_texts(id: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
    let Some(f) = TEXT_RUNNER.get() else {
        return Err(Error::needs(format!(
            "the {id} model can't run here: this build has no model runner"
        )));
    };
    f(id, texts).map_err(|e| Error::needs(format!("the {id} model didn't run: {e}")))
}

/// Runs a model that reads words beside its inputs (`owlv2`): the texts, the other inputs, its outputs (Err in words).
pub type PromptedRunner = Box<
    dyn Fn(&str, &[String], Vec<Tensor>) -> std::result::Result<Vec<Tensor>, String> + Send + Sync,
>;

static PROMPTED_RUNNER: OnceLock<PromptedRunner> = OnceLock::new();

/// Runs word-reading models with `f` from now on (the first registration stays).
pub fn set_prompted_runner(f: PromptedRunner) {
    let _ = PROMPTED_RUNNER.set(f);
}

/// Runs the model `id` on words and inputs (Needs when no runner is registered or the model can't run).
pub fn run_prompted(id: &str, texts: &[String], inputs: Vec<Tensor>) -> Result<Vec<Tensor>> {
    let Some(f) = PROMPTED_RUNNER.get() else {
        return Err(Error::needs(format!(
            "the {id} model can't run here: this build has no model runner"
        )));
    };
    f(id, texts, inputs).map_err(|e| Error::needs(format!("the {id} model didn't run: {e}")))
}

/// Runs a model that writes words about a picture (`blip`, `florence-2`): the model's id, what it is asked (its task
/// prompt; BLIP takes none) and the picture's pixels in, the words out (Err in words).
pub type CaptionRunner =
    Box<dyn Fn(&str, &str, Tensor) -> std::result::Result<String, String> + Send + Sync>;

static CAPTION_RUNNER: OnceLock<CaptionRunner> = OnceLock::new();

/// Runs captioning models with `f` from now on (the first registration stays).
pub fn set_caption_runner(f: CaptionRunner) {
    let _ = CAPTION_RUNNER.set(f);
}

/// The words the captioning model `id` writes for the pixels, asked `prompt` (Needs when no runner is registered or
/// the model can't run).
pub fn caption(id: &str, prompt: &str, pixels: Tensor) -> Result<String> {
    let Some(f) = CAPTION_RUNNER.get() else {
        return Err(Error::needs(format!(
            "the {id} model can't run here: this build has no captioning model"
        )));
    };
    f(id, prompt, pixels).map_err(|e| Error::needs(format!("the {id} model didn't run: {e}")))
}
