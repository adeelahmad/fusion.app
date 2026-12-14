//! The cost layer (ADR-112): every external usage that can cost money, not only model calls, goes through the same
//! four steps, Lense-style:
//!
//! 1. **Estimate** before it runs ([`Spend::estimate_cost`]): from the caller's own price (a machine's hourly quote,
//!    a provider's price for a job) or from the price table (`services` in `<home>/prices.json`, then
//!    [`SERVICE_DEFAULTS`](crate::prices::SERVICE_DEFAULTS)).
//! 2. **Ask** ([`Spend::ask`]): the budgets must hold (the month, the workflow's month, the run, the item, and the
//!    kind's own month), and above a threshold, or for kinds that always ask (rented machines, remote training), the
//!    owner's grant: a [`Grant`] waits in the ledger until they say yes or no (Settings › Costs, the header's
//!    badge, `POST /api/spend/grants/{id}`). A yes covers that service up to its cap for a day by default; the
//!    same ask again goes through on it without asking twice.
//! 3. **Record** what it actually cost ([`Spend::record_cost`]): the provider's bill when there is one, else the
//!    estimate (marked so). Things that run by the hour are **metered** ([`Spend::meter_start`],
//!    [`Spend::meter_tick`], [`Spend::meter_stop`]): each tick writes what ran since the last, and says stop when
//!    the grant's cap or a budget is reached, so the caller lets the machine go.
//! 4. **Show** it: every row has its kind and service, so the Costs page and `GET /api/spend` split the month by
//!    kind, service, workflow and day, list the grants waiting and the meters running.
//!
//! Kinds ([`Kind`]): `model` (ADR-065's calls, which keep their own token guard and never ask for a grant), `http`
//! (a plugin's calls out through `fusion.http` to a priced host), `aws` (AWS operations: S3, Lambda, queues,
//! Bedrock), `machine` (rented machines, spot or on demand, GPU clouds), `training` (remote fine-tuning), `plugin`
//! (a cost a plugin reports), `storage` (offloaded copies).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use chrono::Local;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::prices::{Prices, SERVICE_DEFAULTS, glob};
use crate::{Held, Over, Scope, Spend, Ticket, lock, now_secs, usd};

/// What kind of external usage a cost is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A model call (ADR-065).
    #[default]
    Model,
    /// A plugin's call out to a priced host.
    Http,
    /// An AWS operation.
    Aws,
    /// A rented machine (pools, spot instances, GPU clouds).
    Machine,
    /// Remote fine-tuning or training.
    Training,
    /// A cost a plugin reports itself.
    Plugin,
    /// Storage and transfer (offloaded copies).
    Storage,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Model => "model",
            Kind::Http => "http",
            Kind::Aws => "aws",
            Kind::Machine => "machine",
            Kind::Training => "training",
            Kind::Plugin => "plugin",
            Kind::Storage => "storage",
        }
    }

    /// In words, for messages: "a rented machine".
    pub fn words(self) -> &'static str {
        match self {
            Kind::Model => "a model call",
            Kind::Http => "a plugin's call out",
            Kind::Aws => "an AWS operation",
            Kind::Machine => "a rented machine",
            Kind::Training => "a training run",
            Kind::Plugin => "a plugin's work",
            Kind::Storage => "storage",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        serde_json::from_value(Value::String(s.to_ascii_lowercase())).ok()
    }
}

/// When the owner's grant is asked for (`grants` in `<home>/budgets.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrantRules {
    /// One use estimated above this (USD) asks first. null: only `always` kinds ask.
    #[serde(default = "above")]
    pub above_usd: Option<f64>,
    /// Kinds that ask whatever they cost (above 0).
    #[serde(default = "always")]
    pub always: Vec<Kind>,
    /// How long a yes lasts (hours).
    #[serde(default = "hours")]
    pub hours: f64,
}

fn above() -> Option<f64> {
    Some(1.0)
}

