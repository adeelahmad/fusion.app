//! Fusion's AI spend (ADR-065).
//!
//! Every model call (the AI prompt, map, reduce and ask nodes, the judge and agent nodes, the chat, remote training)
//! is written to a ledger, `<home>/spend.db`, with its tokens and its cost in USD from the price table
//! ([`prices`]). Free and local calls are written too (cost 0, `paid` 0): they show in the totals but never count
//! against a budget.
//!
//! Budgets ([`budgets`]) hold per calendar month (all of Fusion, and per workflow), per run and per item (one file in
//! a run). Before a paid call, [`Spend::guard`] adds what it may cost (the prompt's tokens, and the answer at its
//! most) to what is spent and held by calls still running, and refuses it when a budget would be crossed: [`Over`]
//! says which, and whether the call should wait (`on_over: queue`, the default) or fail (`stop`). What a call
//! actually took is written by [`Spend::record`], which also lets go of what its ticket held.
//!
//! Workflows read the state ([`Spend::state`]) through the `budget.*` nodes, and branch on it with `math.expr` and
//! `control.if`, so a flow decides itself whether a call is worth sending.
//!
//! The flow context of a call reaches clients deep in other crates (the chat's) as a task-local ([`scoped`],
//! [`current`]); without one a call counts as the chat's.

pub mod budgets;
pub mod cost;
pub mod prices;

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use chrono::{Datelike, Local, NaiveDate, Timelike};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use budgets::{Budgets, FlowBudget, Limits, OnOver};
pub use cost::{Estimate, Go, Grant, GrantRules, Hold, Kind, Tick, Use};
pub use prices::{EndpointPrice, ModelPrice, Price, Prices, ServicePrice, Target};

/// Where a call is made from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// `flow`, `chat`, `agent`, `training`.
    pub source: String,
    /// The workflow's id ("" outside a workflow).
    pub flow: String,
    pub run: String,
    pub node: String,
    /// The engine's item id.
    pub item: i64,
    /// The resource (file) the item works on: an item's budget is per resource in a run.
    pub resource: i64,
}

impl Scope {
    pub fn chat() -> Scope {
        Scope {
            source: "chat".into(),
            ..Scope::default()
        }
    }

    pub fn flow(flow: &str, run: &str, node: &str, item: i64, resource: i64) -> Scope {
        Scope {
            source: "flow".into(),
            flow: flow.into(),
            run: run.into(),
            node: node.into(),
            item,
            resource,
        }
    }

    pub fn with_source(mut self, source: &str) -> Scope {
        self.source = source.into();
        self
    }
}

tokio::task_local! {
    static SCOPE: Scope;
}

/// Runs `f` with `scope` as the scope of the model calls made in it (on this task).
pub async fn scoped<F: Future>(scope: Scope, f: F) -> F::Output {
    SCOPE.scope(scope, f).await
}

/// The scope [`scoped`] set for this task, if any.
pub fn current() -> Option<Scope> {
    SCOPE.try_with(Scope::clone).ok()
}

/// A paid call that would cross a budget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Over {
    /// `month`, `workflow month`, `run` or `item`.
    pub budget: String,
    pub limit: f64,
    /// Spent, and held by calls still running.
    pub spent: f64,
    /// What this call may cost.
    pub need: f64,
    /// The call waits (true) or fails (false).
    pub queue: bool,
}

impl Over {
    pub fn message(&self) -> String {
        let left = (self.limit - self.spent).max(0.0);
        let which = match self.budget.as_str() {
            "month" => "this month's AI budget".to_string(),
            "workflow month" => "this workflow's budget for the month".to_string(),
            b => format!("the {b}'s AI budget"),
        };
        let then = if self.queue {
            "It waits until there is room: raise the budget in Settings › AI spend, or it goes on next month."
        } else {
            "Raise the budget in Settings › AI spend to let it through."
        };
        format!(
            "This model call may cost about {}, and {which} ({}) has {} left. {then}",
            usd(self.need),
            usd(self.limit),
            usd(left)
        )
    }
}

