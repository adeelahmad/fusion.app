//! Who rents the machines: a plugin with a node in the group `compute/machine` (ADR-109), or, in tests and in
//! `fusion pools try`, [`Fake`].
//!
//! The plugin contract (the node's `params.action`; every reply may be `{"error": "what to do"}` instead):
//! - `quote` `{machine_type}` → `outputs: {usd_per_hour, estimated, what}`: the price before any start.
//! - `check` → `outputs: {ok, checks: [{what, ok, detail}]}`: whether the settings work, spending nothing.
//! - `launch` `{pool, name, machine_type, user_data, ports: [{protocol, port}]}` → `outputs: {id}`: starts one
//!   machine running `user_data` (a shell script) as it boots, tagged `fusion:pool=<pool>` and named `name`; it may
//!   be reached on `ports` only. It must stop itself after `max_hours` even if Fusion never asks
//!   (`params.max_hours`; on AWS: shutdown behaviour "terminate" and a `shutdown -h` timer in the user data).
//! - `list` `{pool}` → `outputs: {machines: [{id, name, state, address}]}`, every machine tagged with the pool,
//!   `state` one of `pending`, `running`, `stopping`, `gone`, or `interrupted` (a spot machine the provider took
//!   back); `address` its public IPv4 (empty until it has one).
//!
//! Every call also carries `spot` (the pool asks for spot machines): a provider without them says so on `quote`
//! and `launch` (an error), rather than starting an on-demand one.
//! - `terminate` `{id}` → `outputs: {ok}`: stops it and removes it (its disk too). Terminating a machine that's
//!   already gone is not an error.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::pool::Pool;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The price of one machine.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Quote {
    pub usd_per_hour: f64,
    /// The provider's list price, not what it will bill.
    pub estimated: bool,
    /// What it is, in words (`m8i.xlarge in us-east-1`).
    pub what: String,
}

/// A machine as the provider sees it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Seen {
    pub id: String,
    pub name: String,
    /// `pending`, `running`, `stopping` or `gone`.
    pub state: String,
    pub address: String,
}

impl Seen {
    pub fn gone(&self) -> bool {
        self.interrupted() || matches!(self.state.as_str(), "gone" | "terminated" | "shutting-down")
    }

    /// A spot machine the provider took back.
    pub fn interrupted(&self) -> bool {
        self.state == "interrupted"
    }
}

/// The ports a machine is reached on: the nodes link (TCP, Noise with pinned keys) and the mesh (UDP).
pub const PORTS: [(&str, u16); 2] = [("tcp", 8790), ("udp", 4242)];

pub trait Cloud: Send + Sync {
    fn quote<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Quote, String>>;
    fn launch<'a>(
        &'a self,
        pool: &'a Pool,
        name: &'a str,
        user_data: &'a str,
    ) -> BoxFut<'a, Result<String, String>>;
    fn list<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Vec<Seen>, String>>;
    fn terminate<'a>(&'a self, pool: &'a Pool, id: &'a str) -> BoxFut<'a, Result<(), String>>;
    /// Whether the settings work (spending nothing): `{ok, checks}`.
    fn check<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Value, String>> {
        let _ = pool;
        Box::pin(async { Ok(json!({"ok": true, "checks": []})) })
    }
}

/// One call of a plugin's node: (plugin, node, params) to its reply.
pub type Call =
    Arc<dyn Fn(String, String, Value) -> BoxFut<'static, Result<Value, String>> + Send + Sync>;

/// Machines rented through a plugin.
pub struct Plugin {
    pub call: Call,
}

fn outputs(r: Value) -> Result<Value, String> {
    if let Some(e) = r.get("error").and_then(Value::as_str) {
        return Err(e.to_string());
    }
    Ok(r.get("outputs").cloned().unwrap_or(Value::Null))
}

impl Plugin {
    async fn ask(&self, pool: &Pool, mut params: Value) -> Result<Value, String> {
        if let Some(o) = params.as_object_mut() {
            o.insert("pool".into(), json!(pool.id));
            o.insert("max_hours".into(), json!(pool.max_hours));
            o.insert("spot".into(), json!(pool.spot));
            if !pool.machine_type.is_empty() {
                o.insert("machine_type".into(), json!(pool.machine_type));
            }
        }
        let r = (self.call)(pool.plugin.clone(), pool.node.clone(), params).await?;
        outputs(r).map_err(|e| format!("{} says: {e}", pool.plugin))
    }
}

impl Cloud for Plugin {
    fn quote<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Quote, String>> {
        Box::pin(async move {
            let o = self.ask(pool, json!({"action": "quote"})).await?;
            let usd = o["usd_per_hour"]
                .as_f64()
                .filter(|u| *u >= 0.0)
                .ok_or_else(|| format!("{} gave no price", pool.plugin))?;
            Ok(Quote {
                usd_per_hour: usd,
                estimated: o["estimated"].as_bool().unwrap_or(true),
                what: o["what"].as_str().unwrap_or("").to_string(),
            })
        })
    }