fn always() -> Vec<Kind> {
    vec![Kind::Machine, Kind::Training]
}

fn hours() -> f64 {
    24.0
}

impl Default for GrantRules {
    fn default() -> GrantRules {
        GrantRules {
            above_usd: above(),
            always: always(),
            hours: hours(),
        }
    }
}

/// One use of an external service, as asked for or recorded.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Use {
    pub kind: Kind,
    /// What is used, `<provider>:<service>:<what>`: `aws:s3:PutObject`, `machine:runpod:A40`,
    /// `http:api.deepgram.com`, `training:lambda:gpu_1x_a10`.
    pub service: String,
    /// In words for the owner: "4 hours of an A10 on Lambda for pool gpu".
    #[serde(default)]
    pub what: String,
    /// How much of `unit`: requests, hours, GB.
    #[serde(default)]
    pub quantity: f64,
    #[serde(default)]
    pub unit: String,
    /// The caller's own price per unit (a quote); None: the price table's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd_per_unit: Option<f64>,
    /// The cost in USD when the caller knows it (a provider's bill); None: quantity × price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
}

impl Use {
    pub fn new(kind: Kind, service: &str) -> Use {
        Use {
            kind,
            service: service.into(),
            ..Use::default()
        }
    }

    pub fn what(mut self, what: &str) -> Use {
        self.what = what.into();
        self
    }

    /// `quantity` of `unit` (`request`, `hour`, `gb`, …).
    pub fn quantity(mut self, quantity: f64, unit: &str) -> Use {
        self.quantity = quantity;
        self.unit = unit.into();
        self
    }

    /// The caller's own price per unit.
    pub fn at(mut self, usd_per_unit: f64) -> Use {
        self.usd_per_unit = Some(usd_per_unit);
        self
    }

    /// The cost the caller knows (a bill).
    pub fn usd(mut self, usd: f64) -> Use {
        self.usd = Some(usd);
        self
    }
}

/// What a use is estimated to cost.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    pub usd: f64,
    /// USD per unit used.
    pub usd_per_unit: f64,
    pub unit: String,
    /// `bill` (the caller's sum), `quote` (the caller's price), `yours` (prices.json), `table`
    /// (Fusion's defaults) or `none` (no price known: counted as 0).
    pub from: String,
    /// Not a bill.
    pub estimated: bool,
}

impl Prices {
    /// The price of a service per unit (the user's entries, then Fusion's table): (unit, USD, from).
    pub fn service(&self, service: &str) -> Option<(String, f64, &'static str)> {
        let best = |cands: Vec<(&str, &str, f64)>| {
            cands
                .into_iter()
                .filter(|(p, _, _)| glob(p, service))
                .max_by_key(|(p, _, _)| p.len())
                .map(|(_, u, usd)| (u.to_string(), usd))
        };
        let yours = best(
            self.services
                .iter()
                .map(|s| (s.pattern.as_str(), s.unit.as_str(), s.usd))
                .collect(),
        );
        if let Some((u, v)) = yours {
            return Some((u, v, "yours"));
        }
        best(SERVICE_DEFAULTS.to_vec()).map(|(u, v)| (u, v, "table"))
    }
}

/// A grant: the owner's yes (or no) for a use that costs money.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub id: i64,
    pub at: f64,
    pub kind: Kind,
    pub service: String,
    pub what: String,
    pub scope: Scope,
    /// What the use that asked is estimated to cost.
    pub usd: f64,
    /// The most it may spend once granted (the estimate, unless the owner sets more).
    pub cap_usd: f64,
    /// Spent on it so far.
    pub spent_usd: f64,
    /// `waiting`, `yes`, `no`.
    pub state: String,
    /// When a yes runs out (seconds since 1970; 0 until decided).
    pub until: f64,
    pub decided_by: String,
    pub note: String,
    /// Why it asked, in words.
    pub why: String,
}