impl std::fmt::Display for Over {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// `$0.0123` (four places under a dollar, two above).
pub fn usd(v: f64) -> String {
    if v.abs() < 1.0 {
        format!("${v:.4}")
    } else {
        format!("${v:.2}")
    }
}

/// What a guarded call holds of the budgets until it is recorded (dropped: let go).
pub struct Ticket {
    spend: Arc<Spend>,
    id: u64,
    pub price: Price,
    /// What the call may cost at most (held).
    pub usd: f64,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.spend.release(self.id);
    }
}

/// One call as the ledger keeps it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: i64,
    pub at: f64,
    pub scope: Scope,
    pub target: Target,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub usd: f64,
    pub paid: bool,
    pub estimated: bool,
}

/// The budgets' state for a scope, as the `budget.state` node puts it out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// `2026-12`.
    pub month: String,
    /// `2026-12-04`.
    pub today: String,
    pub day_of_month: u32,
    pub days_in_month: u32,
    /// Days after today in the month.
    pub days_left: u32,
    /// How far through the month (0..1).
    pub month_fraction: f64,
    /// 1 Monday .. 7 Sunday.
    pub weekday: u32,
    pub hour: u32,
    pub spent_month: f64,
    pub limit_month: Option<f64>,
    pub remaining_month: Option<f64>,
    pub spent_flow_month: f64,
    pub limit_flow_month: Option<f64>,
    pub remaining_flow_month: Option<f64>,
    pub spent_run: f64,
    pub limit_run: Option<f64>,
    pub remaining_run: Option<f64>,
    pub spent_item: f64,
    pub limit_item: Option<f64>,
    pub remaining_item: Option<f64>,
    /// The least of the remainders (None: no budget holds).
    pub remaining: Option<f64>,
    /// Tokens of every call this month (free ones too).
    pub tokens_month: u64,
    pub on_over: OnOver,
}

struct Held {
    scope: Scope,
    usd: f64,
    /// Set for a use asked through the cost layer (ADR-112): its kind, and the grant it runs on.
    kind: Option<Kind>,
    grant: Option<i64>,
}

