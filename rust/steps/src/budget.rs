//! AI budgets as nodes (ADR-065): Lego blocks a workflow uses to decide whether a model call is worth sending.
//!
//! - `budget.state`: what is spent and what is left this month (all of Fusion and this workflow), in this run and for
//!   this item, with today's date (day of the month, days left, weekday, hour);
//! - `budget.estimate`: what a call with this text would cost on a model (USD, tokens, paid or free) and whether it
//!   fits every budget;
//! - `budget.check`: passes its value on `ok` when a cost (given, or estimated from a text) fits the budgets, else on
//!   `over`;
//! - `math.expr`: sums, comparisons and conditions over its inputs (`remaining_month - usd > 0.5 && days_left > 3`),
//!   its value passed on `then` or `else` when the result is true or false.
//!
//! The budgets themselves, the price table and the ledger are `fusion_spend`'s; every model call the LLM nodes make
//! is guarded and written down by fusion-reads' client (and the chat's), whatever the flow does with these nodes. The
//! nodes only let a flow look before it leaps: send a cheap model first, skip what isn't worth it, wait for next
//! month.
//!
//! Routes: `GET /api/spend` (a month's report), `GET /api/spend/calls`, `GET /api/spend/runs/{run}`, `GET|PUT
//! /api/spend/budgets`, `GET|PUT /api/spend/prices`, `POST /api/spend/estimate`; the cost layer (ADR-112): `GET
//! /api/spend/grants`, `POST /api/spend/grants/{id}` (the owner's yes or no), `POST /api/spend/cost` (what a use of
//! any external service would cost, and whether it would go, wait for a budget or ask first), `GET
//! /api/spend/meters` (machines and other things running by the hour now).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, StepError};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use fusion_spend::{Budgets, Prices, Scope, Spend, State, Target};
use serde_json::{Map, Value, json};

use crate::app_of;
use crate::llm::{choose, model_params, py_failure};

/// The budget steps and the maths step.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(StateStep::new()),
        Arc::new(Estimate::new()),
        Arc::new(Check::new()),
        Arc::new(Expr::new()),
    ]
}

// ------------------------------------------------------------------------------------------------ scope

/// Workflow ids by run (a run's flow never changes).
static FLOWS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// The workflow a run is of ("" when the runner can't say).
pub fn flow_of(run: &str) -> String {
    if let Some(f) = FLOWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|m| m.get(run))
    {
        return f.clone();
    }
    let Some(flow) = fusion_flow::runner()
        .and_then(|r| r.run_info(&fusion_flow::RunId(run.to_string())).ok())
        .map(|i| i.flow)
    else {
        return String::new();
    };
    let mut g = FLOWS.lock().unwrap_or_else(PoisonError::into_inner);
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() > 10_000 {
        m.clear();
    }
    m.insert(run.to_string(), flow.clone());
    flow
}

/// The AI spend scope of a step's item: its workflow, run, node, item and resource.
pub fn scope_of(ctx: &StepCtx<'_>) -> Scope {
    Scope::flow(
        &flow_of(ctx.run.as_str()),
        ctx.run.as_str(),
        ctx.node,
        ctx.item,
        ctx.resource.id,
    )
}

fn spend() -> std::result::Result<Arc<Spend>, StepError> {
    fusion_spend::get().ok_or_else(|| {
        StepError::permanent("the AI spend ledger isn't open in this process").with_kind("spend")
    })
}

fn state_json(s: &State) -> Value {
    serde_json::to_value(s).unwrap_or(Value::Null)
}

// ------------------------------------------------------------------------------------------------ estimate

/// Characters of a value as a prompt: a text's own, else its JSON's.
pub fn chars_of(v: &Value) -> usize {
    match v {
        Value::Null => 0,
        Value::String(s) => s.chars().count(),
        other => other.to_string().chars().count(),
    }
}

/// What a node's params call (the same choice as the LLM nodes'), without needing its key.
fn target_of(ctx: &StepCtx<'_>) -> std::result::Result<(Target, i64), StepError> {
    let app = app_of(ctx.env)
        .ok_or_else(|| StepError::permanent("the budget nodes run in the app").with_kind("host"))?;
    let cfg = app.api.cfg().map_err(|e| py_failure(&e))?;
    let home = fusion_reads::api::home(&app.api);
    let c = choose(&cfg, &home, ctx.params)?;
    Ok((
        Target::new(&c.endpoint, &c.provider, &c.base_url, &c.model),
        c.max_tokens,
    ))
}