impl Grant {
    /// What the owner sees and what a refused caller says.
    pub fn message(&self) -> String {
        match self.state.as_str() {
            "no" => format!(
                "You said no to {} ({}, about {}).",
                if self.what.is_empty() {
                    self.service.as_str()
                } else {
                    self.what.as_str()
                },
                self.kind.words(),
                usd(self.usd)
            ),
            _ => format!(
                "{} needs your OK first: {} {}. Say yes or no in Settings › Costs (it waits until you do).",
                if self.what.is_empty() {
                    &self.service
                } else {
                    &self.what
                },
                self.why,
                if self.usd > 0.0 {
                    format!("It may cost about {}.", usd(self.usd))
                } else {
                    String::new()
                }
            ),
        }
    }
}

/// Why a use can't go now.
#[derive(Debug, Clone, PartialEq)]
pub enum Hold {
    /// A budget would be crossed.
    Over(Over),
    /// The owner's grant is asked for (and waits), or they said no.
    Grant(Box<Grant>),
}

impl Hold {
    pub fn message(&self) -> String {
        match self {
            Hold::Over(o) => o.message(),
            Hold::Grant(g) => g.message(),
        }
    }

    /// The use should wait and be tried again (a flow item blocked on `budget` or `grant`), not fail.
    pub fn waits(&self) -> bool {
        match self {
            Hold::Over(o) => o.queue,
            Hold::Grant(g) => g.state == "waiting",
        }
    }

    /// The capability a blocked flow item waits on: `budget` or `grant`.
    pub fn needs(&self) -> &'static str {
        match self {
            Hold::Over(_) => "budget",
            Hold::Grant(_) => "grant",
        }
    }
}

impl std::fmt::Display for Hold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// A use let through: its estimate held against the budgets until recorded, and the grant it runs on.
pub struct Go {
    pub ticket: Ticket,
    pub estimate: Estimate,
    pub grant: Option<i64>,
}

/// What a meter's tick says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tick {
    /// Written by this tick.
    pub usd: f64,
    /// The meter's total so far.
    pub total_usd: f64,
    /// Stop now, and why (the grant's cap or a budget reached).
    pub stop: Option<String>,
}

