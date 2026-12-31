//! The two blocks on the canvas: a whole task, and one step of one. Their names and settings are fusion-routines'
//! ([`fusion_routines::blocks`]), and stay, since people's workflows have them.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, StepError};
use fusion_routines::blocks;
use fusion_routines::play::State;
use serde_json::{Value, json};

use super::play::{self, What};

/// How long a block waits for the computer when something else is using it.
const AGAIN_S: u64 = 10;

struct Uses {
    spec: StepSpec,
    whole: bool,
}

pub fn steps() -> Vec<Arc<dyn Step>> {
    let task = StepSpec::new(blocks::ROUTINE, 1, Class::Io)
        .title("Do a task on this computer")
        .doc(
            "Does a task you showed Fusion on Train your own agent: opens the app, presses and types, step by step. It \
             asks you first before anything is sent, bought or deleted, and waits for you when a password is needed or \
             a thing isn't where it was. Works on a Mac.",
        )
        .group("agent")
        .role(Role::Output)
        .input(Port::new("with", PortType::Any).optional().doc("what goes in the task's blanks, by name; each wins over the block's own"))
        .output(Port::new("done", PortType::Json).doc("true once every step is done"))
        .params(json!({"type": "object", "properties": {
            "routine": {"type": "string", "title": "Task", "default": "", "format": "routine", "description": "one you showed Fusion"},
            "with": {"type": "object", "title": "Its blanks", "default": {}, "description": "what goes in each, by name"}
        }}))
        .memo(false);
    let step = StepSpec::new(blocks::STEP, 1, Class::Io)
        .title("Press or type on this computer")
        .doc(
            "One step in an app on this computer: press a button, type in a field, open an app, choose from a menu. \
             Things are named as they're written on the screen, so it finds them wherever they are. It asks you first \
             before anything is sent, bought or deleted. Works on a Mac.",
        )
        .group("agent")
        .role(Role::Output)
        .input(Port::new("text", PortType::Text).optional().doc("typed instead of the block's own text"))
        .output(Port::new("done", PortType::Json).doc("true once it's done"))
        .params(blocks::schema())
        .memo(false);
    vec![
        Arc::new(Uses {
            spec: task,
            whole: true,
        }),
        Arc::new(Uses {
            spec: step,
            whole: false,
        }),
    ]
}

fn what(whole: bool, params: &Value, inputs: &Inputs) -> Result<What, String> {
    if whole {
        let id = params["routine"].as_str().unwrap_or_default();
        if id.is_empty() {
            return Err("Pick the task to do.".into());
        }
        let mut with = super::words(&params["with"]);
        with.extend(inputs.get("with").map(super::words).unwrap_or_default());
        return Ok(What::Task(id.to_string(), with));
    }
    let mut p = params.clone();
    if let Some(t) = inputs.get("text").filter(|t| !t.is_null()) {
        p["text"] = json!(t.as_str().map_or_else(|| t.to_string(), str::to_string));
    }
    let s = blocks::step(&p)?;
    if let fusion_routines::Step::Type { text, .. } = &s
        && let Some(b) = fusion_routines::routine::blanks_in(text).first()
    {
        return Err(format!(
            "Say what goes in “{b}”: write it in the block's text, or connect a text to it."
        ));
    }
    Ok(What::Step(Box::new(s)))
}

#[async_trait::async_trait]
impl Step for Uses {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let no = |why: String| StepError::permanent(why).with_kind("computer");
        let app = fusion_steps::app_of(ctx.env)
            .ok_or_else(|| no("this is done in the app".to_string()))?;
        if let Some(why) = super::cannot() {
            return Err(no(why));
        }
        let what = what(self.whole, ctx.params, &inputs).map_err(no)?;
        let (api, cancel) = (app.api.clone(), ctx.cancel.clone());
        let end = tokio::task::spawn_blocking(move || {
            let home = fusion_reads::api::home(&api);
            play::whole(&api, &home, &what, &|| cancel.is_cancelled())
        })
        .await
        .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?
        .map_err(no)?;
        match end.map(|n| n.state) {
            None => Err(StepError::pending(
                AGAIN_S,
                "Something else is using the computer. This waits its turn.",
            )),
            Some(State::Done) => Ok(StepOutputs::default().value("done", json!(true))),
            Some(State::Failed { why } | State::Unsure { why }) => Err(no(why)),
            Some(_) if ctx.cancel.is_cancelled() => Err(StepError::cancelled()),
            Some(_) => Err(no(
                "It was stopped, or nobody answered when it asked.".into()
            )),
        }
    }
}