    fn launch<'a>(
        &'a self,
        pool: &'a Pool,
        name: &'a str,
        user_data: &'a str,
    ) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move {
            let ports: Vec<Value> = PORTS
                .iter()
                .map(|(p, n)| json!({"protocol": p, "port": n}))
                .collect();
            let o = self
                .ask(
                    pool,
                    json!({"action": "launch", "name": name, "user_data": user_data, "ports": ports}),
                )
                .await?;
            o["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| format!("{} started a machine but gave no id", pool.plugin))
        })
    }

    fn list<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Vec<Seen>, String>> {
        Box::pin(async move {
            let o = self.ask(pool, json!({"action": "list"})).await?;
            let text = |m: &Value, k: &str| m[k].as_str().unwrap_or("").to_string();
            Ok(o["machines"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .map(|m| Seen {
                            id: text(m, "id"),
                            name: text(m, "name"),
                            state: text(m, "state"),
                            address: text(m, "address"),
                        })
                        .filter(|s| !s.id.is_empty())
                        .collect()
                })
                .unwrap_or_default())
        })
    }

    fn terminate<'a>(&'a self, pool: &'a Pool, id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            self.ask(pool, json!({"action": "terminate", "id": id}))
                .await
                .map(|_| ())
        })
    }

    fn check<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move { self.ask(pool, json!({"action": "check"})).await })
    }
}

/// A pretend provider, for tests and for trying a pool without an account: machines "boot" at once and get a
/// made-up address; nothing leaves this computer.
#[derive(Default)]
pub struct Fake {
    pub inner: Mutex<FakeState>,
}

#[derive(Default, Debug, Clone)]
pub struct FakeState {
    pub machines: BTreeMap<String, Seen>,
    /// Which pool each machine was started for.
    pub pool_of: BTreeMap<String, String>,
    /// (pool, user data) of each start.
    pub launched: Vec<(String, String)>,
    pub terminated: Vec<String>,
    pub usd_per_hour: f64,
    /// The next starts fail with this.
    pub refuse: Option<String>,
    pub count: u64,
}

impl Fake {
    pub fn new(usd_per_hour: f64) -> Arc<Fake> {
        let f = Fake::default();
        if let Ok(mut s) = f.inner.lock() {
            s.usd_per_hour = usd_per_hour;
        }
        Arc::new(f)
    }

    pub fn state(&self) -> FakeState {
        self.inner.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut FakeState) -> T) -> Option<T> {
        self.inner.lock().ok().map(|mut s| f(&mut s))
    }

    /// The machines still there (not gone).
    pub fn running(&self) -> usize {
        self.state().machines.values().filter(|m| !m.gone()).count()
    }

    /// The provider takes a spot machine back.
    pub fn interrupt(&self, id: &str) {
        self.with(|s| {
            if let Some(m) = s.machines.get_mut(id) {
                m.state = "interrupted".into();
            }
        });
    }
}

impl Cloud for Fake {
    fn quote<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Quote, String>> {
        Box::pin(async move {
            let usd = self.state().usd_per_hour;
            Ok(Quote {
                usd_per_hour: usd,
                estimated: true,
                what: format!("a pretend machine for {}", pool.id),
            })
        })
    }

    fn launch<'a>(
        &'a self,
        pool: &'a Pool,
        name: &'a str,
        user_data: &'a str,
    ) -> BoxFut<'a, Result<String, String>> {
        Box::pin(async move {
            self.with(|s| {
                if let Some(why) = s.refuse.clone() {
                    return Err(why);
                }
                s.count += 1;
                let id = format!("i-fake{:04}", s.count);
                s.machines.insert(
                    id.clone(),
                    Seen {
                        id: id.clone(),
                        name: name.into(),
                        state: "running".into(),
                        address: format!("203.0.113.{}", s.count % 250 + 1),
                    },
                );
                s.pool_of.insert(id.clone(), pool.id.clone());
                s.launched.push((pool.id.clone(), user_data.into()));
                Ok(id)
            })
            .unwrap_or_else(|| Err("the pretend provider broke".into()))
        })
    }

    fn list<'a>(&'a self, pool: &'a Pool) -> BoxFut<'a, Result<Vec<Seen>, String>> {
        Box::pin(async move {
            let s = self.state();
            Ok(s.machines
                .into_values()
                .filter(|m| s.pool_of.get(&m.id) == Some(&pool.id))
                .collect())
        })
    }

    fn terminate<'a>(&'a self, _pool: &'a Pool, id: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            self.with(|s| {
                if let Some(m) = s.machines.get_mut(id) {
                    m.state = "gone".into();
                }
                s.terminated.push(id.into());
            });
            Ok(())
        })
    }
}