/// What a call would cost for this item, and whether it fits: `{usd, tokens_in, tokens_out, paid, price, fits,
/// over, remaining_after}`.
fn estimate(ctx: &StepCtx<'_>, inputs: &Inputs) -> std::result::Result<Value, StepError> {
    let (target, max_tokens) = target_of(ctx)?;
    let tokens_in = match ctx.params.get("tokens_in").and_then(Value::as_u64) {
        Some(n) => n,
        None => fusion_spend::estimate_tokens(
            inputs.get("text").map_or(0, chars_of)
                + ctx
                    .params
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map_or(0, |p| p.chars().count()),
        ),
    };
    let tokens_out = ctx
        .params
        .get("answer_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(max_tokens.max(0) as u64);
    let s = spend()?;
    let (usd, price) = s.estimate(&target, tokens_in, tokens_out);
    let scope = scope_of(ctx);
    let over = s.would_cross(&scope, usd);
    let state = s.state(&scope);
    Ok(json!({
        "usd": usd,
        "tokens_in": tokens_in,
        "tokens_out": tokens_out,
        "paid": price.paid,
        "price": price,
        "model": target.model,
        "endpoint": target.endpoint,
        "fits": over.is_none(),
        "over": over.as_ref().map(|o| o.budget.clone()),
        "reason": over.as_ref().map(fusion_spend::Over::message),
        "remaining_after": state.remaining.map(|r| (r - usd).max(0.0)),
    }))
}

fn estimate_params(extra: Value) -> Value {
    let mut props = extra.as_object().cloned().unwrap_or_default();
    props.insert(
        "prompt".into(),
        json!({"type": "string", "default": "", "title": "Prompt",
               "description": "Words the call adds to its input (counted with it)."}),
    );
    props.insert(
        "answer_tokens".into(),
        json!({"type": "integer", "minimum": 0, "title": "Answer tokens",
               "description": "The answer's tokens to count (left out: the model's most, ai_max_tokens)."}),
    );
    props.insert(
        "tokens_in".into(),
        json!({"type": "integer", "minimum": 0, "title": "Prompt tokens",
               "description": "The prompt's tokens, when known (left out: guessed from the text, 3.5 characters a token)."}),
    );
    for (k, v) in model_params() {
        if k != "temperature" && k != "max_tokens" {
            props.insert(k, v);
        }
    }
    json!({"type": "object", "properties": props})
}

fn text_input() -> Port {
    Port::new("text", PortType::Any)
        .optional()
        .doc("what would be sent: a text, a transcript, messages (counted as JSON)")
}

// ------------------------------------------------------------------------------------------------ budget.state

/// `budget.state`: spent and left, and today's date.
pub struct StateStep {
    spec: StepSpec,
}

impl StateStep {
    fn new() -> StateStep {
        let num = |name: &str, doc: &str| Port::new(name, PortType::Json).doc(doc);
        StateStep {
            spec: StepSpec::new("budget.state", 1, Class::Cpu)
                .title("AI budget")
                .doc(
                    "What paid model calls have spent (USD) this month in all of Fusion and in this workflow, in \
                     this run and for this item, what each budget has left, and today's date. Free and local models \
                     never count. Feed it to Maths or If to decide whether a call is worth sending.",
                )
                .group("budget")
                .role(Role::Query)
                .input(Port::new("value", PortType::Any).optional().doc("passed on as it is"))
                .output(Port::new("state", PortType::Json).doc(
                    "everything: month, today, day_of_month, days_in_month, days_left, month_fraction, weekday \
                     (1 Monday), hour, spent_/limit_/remaining_ month, flow_month, run, item, remaining (the least), \
                     tokens_month",
                ))
                .output(num("remaining", "USD left under the tightest budget (null: no budget set)"))
                .output(num("spent_month", "USD all paid calls spent this month"))
                .output(num("spent_flow_month", "USD this workflow spent this month"))
                .output(num("spent_run", "USD this run spent"))
                .output(num("spent_item", "USD spent on this item in this run"))
                .output(num("days_left", "days after today in the month"))
                .output(Port::new("today", PortType::Json).doc("YYYY-MM-DD"))
                .output(Port::new("value", PortType::Any).doc("the value given"))
                .params(json!({"type": "object", "properties": {}}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for StateStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let s = spend()?.state(&scope_of(&ctx));
        Ok(StepOutputs::default()
            .value("state", state_json(&s))
            .value("remaining", json!(s.remaining))
            .value("spent_month", json!(s.spent_month))
            .value("spent_flow_month", json!(s.spent_flow_month))
            .value("spent_run", json!(s.spent_run))
            .value("spent_item", json!(s.spent_item))
            .value("days_left", json!(s.days_left))
            .value("today", json!(s.today))
            .value("value", inputs.get("value").cloned().unwrap_or(Value::Null)))
    }
}

// ------------------------------------------------------------------------------------------------ budget.estimate

/// `budget.estimate`: what a call would cost.
pub struct Estimate {
    spec: StepSpec,
}

impl Estimate {
    fn new() -> Estimate {
        Estimate {
            spec: StepSpec::new("budget.estimate", 1, Class::Cpu)
                .title("Estimate AI cost")
                .doc(
                    "What a model call with this text would cost (USD, from the price table in Settings › AI \
                     spend), its tokens, whether the model is paid, and whether it fits every budget. Pick the model \
                     as an AI prompt node does.",
                )
                .group("budget")
                .role(Role::Query)
                .input(text_input())
                .output(Port::new("usd", PortType::Json).doc("estimated USD (0 when free)"))
                .output(Port::new("fits", PortType::Json).doc("true when no budget would be crossed"))
                .output(Port::new("paid", PortType::Json).doc("false for free and local models"))
                .output(Port::new("estimate", PortType::Json).doc(
                    "usd, tokens_in, tokens_out, paid, price, model, endpoint, fits, over (the budget), reason, \
                     remaining_after",
                ))
                .params(estimate_params(json!({})))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Estimate {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let e = estimate(&ctx, &inputs)?;
        Ok(StepOutputs::default()
            .value("usd", e["usd"].clone())
            .value("fits", e["fits"].clone())
            .value("paid", e["paid"].clone())
            .value("estimate", e))
    }
}

// ------------------------------------------------------------------------------------------------ budget.check

/// `budget.check`: on `ok` when the cost fits, else on `over`.
pub struct Check {
    spec: StepSpec,
}

impl Check {
    fn new() -> Check {
        Check {
            spec: StepSpec::new("budget.check", 1, Class::Cpu)
                .title("Within AI budget?")
                .doc(
                    "Passes its value on `ok` when a cost fits every budget (this month's, the workflow's, the \
                     run's, the item's), else on `over`. The cost is the `usd` input (from Estimate AI cost or your \
                     own maths), else `max_usd`, else estimated from `text` on the model the params pick. With \
                     `keep`, it also says no when less than that would be left after.",
                )
                .group("budget")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any).optional().doc("what is passed on"))
                .input(Port::new("usd", PortType::Json).optional().doc("the cost to check"))
                .input(text_input())
                .output(Port::new("ok", PortType::Any).doc("the value, when it fits"))
                .output(Port::new("over", PortType::Any).doc("the value, when it doesn't"))
                .output(Port::new("reason", PortType::Json).doc("why not (null when it fits)"))
                .params(estimate_params(json!({
                    "max_usd": {"type": "number", "minimum": 0, "title": "Cost",
                                "description": "The cost to check when no `usd` comes in."},
                    "keep": {"type": "number", "minimum": 0, "default": 0, "title": "Keep",
                             "description": "USD that must still be left under every budget after the call."}
                })))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Check {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let given = inputs
            .get("usd")
            .and_then(Value::as_f64)
            .or_else(|| ctx.params.get("max_usd").and_then(Value::as_f64));
        let usd = match given {
            Some(u) => u.max(0.0),
            None => estimate(&ctx, &inputs)?["usd"].as_f64().unwrap_or(0.0),
        };
        let keep = ctx
            .params
            .get("keep")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0);
        let s = spend()?;
        let scope = scope_of(&ctx);
        let reason = s.would_cross(&scope, usd + keep).map(|o| o.message());
        let v = match inputs.get("value") {
            Some(v) if !v.is_null() => v.clone(),
            _ => Value::Bool(true),
        };
        let (ok, over) = if reason.is_none() {
            (v, Value::Null)
        } else {
            (Value::Null, v)
        };
        Ok(StepOutputs::default()
            .value("ok", ok)
            .value("over", over)
            .value("reason", json!(reason)))
    }
}

// ------------------------------------------------------------------------------------------------ math.expr

/// The inputs `math.expr` has.
pub const EXPR_INPUTS: [&str; 4] = ["a", "b", "c", "d"];

/// `math.expr`: an expression over the inputs.
pub struct Expr {
    spec: StepSpec,
}

impl Expr {
    fn new() -> Expr {
        let mut spec = StepSpec::new("math.expr", 1, Class::Cpu)
            .title("Maths")
            .doc(
                "Works out an expression over its inputs: + - * / % ^, comparisons (< <= == != >= >), && || !, \
                 min(), max(), floor(), round(), if(cond, a, b), text in quotes. The inputs are `a` to `d`; a \
                 number, true/false or text is the variable itself, and an object (Estimate AI cost's `estimate`, AI \
                 budget's `state`) gives each of its fields by name too (`usd`, `remaining_month`, `days_left`). \
                 Today's date is there as `year`, `month_num`, `day_of_month`, `weekday` (1 Monday) and `hour`. A \
                 budget not set is infinite. When the result is true or false the value goes on `then` or `else`.",
            )
            .group("control")
            .role(Role::Control)
            .input(Port::new("value", PortType::Any).optional().doc("passed on `then` or `else`"));
        for name in EXPR_INPUTS {
            spec = spec.input(Port::new(name, PortType::Any).optional());
        }
        Expr {
            spec: spec
                .output(Port::new("result", PortType::Json).doc("the expression's value"))
                .output(Port::new("then", PortType::Any).doc("the value, when the result is true"))
                .output(Port::new("else", PortType::Any).doc("the value, when the result is false"))
                .params(json!({"type": "object", "properties": {
                    "expr": {"type": "string", "title": "Expression",
                             "description": "For example, `remaining_month - usd > 0.5 && days_left > 3`, `a * 1.2`"}},
                    "required": ["expr"]}))
                .memo(false),
        }
    }
}

/// A JSON value as an expression's value (None: it has no such form: lists, objects; null is infinite).
fn expr_value(v: &Value) -> Option<evalexpr::Value> {
    match v {
        Value::Null => Some(evalexpr::Value::Float(f64::INFINITY)),
        Value::Bool(b) => Some(evalexpr::Value::Boolean(*b)),
        Value::Number(n) => Some(match n.as_i64() {
            Some(i) => evalexpr::Value::Int(i),
            None => evalexpr::Value::Float(n.as_f64().unwrap_or(0.0)),
        }),
        Value::String(s) => Some(evalexpr::Value::String(s.clone())),
        _ => None,
    }
}

fn json_of(v: &evalexpr::Value) -> Value {
    match v {
        evalexpr::Value::String(s) => json!(s),
        evalexpr::Value::Float(f) if f.is_finite() => json!(f),
        evalexpr::Value::Float(_) | evalexpr::Value::Empty => Value::Null,
        evalexpr::Value::Int(i) => json!(i),
        evalexpr::Value::Boolean(b) => json!(b),
        evalexpr::Value::Tuple(t) => Value::Array(t.iter().map(json_of).collect()),
    }
}

/// Works out `expr` with the inputs (and today's date) as its variables.
pub fn evaluate(
    expr: &str,
    inputs: &Map<String, Value>,
    now: chrono::DateTime<chrono::Local>,
) -> std::result::Result<Value, String> {
    use chrono::{Datelike, Timelike};
    use evalexpr::ContextWithMutableVariables;
    let mut c = evalexpr::HashMapContext::new();
    let mut set = |k: &str, v: evalexpr::Value| {
        // a name that isn't an identifier is left out
        let _ = c.set_value(k.to_string(), v);
    };
    set("year", evalexpr::Value::Int(i64::from(now.year())));
    set("month_num", evalexpr::Value::Int(i64::from(now.month())));
    set("day_of_month", evalexpr::Value::Int(i64::from(now.day())));
    set(
        "weekday",
        evalexpr::Value::Int(i64::from(now.weekday().number_from_monday())),
    );
    set("hour", evalexpr::Value::Int(i64::from(now.hour())));
    for name in EXPR_INPUTS {
        let Some(v) = inputs.get(name) else { continue };
        if let Value::Object(m) = v {
            for (k, field) in m {
                if let Some(x) = expr_value(field) {
                    set(k, x.clone());
                    set(&format!("{name}_{k}"), x);
                }
            }
        }
        if let Some(x) = expr_value(v) {
            set(name, x);
        }
    }
    evalexpr::eval_with_context(expr, &c)
        .map(|v| json_of(&v))
        .map_err(|e| format!("the expression `{expr}` can't be worked out: {e}"))
}

#[async_trait::async_trait]
impl Step for Expr {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let expr = ctx
            .params
            .get("expr")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if expr.is_empty() {
            return Err(StepError::permanent("Maths needs an expression").with_kind("params"));
        }
        let given: Map<String, Value> =
            inputs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let result = evaluate(expr, &given, chrono::Local::now())
            .map_err(|e| StepError::permanent(e).with_kind("expression"))?;
        let v = match inputs.get("value") {
            Some(v) if !v.is_null() => v.clone(),
            _ => Value::Bool(true),
        };
        let (then, other) = match result {
            Value::Bool(true) => (v, Value::Null),
            Value::Bool(false) => (Value::Null, v),
            _ => (Value::Null, Value::Null),
        };
        Ok(StepOutputs::default()
            .value("result", result)
            .value("then", then)
            .value("else", other))
    }
}

// ------------------------------------------------------------------------------------------------ /api/spend

pub const ROUTES: [&str; 12] = [
    "GET /api/spend",
    "GET /api/spend/calls",
    "GET /api/spend/runs/{run}",
    "GET /api/spend/budgets",
    "PUT /api/spend/budgets",
    "GET /api/spend/prices",
    "PUT /api/spend/prices",
    "POST /api/spend/estimate",
    "GET /api/spend/grants",
    "POST /api/spend/grants/{id}",
    "POST /api/spend/cost",
    "GET /api/spend/meters",
];

/// A use the cost layer held back (ADR-112), as a step's error: a flow item waits on `budget` or `grant` (and is
/// woken when a budget is raised or the owner answers), or fails when the owner said no or `on_over` is `stop`.
pub fn held(h: &fusion_spend::Hold) -> StepError {
    let m = h.message();
    if h.waits() {
        StepError::blocked(h.needs(), m).with_kind(h.needs())
    } else {
        StepError::permanent(m).with_kind(h.needs())
    }
}

/// Wakes the flow items waiting on a budget or a grant.
pub fn wake(needs: &str) {
    if let Some(r) = fusion_flow::runner() {
        r.hook(fusion_flow::HookEvent::Capability {
            needs: Some(needs.into()),
        });
    }
}

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn ok(v: Value) -> Result<Reply> {
    Ok(Reply::ok(py_of_json(&v)))
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn body(req: &Request) -> Result<Value> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body).map_err(|e| value_error(format!("the body isn't JSON: {e}")))
}

fn prices_json(s: &Spend) -> Value {
    json!({
        "prices": s.prices(),
        "defaults": fusion_spend::prices::DEFAULTS.iter()
            .map(|(m, i, o)| json!({"match": m, "input": i, "output": o}))
            .collect::<Vec<_>>(),
        "defaults_as_of": fusion_spend::prices::DEFAULTS_AS_OF,
    })
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    let s = fusion_spend::install(&home).map_err(|e| PyError::new("RuntimeError", e))?;
    match route {
        "GET /api/spend" => ok(s.report(req.q("month"))),
        "GET /api/spend/calls" => {
            ok(json!({"calls": s.calls(req.int_query("limit", 100)?.clamp(1, 1000) as u32)}))
        }
        "GET /api/spend/runs/{run}" => ok(s.run(req.param("run"))),
        "GET /api/spend/budgets" => ok(json!({"budgets": s.budgets()})),
        "PUT /api/spend/budgets" => {
            let b: Budgets = serde_json::from_value(body(req)?)
                .map_err(|e| value_error(format!("these aren't budgets: {e}")))?;
            s.set_budgets(&b).map_err(value_error)?;
            // items waiting on a budget (or a grant, whose rules may have changed) look again now, not in ten minutes
            wake("budget");
            wake("grant");
            ok(json!({"budgets": s.budgets()}))
        }
        "GET /api/spend/prices" => ok(prices_json(&s)),
        "PUT /api/spend/prices" => {
            let p: Prices = serde_json::from_value(body(req)?)
                .map_err(|e| value_error(format!("these aren't prices: {e}")))?;
            s.set_prices(&p).map_err(value_error)?;
            ok(prices_json(&s))
        }
        "POST /api/spend/estimate" => {
            let b = body(req)?;
            let cfg = api.cfg()?;
            let c = choose(&cfg, &home, &b).map_err(|e| value_error(e.message.clone()))?;
            let t = Target::new(&c.endpoint, &c.provider, &c.base_url, &c.model);
            let tin = b
                .get("tokens_in")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| {
                    fusion_spend::estimate_tokens(b.get("text").map_or(0, chars_of))
                });
            let tout = b
                .get("answer_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(c.max_tokens.max(0) as u64);
            let (usd, price) = s.estimate(&t, tin, tout);
            let scope = Scope::flow(
                b.get("flow").and_then(Value::as_str).unwrap_or(""),
                "",
                "",
                0,
                0,
            );
            let over = s.would_cross(&scope, usd);
            ok(
                json!({"usd": usd, "tokens_in": tin, "tokens_out": tout, "price": price, "target": t,
                      "fits": over.is_none(), "reason": over.map(|o| o.message())}),
            )
        }
        "GET /api/spend/grants" => {
            let state = req.q("state").filter(|v| !v.is_empty() && *v != "all");
            let limit = req.int_query("limit", 100)?.clamp(1, 1000) as u32;
            ok(json!({"grants": s.grants(state, limit), "rules": s.grant_rules()}))
        }
        "POST /api/spend/grants/{id}" => {
            let id: i64 = req
                .param("id")
                .parse()
                .map_err(|_| value_error("a grant's id is a number"))?;
            let b = body(req)?;
            let yes = match b.get("answer").and_then(Value::as_str) {
                Some("yes") => true,
                Some("no") => false,
                _ => return Err(value_error("say \"answer\": \"yes\" or \"no\"")),
            };
            let g = s
                .decide(
                    id,
                    yes,
                    b.get("cap_usd").and_then(Value::as_f64),
                    b.get("hours").and_then(Value::as_f64),
                    b.get("by").and_then(Value::as_str).unwrap_or("owner"),
                    b.get("note").and_then(Value::as_str).unwrap_or(""),
                )
                .map_err(value_error)?;
            wake("grant");
            ok(json!({"grant": g}))
        }
        "POST /api/spend/cost" => {
            let b = body(req)?;
            let u: fusion_spend::Use = serde_json::from_value(b.clone()).map_err(|e| {
                value_error(format!(
                    "this isn't a use (kind, service, quantity, unit): {e}"
                ))
            })?;
            let est = s.estimate_cost(&u);
            let scope = Scope::flow(
                b.get("flow").and_then(Value::as_str).unwrap_or(""),
                "",
                "",
                0,
                0,
            );
            let over = s.would_cross(&scope, est.usd);
            let rules = s.grant_rules();
            let asks = u.kind != fusion_spend::Kind::Model
                && est.usd > 0.0
                && (rules.always.contains(&u.kind) || rules.above_usd.is_some_and(|a| est.usd > a));
            ok(
                json!({"estimate": est, "fits": over.is_none(), "reason": over.map(|o| o.message()),
                      "asks_first": asks}),
            )
        }
        "GET /api/spend/meters" => ok(json!({"meters": s.meters()})),
        _ => Err(value_error("no such route")),
    }
}