pub(crate) const SCHEMA_V2: &str = "
CREATE TABLE IF NOT EXISTS grants (
  id INTEGER PRIMARY KEY,
  at REAL NOT NULL,
  kind TEXT NOT NULL,
  service TEXT NOT NULL,
  what TEXT NOT NULL DEFAULT '',
  source TEXT NOT NULL DEFAULT '',
  flow TEXT NOT NULL DEFAULT '',
  run TEXT NOT NULL DEFAULT '',
  node TEXT NOT NULL DEFAULT '',
  item INTEGER NOT NULL DEFAULT 0,
  resource INTEGER NOT NULL DEFAULT 0,
  usd REAL NOT NULL DEFAULT 0,
  cap_usd REAL NOT NULL DEFAULT 0,
  spent_usd REAL NOT NULL DEFAULT 0,
  state TEXT NOT NULL DEFAULT 'waiting',
  until REAL NOT NULL DEFAULT 0,
  decided_by TEXT NOT NULL DEFAULT '',
  note TEXT NOT NULL DEFAULT '',
  why TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS grants_state ON grants (state, kind, service);
CREATE TABLE IF NOT EXISTS meters (
  id INTEGER PRIMARY KEY,
  started REAL NOT NULL,
  last REAL NOT NULL,
  stopped REAL,
  kind TEXT NOT NULL,
  service TEXT NOT NULL,
  what TEXT NOT NULL DEFAULT '',
  source TEXT NOT NULL DEFAULT '',
  flow TEXT NOT NULL DEFAULT '',
  run TEXT NOT NULL DEFAULT '',
  node TEXT NOT NULL DEFAULT '',
  usd_per_hour REAL NOT NULL,
  grant_id INTEGER NOT NULL DEFAULT 0,
  total_usd REAL NOT NULL DEFAULT 0
);
";

/// The columns schema 2 adds to `calls` (forward only: added when missing).
pub(crate) const CALL_COLUMNS: &[(&str, &str)] = &[
    ("kind", "TEXT NOT NULL DEFAULT 'model'"),
    ("service", "TEXT NOT NULL DEFAULT ''"),
    ("what", "TEXT NOT NULL DEFAULT ''"),
    ("quantity", "REAL NOT NULL DEFAULT 0"),
    ("unit", "TEXT NOT NULL DEFAULT ''"),
    ("grant_id", "INTEGER NOT NULL DEFAULT 0"),
];

fn grant_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Grant> {
    let kind: String = r.get(2)?;
    Ok(Grant {
        id: r.get(0)?,
        at: r.get(1)?,
        kind: Kind::parse(&kind).unwrap_or_default(),
        service: r.get(3)?,
        what: r.get(4)?,
        scope: Scope {
            source: r.get(5)?,
            flow: r.get(6)?,
            run: r.get(7)?,
            node: r.get(8)?,
            item: r.get(9)?,
            resource: r.get(10)?,
        },
        usd: r.get(11)?,
        cap_usd: r.get(12)?,
        spent_usd: r.get(13)?,
        state: r.get(14)?,
        until: r.get(15)?,
        decided_by: r.get(16)?,
        note: r.get(17)?,
        why: r.get(18)?,
    })
}

const GRANT_COLS: &str = "id, at, kind, service, what, source, flow, run, node, item, resource, usd, cap_usd, \
                          spent_usd, state, until, decided_by, note, why";

impl Spend {
    /// The grant rules (`grants` in budgets.json).
    pub fn grant_rules(&self) -> GrantRules {
        self.budgets().grants
    }

    /// What a use is estimated to cost, before it runs.
    pub fn estimate_cost(&self, u: &Use) -> Estimate {
        if let Some(v) = u.usd {
            return Estimate {
                usd: v.max(0.0),
                usd_per_unit: if u.quantity > 0.0 { v / u.quantity } else { v },
                unit: u.unit.clone(),
                from: "bill".into(),
                estimated: false,
            };
        }
        let (unit, per, from) = match u.usd_per_unit {
            Some(p) => (u.unit.clone(), p, "quote"),
            None => match self.prices().service(&u.service) {
                Some((unit, p, from)) => (unit, p, from),
                None => (u.unit.clone(), 0.0, "none"),
            },
        };
        Estimate {
            usd: (u.quantity.max(0.0) * per.max(0.0)).max(0.0),
            usd_per_unit: per.max(0.0),
            unit,
            from: from.into(),
            estimated: true,
        }
    }

    /// The kind's own month budget, if set, as an [`Over`] when `need` would cross it.
    fn kind_over(&self, kind: Kind, need: f64) -> Option<Over> {
        let budgets = self.budgets();
        let limit = *budgets.kinds.get(kind.as_str())?;
        let month = Local::now().format("%Y-%m").to_string();
        let k = kind.as_str();
        let spent = self.sum(
            "SELECT SUM(usd) FROM calls WHERE month = ?1 AND kind = ?2 AND paid = 1",
            &[&month, &k],
        ) + lock(&self.held)
            .values()
            .filter(|h| h.kind == Some(kind))
            .map(|h| h.usd)
            .sum::<f64>();
        (spent + need > limit + 1e-12).then(|| Over {
            budget: format!("{k} month"),
            limit,
            spent,
            need,
            queue: budgets.on_over == crate::OnOver::Queue,
        })
    }

    /// A yes that covers `need` more of this use now: same kind and service, same workflow, not run out.
    fn grant_for(&self, u: &Use, scope: &Scope, need: f64) -> Option<Grant> {
        let now = now_secs();
        let k = u.kind.as_str();
        let c = lock(&self.db);
        let mut stmt = c
            .prepare(&format!(
                "SELECT {GRANT_COLS} FROM grants WHERE state = 'yes' AND kind = ?1 AND service = ?2 AND flow = ?3 \
                 AND until > ?4 ORDER BY id DESC"
            ))
            .ok()?;
        let rows = stmt
            .query_map(params![k, u.service, scope.flow, now], grant_of)
            .ok()?;
        let held = lock(&self.held);
        rows.filter_map(Result::ok).find(|g| {
            let holding: f64 = held
                .values()
                .filter(|h| h.grant == Some(g.id))
                .map(|h| h.usd)
                .sum();
            g.spent_usd + holding + need <= g.cap_usd + 1e-9
        })
    }

    /// A grant still waiting for the same use (so asking again doesn't pile them up).
    fn waiting_for(&self, u: &Use, scope: &Scope) -> Option<Grant> {
        let c = lock(&self.db);
        c.query_row(
            &format!(
                "SELECT {GRANT_COLS} FROM grants WHERE state IN ('waiting', 'no') AND kind = ?1 AND service = ?2 \
                 AND flow = ?3 AND run = ?4 ORDER BY id DESC LIMIT 1"
            ),
            params![u.kind.as_str(), u.service, scope.flow, scope.run],
            grant_of,
        )
        .optional()
        .ok()
        .flatten()
        // a no holds only that run; a no without a run is let go after a day
        .filter(|g| g.state == "waiting" || !scope.run.is_empty() || now_secs() - g.at < 86_400.0)
    }

    /// Before a use: lets it through (its estimate held against the budgets until [`Spend::record_cost`]) when the
    /// budgets hold and, where the rules ask for it, a yes covers it; else why not. A grant asked for is written
    /// once and waits for the owner.
    pub fn ask(self: &Arc<Self>, scope: &Scope, u: &Use) -> Result<Go, Hold> {
        let est = self.estimate_cost(u);
        let need = est.usd;
        static ASK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = lock(&ASK);
        if let Some(over) = self
            .would_cross(scope, need)
            .or_else(|| self.kind_over(u.kind, need))
        {
            return Err(Hold::Over(over));
        }
        let rules = self.grant_rules();
        let why = if u.kind == Kind::Model || need <= 0.0 {
            None
        } else if rules.always.contains(&u.kind) {
            Some(format!("{} always asks first.", capital(u.kind.words())))
        } else {
            rules
                .above_usd
                .filter(|a| need > *a)
                .map(|a| format!("it costs more than {} at once.", usd(a)))
        };
        let mut grant = None;
        if let Some(why) = why {
            match self.grant_for(u, scope, need) {
                Some(g) => grant = Some(g.id),
                None => {
                    let g = match self.waiting_for(u, scope) {
                        Some(g) => g,
                        None => self.write_grant(scope, u, need, &why),
                    };
                    // the owner already said yes to this figure where it was shown (a price box, the command line)
                    match take_confirmed(u.kind, &u.service) {
                        Some(by) if g.state == "waiting" => {
                            let g = self
                                .decide(g.id, true, None, None, &by, "said yes to the price shown")
                                .map_err(|_| Hold::Grant(Box::new(g.clone())))?;
                            grant = Some(g.id);
                        }
                        _ => return Err(Hold::Grant(Box::new(g))),
                    }
                }
            }
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        if need > 0.0 {
            lock(&self.held).insert(
                id,
                Held {
                    scope: scope.clone(),
                    usd: need,
                    kind: Some(u.kind),
                    grant,
                },
            );
        }
        Ok(Go {
            ticket: Ticket {
                spend: self.clone(),
                id,
                price: crate::Price::free("cost"),
                usd: need,
            },
            estimate: est,
            grant,
        })
    }

    fn write_grant(&self, scope: &Scope, u: &Use, need: f64, why: &str) -> Grant {
        let at = now_secs();
        let c = lock(&self.db);
        let r = c.execute(
            "INSERT INTO grants (at, kind, service, what, source, flow, run, node, item, resource, usd, cap_usd, why) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12)",
            params![
                at,
                u.kind.as_str(),
                u.service,
                u.what,
                scope.source,
                scope.flow,
                scope.run,
                scope.node,
                scope.item,
                scope.resource,
                need,
                why
            ],
        );
        if let Err(e) = &r {
            log::warn!("spend: can't write a grant to spend.db: {e}");
        }
        Grant {
            id: c.last_insert_rowid(),
            at,
            kind: u.kind,
            service: u.service.clone(),
            what: u.what.clone(),
            scope: scope.clone(),
            usd: need,
            cap_usd: need,
            state: "waiting".into(),
            why: why.into(),
            ..Grant::default()
        }
    }

    /// One grant.
    pub fn grant(&self, id: i64) -> Option<Grant> {
        let c = lock(&self.db);
        c.query_row(
            &format!("SELECT {GRANT_COLS} FROM grants WHERE id = ?1"),
            [id],
            grant_of,
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Grants, newest first (`state`: `waiting`, `yes`, `no`; None: all).
    pub fn grants(&self, state: Option<&str>, limit: u32) -> Vec<Grant> {
        let c = lock(&self.db);
        let Ok(mut stmt) = c.prepare(&format!(
            "SELECT {GRANT_COLS} FROM grants WHERE (?1 IS NULL OR state = ?1) ORDER BY id DESC LIMIT ?2"
        )) else {
            return Vec::new();
        };
        stmt.query_map(params![state, limit], grant_of)
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    /// The owner's answer: yes (with a cap, default the estimate, and how many hours it lasts) or no. Answering a
    /// waiting grant again changes it; a yes can be taken back with a no.
    pub fn decide(
        &self,
        id: i64,
        yes: bool,
        cap_usd: Option<f64>,
        hours: Option<f64>,
        by: &str,
        note: &str,
    ) -> Result<Grant, String> {
        let g = self
            .grant(id)
            .ok_or_else(|| format!("there's no grant {id}"))?;
        if let Some(c) = cap_usd
            && !(c.is_finite() && c >= 0.0)
        {
            return Err("the cap can't be below 0".into());
        }
        let hours = hours.unwrap_or_else(|| self.grant_rules().hours);
        if !(hours.is_finite() && hours > 0.0) {
            return Err("a yes must last more than 0 hours".into());
        }
        let cap = cap_usd.unwrap_or(g.cap_usd.max(g.usd));
        let until = if yes {
            now_secs() + hours * 3600.0
        } else {
            0.0
        };
        lock(&self.db)
            .execute(
                "UPDATE grants SET state = ?2, cap_usd = ?3, until = ?4, decided_by = ?5, note = ?6 WHERE id = ?1",
                params![id, if yes { "yes" } else { "no" }, cap, until, by, note],
            )
            .map_err(|e| format!("can't save the answer: {e}"))?;
        self.grant(id)
            .ok_or_else(|| format!("there's no grant {id}"))
    }

    /// Writes what a use cost (the bill when the caller has one, else its estimate) and lets go of its hold.
    pub fn record_cost(&self, scope: &Scope, u: &Use, go: Option<Go>) -> crate::Entry {
        let (grant, fallback) = match go {
            Some(g) => {
                let r = (g.grant, g.estimate.clone());
                drop(g.ticket);
                r
            }
            None => (None, self.estimate_cost(u)),
        };
        let est = if u.usd.is_some() || u.quantity > 0.0 {
            self.estimate_cost(u)
        } else {
            fallback
        };
        self.write_cost(scope, u, &est, grant)
    }

    pub(crate) fn write_cost(
        &self,
        scope: &Scope,
        u: &Use,
        est: &Estimate,
        grant: Option<i64>,
    ) -> crate::Entry {
        let paid = est.usd > 0.0;
        let t = crate::Target::new(u.kind.as_str(), provider_of(&u.service), "", &u.service);
        let entry = self.write_row(
            scope,
            &t,
            (0, 0),
            est.usd,
            paid,
            est.estimated,
            Some((u, grant.unwrap_or(0))),
        );
        if let Some(g) = grant
            && est.usd > 0.0
        {
            let _ = lock(&self.db).execute(
                "UPDATE grants SET spent_usd = spent_usd + ?2 WHERE id = ?1",
                params![g, est.usd],
            );
        }
        entry
    }

    /// Starts metering something that runs by the hour (a machine): `go` is what [`Spend::ask`] let through for
    /// it (its grant caps the meter). Answers the meter's id.
    pub fn meter_start(&self, scope: &Scope, u: &Use, usd_per_hour: f64, go: Option<Go>) -> i64 {
        let now = now_secs();
        let grant = go.and_then(|g| g.grant).unwrap_or(0);
        let c = lock(&self.db);
        let r = c.execute(
            "INSERT INTO meters (started, last, kind, service, what, source, flow, run, node, usd_per_hour, grant_id) \
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                now,
                u.kind.as_str(),
                u.service,
                u.what,
                scope.source,
                scope.flow,
                scope.run,
                scope.node,
                usd_per_hour.max(0.0),
                grant
            ],
        );
        if let Err(e) = &r {
            log::warn!("spend: can't start a meter: {e}");
        }
        c.last_insert_rowid()
    }

    /// Writes what a running meter cost since its last tick, and says stop when its grant's cap, or a budget, is
    /// reached.
    pub fn meter_tick(&self, id: i64) -> Tick {
        self.meter_tick_at(id, now_secs(), false)
    }

    /// Stops a meter, writing its last part.
    pub fn meter_stop(&self, id: i64) -> Tick {
        self.meter_tick_at(id, now_secs(), true)
    }

    pub(crate) fn meter_tick_at(&self, id: i64, now: f64, stop: bool) -> Tick {
        type Row = (f64, Option<f64>, String, String, String, String, String);
        type Row2 = (String, String, f64, i64, f64);
        let got: Option<(Row, Row2)> = lock(&self.db)
            .query_row(
                "SELECT last, stopped, kind, service, what, source, flow, run, node, usd_per_hour, grant_id, \
                 total_usd FROM meters WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        (
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ),
                        (r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?),
                    ))
                },
            )
            .optional()
            .ok()
            .flatten();
        let Some((
            (last, stopped, kind, service, what, source, flow),
            (run, node, per_hour, grant, total),
        )) = got
        else {
            return Tick {
                stop: Some(format!("there's no meter {id}")),
                ..Tick::default()
            };
        };
        if stopped.is_some() {
            return Tick {
                total_usd: total,
                stop: Some("it was stopped".into()),
                ..Tick::default()
            };
        }
        let hours = ((now - last) / 3600.0).max(0.0);
        let cost = hours * per_hour;
        let kind = Kind::parse(&kind).unwrap_or_default();
        let scope = Scope {
            source,
            flow,
            run,
            node,
            ..Scope::default()
        };
        let u = Use::new(kind, &service)
            .what(&what)
            .quantity(hours, "hour")
            .at(per_hour);
        if cost > 0.0 {
            let est = Estimate {
                usd: cost,
                usd_per_unit: per_hour,
                unit: "hour".into(),
                from: "quote".into(),
                estimated: true,
            };
            self.write_cost(&scope, &u, &est, (grant > 0).then_some(grant));
        }
        let total = total + cost;
        let _ = lock(&self.db).execute(
            "UPDATE meters SET last = ?2, total_usd = ?3, stopped = ?4 WHERE id = ?1",
            params![id, now, total, stop.then_some(now)],
        );
        // the next ten minutes must fit: the grant's cap, then the budgets
        let next = per_hour / 6.0;
        let why = if stop {
            None
        } else if let Some(g) = (grant > 0).then(|| self.grant(grant)).flatten()
            && (g.state != "yes" || g.until < now || g.spent_usd + next > g.cap_usd + 1e-9)
        {
            Some(if g.state != "yes" {
                "you took back its OK".to_string()
            } else if g.until < now {
                "its OK ran out of time".to_string()
            } else {
                format!("it reached the {} you allowed", usd(g.cap_usd))
            })
        } else {
            self.would_cross(&scope, next)
                .or_else(|| self.kind_over(kind, next))
                .map(|o| o.message())
        };
        Tick {
            usd: cost,
            total_usd: total,
            stop: why,
        }
    }

    /// The meters running now.
    pub fn meters(&self) -> Vec<Value> {
        self.rows(
            "SELECT id, started, last, kind, service, what, source, flow, run, node, usd_per_hour, grant_id, \
             total_usd FROM meters WHERE stopped IS NULL ORDER BY id DESC LIMIT 200",
            &[],
            &[
                "id",
                "started",
                "last",
                "kind",
                "service",
                "what",
                "source",
                "flow",
                "run",
                "node",
                "usd_per_hour",
                "grant",
                "total_usd",
            ],
        )
    }

    /// This month by kind and by service, the grants waiting and the meters running (for `GET /api/spend`).
    pub(crate) fn cost_report(&self, month: &str) -> Value {
        let sums = "SUM(CASE WHEN paid = 1 THEN usd ELSE 0 END) AS paid_usd, COUNT(*) AS calls, \
                    SUM(estimated) AS estimated_calls, SUM(quantity) AS quantity";
        let cols = ["paid_usd", "calls", "estimated_calls", "quantity"];
        json!({
            "kinds": self.rows(
                &format!("SELECT kind, {sums} FROM calls WHERE month = ?1 GROUP BY kind ORDER BY paid_usd DESC"),
                &[&month],
                &[&["kind"][..], &cols[..]].concat(),
            ),
            "services": self.rows(
                &format!("SELECT kind, service, unit, {sums} FROM calls WHERE month = ?1 AND kind != 'model' \
                          GROUP BY kind, service, unit ORDER BY paid_usd DESC LIMIT 200"),
                &[&month],
                &[&["kind", "service", "unit"][..], &cols[..]].concat(),
            ),
            "waiting": self.grants(Some("waiting"), 100),
            "meters": self.meters(),
            "grant_rules": self.grant_rules(),
        })
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The provider part of a service (`aws` of `aws:s3:PutObject`).
pub fn provider_of(service: &str) -> &str {
    service.split(':').next().unwrap_or(service)
}

// ------------------------------------------------------------------------------------------------ this process's

/// Yeses given where a price was shown, before the use asks: (kind, service, who, until).
static CONFIRMED: std::sync::Mutex<Vec<(Kind, String, String, f64)>> =
    std::sync::Mutex::new(Vec::new());

/// The owner said yes to a price shown to them (a price box's Start, `--yes` on the command line): the next ask
/// for this kind and service (`*` patterns allowed) within ten minutes gets its grant at once, as `by`.
pub fn confirm(kind: Kind, service: &str, by: &str) {
    let now = now_secs();
    let mut c = lock(&CONFIRMED);
    c.retain(|x| x.3 > now);
    c.push((kind, service.into(), by.into(), now + 600.0));
}

fn take_confirmed(kind: Kind, service: &str) -> Option<String> {
    let now = now_secs();
    let mut c = lock(&CONFIRMED);
    c.retain(|x| x.3 > now);
    let i = c
        .iter()
        .position(|(k, s, _, _)| *k == kind && glob(s, service))?;
    Some(c.remove(i).2)
}

/// [`Spend::ask`] with this process's ledger (none installed: let through, unrecorded).
pub fn ask(scope: &Scope, u: &Use) -> Result<Option<Go>, Hold> {
    match crate::get() {
        Some(s) => s.ask(scope, u).map(Some),
        None => Ok(None),
    }
}

/// [`Spend::record_cost`] with this process's ledger.
pub fn record_cost(scope: &Scope, u: &Use, go: Option<Go>) {
    if let Some(s) = crate::get() {
        s.record_cost(scope, u, go);
    }
}
