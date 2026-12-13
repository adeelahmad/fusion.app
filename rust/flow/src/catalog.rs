//! The steps a runner knows, by kind: the built-in ones (fusion-steps) and the plugins' nodes.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::error::Problem;
use crate::step::{Readiness, Step, StepEnv};

#[derive(Clone, Default)]
pub struct Catalog {
    steps: BTreeMap<String, Arc<dyn Step>>,
}

impl Catalog {
    pub fn new() -> Catalog {
        Catalog::default()
    }

    /// Adds a step (a later one of the same kind takes its place); refused when its spec is wrong.
    pub fn register(&mut self, s: Arc<dyn Step>) -> Result<(), Vec<Problem>> {
        let problems = s.spec().check();
        if !problems.is_empty() {
            return Err(problems);
        }
        self.steps.insert(s.spec().kind.clone(), s);
        Ok(())
    }

    pub fn get(&self, kind: &str) -> Option<&Arc<dyn Step>> {
        self.steps.get(kind)
    }

    pub fn kinds(&self) -> impl Iterator<Item = &str> {
        self.steps.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Every step's spec and whether it can run here now (`GET /api/flows/steps`), by group then kind.
    pub fn describe(&self, env: &StepEnv) -> Value {
        let mut steps: Vec<&Arc<dyn Step>> = self.steps.values().collect();
        steps.sort_by(|a, b| {
            (&a.spec().group, &a.spec().kind).cmp(&(&b.spec().group, &b.spec().kind))
        });
        let list: Vec<Value> = steps
            .into_iter()
            .map(|s| {
                let mut v = serde_json::to_value(s.spec()).unwrap_or(Value::Null);
                let (ready, needs) = match s.ready(env) {
                    Readiness::Ready => (true, Value::Null),
                    Readiness::Blocked(n) => (false, Value::String(n)),
                };
                if let Some(o) = v.as_object_mut() {
                    o.insert("lane".into(), Value::String(s.spec().lane()));
                    o.insert("ready".into(), Value::Bool(ready));
                    o.insert("needs".into(), needs);
                }
                v
            })
            .collect();
        json!({"steps": list})
    }
}
