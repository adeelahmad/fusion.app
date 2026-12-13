//! Screen datasets (unit SC part 3; ADR-052): `data.frames` turns a video's keyframes and the text read on them
//! (`image.ocr`, ADR-046) into dataset examples for vision-language models: a picture of the screen, a prompt, and the
//! text on it as the answer. The rest is the dataset pipeline's own: `data.split` puts them in the draft by recording,
//! `data.review` waits for the owner, `data.version` freezes, and the export copies each row's picture beside it
//! (`images/<sha256>.<ext>`, named by its content).
//!
//! A picture can't be masked the way text is: a frame whose text had anything masked (a name, an e-mail address, a card
//! number) shows it unmasked on screen, so such frames are left out unless the owner asks to keep them.

use std::sync::Arc;

use fusion_datasets::rows::{At, Example, Row, Trace, examples_value};
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Predicate, StepError};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use crate::data::{
    app, dataset_of, dataset_param, int_param, masker_for, schema, step_name, text_param,
};
use crate::llm::py_failure;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Frames::new())]
}

/// The prompt each example asks, unless the step's params give another.
pub const PROMPT: &str = "Read the text on this screen.";

/// `data.frames`: a video's keyframes with their text, as examples.
pub struct Frames {
    spec: StepSpec,
}

impl Frames {
    fn new() -> Frames {
        Frames {
            spec: StepSpec::new("data.frames", 1, Class::Cpu)
                .title("Screen frames")
                .doc(
                    "Makes examples for vision models from a video's keyframes (a screen recording, a meeting's \
                     slides): each is a picture of the screen, a prompt, and the text read on it (Read text, OCR) as \
                     the answer, with personal details in the text masked. A frame whose text had anything masked is \
                     left out, since the picture still shows it; frames with little text are left out too.",
                )
                .group("datasets/select")
                .role(Role::Dataset)
                .input(Port::new("resource", PortType::Resource).doc("the video"))
                .output(Port::new("examples", PortType::Examples))
                .accepts(Predicate::Kind {
                    any: vec!["video".into()],
                })
                .memo(false)
                .params(schema(
                    json!({
                        "dataset": dataset_param(),
                        "prompt": {"type": "string", "default": PROMPT, "title": "Prompt",
                                   "description": "What each example asks about its picture."},
                        "min_chars": {"type": "integer", "minimum": 1, "default": 20, "title": "Least text",
                                      "description": "Frames with fewer letters or digits on screen than this are left out."},
                        "with_masked": {"type": "boolean", "default": false, "title": "Keep frames with masked text",
                                        "description": "Off: a frame whose text had a name, an address or a number masked is left out (its picture still shows it)."},
                        "max": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 500, "title": "At most",
                                "description": "Examples from one video."}
                    }),
                    &[],
                    false,
                )),
        }
    }
}

/// One keyframe with the text read on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub t: Option<f64>,
    pub digest: String,
    pub mime: String,
    pub text: String,
}

/// A picture's name in an export: its SHA-256 and an extension from its type.
pub fn image_name(digest: &str, mime: &str) -> String {
    let ext = match mime {
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    };
    format!("images/{digest}.{ext}")
}

fn letters(s: &str) -> usize {
    s.chars().filter(|c| c.is_alphanumeric()).count()
}

/// Which frames become examples, and what they ask.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub prompt: String,
    /// Letters or digits on screen, at least.
    pub min_chars: usize,
    /// Keep frames whose text had something masked.
    pub with_masked: bool,
    pub max: usize,
}

/// The examples for a video's shots: text masked with `mask`, too-short and (unless `with_masked`) masked frames left
/// out, at most `max`, in time order.
pub fn examples(
    shots: &[Shot],
    pick: &Pick,
    slug: &str,
    step: &str,
    mask: &dyn Fn(&str) -> (String, Vec<fusion_datasets::mask::MaskSpan>),
) -> Vec<Example> {
    let Pick {
        prompt,
        min_chars,
        with_masked,
        max,
    } = pick;
    let (min_chars, with_masked, max) = (*min_chars, *with_masked, *max);
    let mut out = Vec::new();
    for s in shots {
        if out.len() >= max {
            break;
        }
        if letters(&s.text) < min_chars {
            continue;
        }
        let (text, pii) = mask(&s.text);
        if !pii.is_empty() && !with_masked {
            continue;
        }
        let mut row = Row::new("screen.read", prompt.clone(), text);
        row.data = json!({"image": image_name(&s.digest, &s.mime), "t0": s.t});
        row.pii = pii;
        let mut trace = Trace::default();
        trace.step(step);
        out.push(Example::new(
            row,
            At {
                t0: s.t,
                ..At::default()
            },
            trace,
            Some(slug.to_string()),
        ));
    }
    out
}

/// A video resource's keyframes that have a stored picture, with their OCR text, in time order.
fn shots(st: &fusion_catalogue::Store, resource: i64) -> Result<Vec<Shot>, StepError> {
    let rows = db::all(
        st,
        "SELECT k.t0, k.digest, k.mime, (SELECT group_concat(t.text, char(10)) FROM derivatives o \
         JOIN resource_text t ON t.derivative_id = o.id WHERE o.parent_id = k.id AND o.kind = 'ocr' AND t.kind = 'ocr') \
         AS text FROM derivatives k WHERE k.resource_id = ? AND k.kind = 'keyframe' AND k.file IS NOT NULL \
         AND k.digest IS NOT NULL ORDER BY k.t0, k.id",
        &[Py::Int(resource.into())],
    )
    .map_err(|e| py_failure(&e))?;
    Ok(rows
        .iter()
        .map(|r| Shot {
            t: match db::at(r, "t0") {
                Py::Float(x) => Some(*x),
                v => db::i(v).map(|n| n as f64),
            },
            digest: db::at(r, "digest").to_str(),
            mime: db::at(r, "mime").to_str(),
            text: match db::at(r, "text") {
                Py::None => String::new(),
                v => v.to_str(),
            },
        })
        .filter(|s| s.digest.len() == 64 && s.digest.chars().all(|c| c.is_ascii_hexdigit()))
        .collect())
}

#[async_trait::async_trait]
impl Step for Frames {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app(&ctx)?;
        let slug = dataset_of(ctx.params, &[])?;
        let prompt = match text_param(ctx.params, "prompt") {
            p if p.trim().is_empty() => PROMPT.to_string(),
            p => p,
        };
        let min_chars = int_param(ctx.params, "min_chars", 20).max(1) as usize;
        let max = int_param(ctx.params, "max", 500).clamp(1, 5000) as usize;
        let with_masked = ctx
            .params
            .get("with_masked")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let st = app.api.store().map_err(|e| py_failure(&e))?;
        let shots = shots(&st, ctx.resource.id)?;
        let m = masker_for(app, &slug)?;
        let pick = Pick {
            prompt,
            min_chars,
            with_masked,
            max,
        };
        let made = examples(&shots, &pick, &slug, &step_name(&self.spec), &|t| {
            m.mask("output", t)
        });
        Ok(StepOutputs::default().value("examples", examples_value(&made)))
    }
}

impl Frames {
    /// The step on its own (tests).
    #[cfg(test)]
    pub fn for_tests() -> Frames {
        Frames::new()
    }
}
