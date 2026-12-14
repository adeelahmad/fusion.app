//! Budgets (`<home>/budgets.json`): USD a calendar month may spend on paid model calls (all of Fusion, and per
//! workflow), and a run or an item (one file in a run) may spend, by default and per workflow. No budget is set by
//! default: nothing is held back until the user sets one.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What happens to a paid call that would go over a budget.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnOver {
    /// The call waits (a flow's item is blocked on `budget` and tried again when there is room: a budget raised,
    /// or a new month).
    #[default]
    Queue,
    /// The call fails at once.
    Stop,
}

/// A workflow's own budgets (each left out: the global default, or none).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowBudget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_usd: Option<f64>,
}

/// `<home>/budgets.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Budgets {
    /// All paid calls in a calendar month (the chat's too).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month_usd: Option<f64>,
    /// A workflow run, unless its workflow says otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_usd: Option<f64>,
    /// One item (a file) in a run, unless its workflow says otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_usd: Option<f64>,
    #[serde(default)]
    pub on_over: OnOver,
    /// By workflow id.
    #[serde(default)]
    pub flows: BTreeMap<String, FlowBudget>,
    /// A calendar month's cap per kind of external usage (ADR-112): `machine`, `training`, `aws`, `http`, …
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, f64>,
    /// When the owner's OK is asked for before a use (ADR-112).
    #[serde(default)]
    pub grants: crate::cost::GrantRules,
}

/// The limits that hold for a call in a workflow (or the chat: `flow` empty).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub month: Option<f64>,
    pub flow_month: Option<f64>,
    pub run: Option<f64>,
    pub item: Option<f64>,
}

impl Budgets {
    /// The limits for a call in workflow `flow` ("" for none), in a run or not (the chat, the app's own AI work).
    pub fn limits(&self, flow: &str, in_run: bool) -> Limits {
        let own = (!flow.is_empty())
            .then(|| self.flows.get(flow))
            .flatten()
            .cloned()
            .unwrap_or_default();
        let in_flow = in_run;
        Limits {
            month: self.month_usd,
            flow_month: own.month_usd,
            run: if in_flow {
                own.run_usd.or(self.run_usd)
            } else {
                None
            },
            item: if in_flow {
                own.item_usd.or(self.item_usd)
            } else {
                None
            },
        }
    }

    /// Problems with these budgets (none below 0).
    pub fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut look = |what: &str, v: Option<f64>| {
            if let Some(v) = v
                && !(v.is_finite() && v >= 0.0)
            {
                out.push(format!("{what} can't be below 0"));
            }
        };
        look("month_usd", self.month_usd);
        look("run_usd", self.run_usd);
        look("item_usd", self.item_usd);
        for (k, v) in &self.kinds {
            look(&format!("kinds.{k}"), Some(*v));
        }
        look("grants.above_usd", self.grants.above_usd);
        for (id, f) in &self.flows {
            look(&format!("flows.{id}.month_usd"), f.month_usd);
            look(&format!("flows.{id}.run_usd"), f.run_usd);
            look(&format!("flows.{id}.item_usd"), f.item_usd);
        }
        for k in self.kinds.keys() {
            if crate::cost::Kind::parse(k).is_none() {
                out.push(format!(
                    "kinds.{k}: there's no such kind (model, http, aws, machine, training, plugin, storage)"
                ));
            }
        }
        if !(self.grants.hours.is_finite() && self.grants.hours > 0.0) {
            out.push("grants.hours must be more than 0".into());
        }
        out
    }
}