/// The ledger, the prices and the budgets of one home.
pub struct Spend {
    home: PathBuf,
    db: Mutex<Connection>,
    held: Mutex<HashMap<u64, Held>>,
    next: AtomicU64,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS calls (
  id INTEGER PRIMARY KEY,
  at REAL NOT NULL,
  month TEXT NOT NULL,
  day TEXT NOT NULL,
  source TEXT NOT NULL,
  flow TEXT NOT NULL DEFAULT '',
  run TEXT NOT NULL DEFAULT '',
  node TEXT NOT NULL DEFAULT '',
  item INTEGER NOT NULL DEFAULT 0,
  resource INTEGER NOT NULL DEFAULT 0,
  endpoint TEXT NOT NULL DEFAULT '',
  provider TEXT NOT NULL DEFAULT '',
  model TEXT NOT NULL DEFAULT '',
  tokens_in INTEGER NOT NULL DEFAULT 0,
  tokens_out INTEGER NOT NULL DEFAULT 0,
  usd REAL NOT NULL DEFAULT 0,
  paid INTEGER NOT NULL DEFAULT 0,
  estimated INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS calls_month ON calls (month, flow);
CREATE INDEX IF NOT EXISTS calls_run ON calls (run, resource);
";

/// The ledger's schema now: 1 (ADR-065's calls), 2 (ADR-112: every call's kind and service, grants, meters).
pub const SCHEMA_VERSION: i64 = 2;

/// Brings a ledger forward to [`SCHEMA_VERSION`] (never back): columns are added only when missing, so a ledger
/// half-way through is finished.
fn migrate(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(SCHEMA)?;
    let have: Vec<String> = {
        let mut stmt = c.prepare("PRAGMA table_info(calls)")?;
        stmt.query_map([], |r| r.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect()
    };
    for (col, ty) in cost::CALL_COLUMNS {
        if !have.iter().any(|h| h == col) {
            c.execute_batch(&format!("ALTER TABLE calls ADD COLUMN {col} {ty}"))?;
        }
    }
    c.execute_batch(cost::SCHEMA_V2)?;
    c.execute_batch("CREATE INDEX IF NOT EXISTS calls_kind ON calls (month, kind, service)")?;
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if v < SCHEMA_VERSION {
        c.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    }
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn days_in(year: i32, month: u32) -> u32 {
    let (y, m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1)
        .and_then(|d| d.pred_opt())
        .map_or(30, |d| d.day())
}

fn remaining(limit: Option<f64>, spent: f64) -> Option<f64> {
    limit.map(|l| (l - spent).max(0.0))
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.new");
    std::fs::write(&tmp, text).map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("can't write {}: {e}", path.display()))
}

impl Spend {
    /// The ledger of a home (`<home>/spend.db`, made when missing).
    pub fn open(home: &Path) -> Result<Arc<Spend>, String> {
        std::fs::create_dir_all(home).map_err(|e| format!("can't make {}: {e}", home.display()))?;
        let path = home.join("spend.db");
        let c =
            Connection::open(&path).map_err(|e| format!("can't open {}: {e}", path.display()))?;
        c.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        migrate(&c).map_err(|e| format!("can't set up {}: {e}", path.display()))?;
        Ok(Arc::new(Spend {
            home: home.to_path_buf(),
            db: Mutex::new(c),
            held: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
        }))
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn prices(&self) -> Prices {
        read_json(&self.home.join("prices.json"))
    }

    pub fn set_prices(&self, p: &Prices) -> Result<(), String> {
        for m in &p.models {
            if !(m.input >= 0.0 && m.output >= 0.0) {
                return Err(format!("the price of {} can't be below 0", m.pattern));
            }
        }
        write_json(&self.home.join("prices.json"), p)
    }

    pub fn budgets(&self) -> Budgets {
        read_json(&self.home.join("budgets.json"))
    }

    pub fn set_budgets(&self, b: &Budgets) -> Result<(), String> {
        if let Some(problem) = b.check().into_iter().next() {
            return Err(problem);
        }
        write_json(&self.home.join("budgets.json"), b)
    }

    pub fn price(&self, t: &Target) -> Price {
        self.prices().price(t)
    }

    fn held_for(&self, f: impl Fn(&Scope) -> bool) -> f64 {
        lock(&self.held)
            .values()
            .filter(|h| f(&h.scope))
            .map(|h| h.usd)
            .sum()
    }

    fn sum(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) -> f64 {
        let c = lock(&self.db);
        c.query_row(sql, args, |r| r.get::<_, Option<f64>>(0))
            .optional()
            .ok()
            .flatten()
            .flatten()
            .unwrap_or(0.0)
    }

    /// The budgets' state for `scope` now; `held` adds what running calls hold.
    pub fn state_at(&self, scope: &Scope, now: chrono::DateTime<Local>, held: bool) -> State {
        let budgets = self.budgets();
        let limits = budgets.limits(&scope.flow, !scope.run.is_empty());
        let month = now.format("%Y-%m").to_string();
        let h = |f: &dyn Fn(&Scope) -> bool| if held { self.held_for(f) } else { 0.0 };
        let spent_month = self.sum(
            "SELECT SUM(usd) FROM calls WHERE month = ?1 AND paid = 1",
            &[&month],
        ) + h(&|_| true);
        let spent_flow_month = if scope.flow.is_empty() {
            0.0
        } else {
            self.sum(
                "SELECT SUM(usd) FROM calls WHERE month = ?1 AND flow = ?2 AND paid = 1",
                &[&month, &scope.flow],
            ) + h(&|s| s.flow == scope.flow)
        };
        let (spent_run, spent_item) = if scope.run.is_empty() {
            (0.0, 0.0)
        } else {
            (
                self.sum(
                    "SELECT SUM(usd) FROM calls WHERE run = ?1 AND paid = 1",
                    &[&scope.run],
                ) + h(&|s| s.run == scope.run),
                self.sum(
                    "SELECT SUM(usd) FROM calls WHERE run = ?1 AND resource = ?2 AND paid = 1",
                    &[&scope.run, &scope.resource],
                ) + h(&|s| s.run == scope.run && s.resource == scope.resource),
            )
        };
        let tokens_month = self.sum(
            "SELECT SUM(tokens_in + tokens_out) FROM calls WHERE month = ?1",
            &[&month],
        ) as u64;
        let dim = days_in(now.year(), now.month());
        let rm = remaining(limits.month, spent_month);
        let rf = remaining(limits.flow_month, spent_flow_month);
        let rr = remaining(limits.run, spent_run);
        let ri = remaining(limits.item, spent_item);
        let least = [rm, rf, rr, ri]
            .into_iter()
            .flatten()
            .fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.min(b))));
        State {
            month,
            today: now.format("%Y-%m-%d").to_string(),
            day_of_month: now.day(),
            days_in_month: dim,
            days_left: dim.saturating_sub(now.day()),
            month_fraction: (f64::from(now.day() - 1) + f64::from(now.hour()) / 24.0)
                / f64::from(dim),
            weekday: now.weekday().number_from_monday(),
            hour: now.hour(),
            spent_month,
            limit_month: limits.month,
            remaining_month: rm,
            spent_flow_month,
            limit_flow_month: limits.flow_month,
            remaining_flow_month: rf,
            spent_run,
            limit_run: limits.run,
            remaining_run: rr,
            spent_item,
            limit_item: limits.item,
            remaining_item: ri,
            remaining: least,
            tokens_month,
            on_over: budgets.on_over,
        }
    }

    /// The budgets' state for `scope` now (calls still running included).
    pub fn state(&self, scope: &Scope) -> State {
        self.state_at(scope, Local::now(), true)
    }

    /// What a call with these tokens would cost (USD) and its price.
    pub fn estimate(&self, t: &Target, tokens_in: u64, tokens_out: u64) -> (f64, Price) {
        let p = self.price(t);
        (p.usd(tokens_in, tokens_out), p)
    }

    /// The first budget a call costing `need` would cross for `scope`, or None.
    pub fn would_cross(&self, scope: &Scope, need: f64) -> Option<Over> {
        if need <= 0.0 {
            return None;
        }
        let s = self.state(scope);
        let queue = s.on_over == OnOver::Queue;
        [
            ("month", s.limit_month, s.spent_month),
            ("workflow month", s.limit_flow_month, s.spent_flow_month),
            ("run", s.limit_run, s.spent_run),
            ("item", s.limit_item, s.spent_item),
        ]
        .into_iter()
        .find_map(|(budget, limit, spent)| {
            let limit = limit?;
            (spent + need > limit + 1e-12).then(|| Over {
                budget: budget.into(),
                limit,
                spent,
                need,
                queue,
            })
        })
    }

    /// Lets a call through when no budget would be crossed by what it may cost (`tokens_in` of prompt, at most
    /// `tokens_out` of answer), holding that until it is recorded; else says which budget.
    pub fn guard(
        self: &Arc<Self>,
        scope: &Scope,
        t: &Target,
        tokens_in: u64,
        tokens_out: u64,
    ) -> Result<Ticket, Over> {
        let (need, price) = self.estimate(t, tokens_in, tokens_out);
        // checking and holding under one lock of `held`'s order: two calls can't both take the last room
        static GUARD: Mutex<()> = Mutex::new(());
        let _one = lock(&GUARD);
        if let Some(over) = self.would_cross(scope, need) {
            return Err(over);
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        if need > 0.0 {
            lock(&self.held).insert(
                id,
                Held {
                    scope: scope.clone(),
                    usd: need,
                    kind: Some(Kind::Model),
                    grant: None,
                },
            );
        }
        Ok(Ticket {
            spend: self.clone(),
            id,
            price,
            usd: need,
        })
    }

    fn release(&self, id: u64) {
        lock(&self.held).remove(&id);
    }

    /// Writes what a call took (and lets go of its ticket's hold).
    pub fn record(
        &self,
        scope: &Scope,
        t: &Target,
        tokens_in: u64,
        tokens_out: u64,
        ticket: Option<Ticket>,
    ) -> Entry {
        let price = ticket
            .as_ref()
            .map(|k| k.price.clone())
            .unwrap_or_else(|| self.price(t));
        drop(ticket);
        let usd = price.usd(tokens_in, tokens_out);
        self.write_row(
            scope,
            t,
            (tokens_in, tokens_out),
            usd,
            price.paid,
            price.estimated,
            None,
        )
    }

    /// Writes a model call whose cost the provider billed (OpenRouter's `usage.cost`): its tokens, and the bill as
    /// its cost, not an estimate.
    pub fn record_billed(
        &self,
        scope: &Scope,
        t: &Target,
        tokens_in: u64,
        tokens_out: u64,
        billed_usd: f64,
        ticket: Option<Ticket>,
    ) -> Entry {
        drop(ticket);
        let usd = if billed_usd.is_finite() {
            billed_usd.max(0.0)
        } else {
            0.0
        };
        self.write_row(
            scope,
            t,
            (tokens_in, tokens_out),
            usd,
            usd > 0.0,
            false,
            None,
        )
    }

    /// Writes a cost the caller knows in USD (remote training, a plugin's reply).
    pub fn record_usd(&self, scope: &Scope, t: &Target, usd: f64) -> Entry {
        let price = Price {
            input: 0.0,
            output: 0.0,
            paid: usd > 0.0,
            from: "reported".into(),
            estimated: false,
        };
        let kind = match scope.source.as_str() {
            "training" => Kind::Training,
            "machines" => Kind::Machine,
            _ => Kind::Plugin,
        };
        let u = Use::new(kind, &t.model).what(&t.model);
        self.write_row(
            scope,
            t,
            (0, 0),
            usd.max(0.0),
            price.paid,
            false,
            Some((&u, 0)),
        )
    }

    #[expect(clippy::too_many_arguments, reason = "one row's columns")]
    fn write_row(
        &self,
        scope: &Scope,
        t: &Target,
        (tin, tout): (u64, u64),
        usd: f64,
        paid: bool,
        estimated: bool,
        cost: Option<(&Use, i64)>,
    ) -> Entry {
        let at = now_secs();
        let now = Local::now();
        let (kind, service, what, quantity, unit, grant) = match cost {
            Some((u, g)) => (
                u.kind.as_str(),
                u.service.as_str(),
                u.what.as_str(),
                u.quantity,
                u.unit.as_str(),
                g,
            ),
            None => ("model", t.model.as_str(), "", 0.0, "", 0),
        };
        let c = lock(&self.db);
        let r = c.execute(
            "INSERT INTO calls (at, month, day, source, flow, run, node, item, resource, endpoint, provider, model, \
             tokens_in, tokens_out, usd, paid, estimated, kind, service, what, quantity, unit, grant_id) VALUES (?1, \
             ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
            params![
                at,
                now.format("%Y-%m").to_string(),
                now.format("%Y-%m-%d").to_string(),
                scope.source,
                scope.flow,
                scope.run,
                scope.node,
                scope.item,
                scope.resource,
                t.endpoint,
                t.provider,
                t.model,
                tin as i64,
                tout as i64,
                usd,
                paid as i64,
                estimated as i64,
                kind,
                service,
                what,
                quantity,
                unit,
                grant,
            ],
        );
        if let Err(e) = &r {
            log::warn!("spend: can't write a call to spend.db: {e}");
        }
        Entry {
            id: c.last_insert_rowid(),
            at,
            scope: scope.clone(),
            target: t.clone(),
            tokens_in: tin,
            tokens_out: tout,
            usd,
            paid,
            estimated,
        }
    }

    fn rows(&self, sql: &str, args: &[&dyn rusqlite::ToSql], cols: &[&str]) -> Vec<Value> {
        let c = lock(&self.db);
        let Ok(mut stmt) = c.prepare(sql) else {
            return Vec::new();
        };
        let mapped = stmt.query_map(args, |r| {
            let mut m = serde_json::Map::new();
            for (i, name) in cols.iter().enumerate() {
                let v: rusqlite::types::Value = r.get(i)?;
                m.insert(
                    (*name).to_string(),
                    match v {
                        rusqlite::types::Value::Null => Value::Null,
                        rusqlite::types::Value::Integer(n) => json!(n),
                        rusqlite::types::Value::Real(f) => json!(f),
                        rusqlite::types::Value::Text(s) => json!(s),
                        rusqlite::types::Value::Blob(_) => Value::Null,
                    },
                );
            }
            Ok(Value::Object(m))
        });
        match mapped {
            Ok(rows) => rows.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// A month's spend (`2026-12`; None: this month): totals, by workflow, by model, by day and by source, with the
    /// budgets and the state of the month.
    pub fn report(&self, month: Option<&str>) -> Value {
        let this = Local::now().format("%Y-%m").to_string();
        let month = month.unwrap_or(&this).to_string();
        let sums = "SUM(usd) AS usd, SUM(CASE WHEN paid = 1 THEN usd ELSE 0 END) AS paid_usd, \
                    SUM(tokens_in) AS tokens_in, SUM(tokens_out) AS tokens_out, COUNT(*) AS calls, \
                    SUM(CASE WHEN paid = 0 THEN 1 ELSE 0 END) AS free_calls, SUM(estimated) AS estimated_calls";
        let cols = [
            "usd",
            "paid_usd",
            "tokens_in",
            "tokens_out",
            "calls",
            "free_calls",
            "estimated_calls",
        ];
        let by = |key: &str| {
            let mut c = vec![key];
            c.extend(cols);
            self.rows(
                &format!(
                    "SELECT {key}, {sums} FROM calls WHERE month = ?1 GROUP BY {key} ORDER BY paid_usd DESC, calls DESC"
                ),
                &[&month],
                &c,
            )
        };
        let total = self
            .rows(
                &format!("SELECT {sums} FROM calls WHERE month = ?1"),
                &[&month],
                &cols,
            )
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        let budgets = self.budgets();
        let mut flows = by("flow");
        for f in &mut flows {
            let id = f["flow"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let limits = budgets.limits(&id, true);
            f["limits"] = json!(limits);
        }
        let mut out = json!({
            "month": month,
            "total": total,
            "flows": flows,
            "models": self.rows(
                &format!("SELECT provider, model, endpoint, {sums} FROM calls WHERE month = ?1 \
                          GROUP BY provider, model, endpoint ORDER BY paid_usd DESC, calls DESC"),
                &[&month],
                &[&["provider", "model", "endpoint"][..], &cols[..]].concat(),
            ),
            "days": by("day"),
            "sources": by("source"),
            "months": self.rows(
                "SELECT month, SUM(CASE WHEN paid = 1 THEN usd ELSE 0 END) AS paid_usd, COUNT(*) AS calls \
                 FROM calls GROUP BY month ORDER BY month DESC LIMIT 24",
                &[],
                &["month", "paid_usd", "calls"],
            ),
            "budgets": budgets,
            "state": self.state(&Scope::chat()),
        });
        if let (Some(o), Value::Object(c)) = (out.as_object_mut(), self.cost_report(&month)) {
            o.extend(c);
        }
        out
    }

    /// One run's spend, by node and by resource, with its last calls.
    pub fn run(&self, run: &str) -> Value {
        let sums = "SUM(CASE WHEN paid = 1 THEN usd ELSE 0 END) AS paid_usd, SUM(tokens_in) AS tokens_in, \
                    SUM(tokens_out) AS tokens_out, COUNT(*) AS calls, SUM(estimated) AS estimated_calls";
        let cols = [
            "paid_usd",
            "tokens_in",
            "tokens_out",
            "calls",
            "estimated_calls",
        ];
        let total = self
            .rows(
                &format!("SELECT {sums} FROM calls WHERE run = ?1"),
                &[&run],
                &cols,
            )
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        let flow: String = lock(&self.db)
            .query_row(
                "SELECT flow FROM calls WHERE run = ?1 LIMIT 1",
                [run],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default();
        json!({
            "run": run,
            "flow": flow,
            "total": total,
            "nodes": self.rows(
                &format!("SELECT node, model, {sums} FROM calls WHERE run = ?1 GROUP BY node, model ORDER BY paid_usd DESC"),
                &[&run],
                &[&["node", "model"][..], &cols[..]].concat(),
            ),
            "resources": self.rows(
                &format!("SELECT resource, {sums} FROM calls WHERE run = ?1 GROUP BY resource ORDER BY paid_usd DESC LIMIT 200"),
                &[&run],
                &[&["resource"][..], &cols[..]].concat(),
            ),
            "limits": self.budgets().limits(&flow, true),
        })
    }

    /// The last calls (newest first), for the activity list.
    pub fn calls(&self, limit: u32) -> Vec<Value> {
        self.rows(
            "SELECT id, at, source, flow, run, node, resource, endpoint, provider, model, tokens_in, tokens_out, usd, \
             paid, estimated, kind, service, what, quantity, unit, grant_id FROM calls ORDER BY id DESC LIMIT ?1",
            &[&limit],
            &[
                "id",
                "at",
                "source",
                "flow",
                "run",
                "node",
                "resource",
                "endpoint",
                "provider",
                "model",
                "tokens_in",
                "tokens_out",
                "usd",
                "paid",
                "estimated",
                "kind",
                "service",
                "what",
                "quantity",
                "unit",
                "grant",
            ],
        )
    }
}

// ------------------------------------------------------------------------------------------------ this process's

static SPEND: RwLock<Option<Arc<Spend>>> = RwLock::new(None);

/// Opens `home`'s ledger as this process's (the app does it at start).
pub fn install(home: &Path) -> Result<Arc<Spend>, String> {
    if let Some(s) = get()
        && s.home == home
    {
        return Ok(s);
    }
    let s = Spend::open(home)?;
    *SPEND.write().unwrap_or_else(PoisonError::into_inner) = Some(s.clone());
    Ok(s)
}

/// This process's ledger (None: not installed; calls go unrecorded and unguarded).
pub fn get() -> Option<Arc<Spend>> {
    SPEND.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Guards a call with this process's ledger (no ledger: let through, no ticket).
pub fn guard(
    scope: &Scope,
    t: &Target,
    tokens_in: u64,
    tokens_out: u64,
) -> Result<Option<Ticket>, Over> {
    match get() {
        Some(s) => s.guard(scope, t, tokens_in, tokens_out).map(Some),
        None => Ok(None),
    }
}

/// Records a call with this process's ledger (no ledger: nothing).
pub fn record(scope: &Scope, t: &Target, tokens_in: u64, tokens_out: u64, ticket: Option<Ticket>) {
    if let Some(s) = get() {
        s.record(scope, t, tokens_in, tokens_out, ticket);
    }
}

/// Records a billed model call with this process's ledger (no ledger: nothing).
pub fn record_billed(
    scope: &Scope,
    t: &Target,
    tokens_in: u64,
    tokens_out: u64,
    billed_usd: f64,
    ticket: Option<Ticket>,
) {
    if let Some(s) = get() {
        s.record_billed(scope, t, tokens_in, tokens_out, billed_usd, ticket);
    }
}

/// About how many tokens a text is (3.5 characters a token, as fusion-reads' estimate).
pub fn estimate_tokens(chars: usize) -> u64 {
    (chars as f64 / 3.5).ceil() as u64
}

#[cfg(test)]
mod tests;

/// Closes this process's ledger (tests): calls go unrecorded and unguarded again.
pub fn uninstall() {
    *SPEND.write().unwrap_or_else(PoisonError::into_inner) = None;
}
