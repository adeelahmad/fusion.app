//! The steps a runner knows, by kind: the built-in ones (fusion-steps) and the plugins' nodes. The plugins' can
//! change while it runs ([`Catalog::replace`]): a run already going keeps the steps it was planned with.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use serde_json::{Value, json};

use crate::error::Problem;
use crate::step::{Readiness, Step, StepEnv};

type Steps = BTreeMap<String, Arc<dyn Step>>;

#[derive(Default)]
pub struct Catalog {
    steps: RwLock<Steps>,
}

impl Clone for Catalog {
    fn clone(&self) -> Catalog {
        Catalog {
            steps: RwLock::new(self.read().clone()),
        }
    }
}

impl Catalog {
    pub fn new() -> Catalog {
        Catalog::default()
    }

    fn read(&self) -> RwLockReadGuard<'_, Steps> {
        self.steps.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a step (a later one of the same kind takes its place); refused when its spec is wrong.
    pub fn register(&mut self, s: Arc<dyn Step>) -> Result<(), Vec<Problem>> {
        let problems = s.spec().check();
        if !problems.is_empty() {
            return Err(problems);
        }
        self.steps
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(s.spec().kind.clone(), s);
        Ok(())
    }

    /// The steps whose kind starts with `prefix` (`plugin.`) taken out, and `steps` put in their place, all at
    /// once. Answers the ones that weren't taken, and why (a kind outside `prefix` never is).
    pub fn replace(&self, prefix: &str, steps: Vec<Arc<dyn Step>>) -> Vec<(String, Vec<Problem>)> {
        let mut refused = Vec::new();
        let mut taken = Steps::new();
        for s in steps {
            let kind = s.spec().kind.clone();
            let mut problems = s.spec().check();
            if !kind.starts_with(prefix) {
                problems.push(Problem::new(
                    "kind",
                    "kind",
                    format!("`{kind}` doesn't start with `{prefix}`"),
                ));
            }
            if problems.is_empty() {
                taken.insert(kind, s);
            } else {
                refused.push((kind, problems));
            }
        }
        let mut now = self.steps.write().unwrap_or_else(PoisonError::into_inner);
        now.retain(|k, _| !k.starts_with(prefix));
        now.append(&mut taken);
        refused
    }

    pub fn get(&self, kind: &str) -> Option<Arc<dyn Step>> {
        self.read().get(kind).cloned()
    }

    pub fn kinds(&self) -> Vec<String> {
        self.read().keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    /// Every step's spec and whether it can run here now (`GET /api/flows/steps`), by group then kind.
    pub fn describe(&self, env: &StepEnv) -> Value {
        let mut steps: Vec<Arc<dyn Step>> = self.read().values().cloned().collect();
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
