//! The app's part of the night's learning (ADR-184, `fusion_tune::learn::night`): whether this computer is free for
//! it, and the questions written about files that have none.
//!
//! The questions are found as Facts and questions finds them (ADR-118): written by a model, kept only when a reader
//! here finds the same answer in the passage. The writer is the models on this computer, or the AI in Settings › AI
//! when the person chose that: then each sentence that says something goes to it (hidden numbers left out, as in every
//! call), up to the month's limit. The reader is always here, so what comes back is checked.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_catalogue::store::as_i64;
use fusion_config::{PyError, Result};
use fusion_facts::make;
use fusion_reads::api::Api;
use fusion_reads::llm::Client;
use fusion_spend::Scope;
use fusion_tune::learn::night::{Connected, Host, SPEND_FLOW, Writer, Wrote};
use pycompat::Py;
use serde_json::Value;

use crate::facts_models::Asked;

/// Room a night needs on the disk: a dataset, an adapter, a copy of the index through it, and the speech model's
/// training.
const ROOM: u64 = 5 << 30;
/// Files that fail one after the other before the night leaves the rest: it isn't the files.
const FAILS: usize = 3;

struct Night {
    api: Arc<Api>,
    /// Files that failed since Fusion started: the next nights go on with the others.
    failed: Mutex<HashSet<i64>>,
}

/// The app's part put in place (once, at start).
pub fn start(api: &Arc<Api>) {
    fusion_tune::learn::night::set_host(Some(Arc::new(Night {
        api: api.clone(),
        failed: Mutex::default(),
    })));
}

/// The AI in Settings › AI, as the night may use it: None when none is set up.
fn client(api: &Api) -> Option<Client> {
    let c = Client::from_settings(&*api.cfg().ok()?).ok()?;
    c.problem().is_empty().then_some(c)
}

fn scope() -> Scope {
    Scope::flow(SPEND_FLOW, "", "", 0, 0).with_source("learning")
}

/// What is left of the month's limit, in USD. An error, in words, when this AI's price isn't known: a limit means
/// nothing then.
fn left(c: &Client, budget: f64) -> std::result::Result<f64, String> {
    if fusion_spend::prices::is_local(&c.provider, &c.base_url) || c.provider == "fusion" {
        return Ok(f64::INFINITY);
    }
    let Some(spend) = fusion_spend::get() else {
        return Err("what the connected AI costs can't be counted now".into());
    };
    let price = spend.price(&c.spend_target());
    if price.from == "fallback" {
        return Err(format!(
            "the price of {} isn't known, so its cost can't be kept under your limit: set it in Settings › Costs",
            c.model
        ));
    }
    Ok(budget - spend.state(&scope()).spent_flow_month)
}

/// The connected AI asked, its cost counted as the night's and kept under the limit.
fn ask(c: &mut Client, budget: f64, messages: &[Value], tokens: usize) -> Result<String> {
    let over = |m: String| PyError::new("OverBudget", m);
    let left = left(c, budget).map_err(over)?;
    if left.is_finite() {
        let chars: usize = messages.iter().map(|m| m.to_string().len()).sum();
        let need = fusion_spend::get().map_or(0.0, |s| {
            s.estimate(
                &c.spend_target(),
                fusion_spend::estimate_tokens(chars),
                tokens as u64,
            )
            .0
        });
        if need > left {
            return Err(over(format!(
                "the month's limit for the connected AI ({}) is reached",
                fusion_spend::usd(budget)
            )));
        }
    }
    let messages: Vec<Py> = messages
        .iter()
        .map(fusion_resources::model::py_of_json)
        .collect();
    c.chat(
        &messages,
        None,
        None,
        Some(tokens as i64),
        Some(0.2),
        "learning: questions about your files",
    )
    .map(|r| r.content)
    .map_err(|e| {
        if e.over_budget.is_some() {
            over(e.message)
        } else {
            e.py()
        }
    })
}

fn asked(mut c: Client, budget: f64) -> Asked {
    c.spend = Some(scope());
    let name = format!("{}:{}", c.provider, c.model);
    let c = Mutex::new(c);
    Asked::new(
        &name,
        Arc::new(move |m: &[Value], n: usize| {
            let mut c = c.lock().unwrap_or_else(PoisonError::into_inner);
            ask(&mut c, budget, m, n)
        }),
    )
}

/// The newest files with text that no questions were looked for in.
fn unread(st: &Store, most: usize) -> Result<Vec<i64>> {
    fusion_facts::schema::ensure(st)?;
    let has = |t: &str| {
        st.with(|db| {
            db.first(
                "SELECT 1 FROM sqlite_master WHERE name = ?",
                &[Py::Str(t.into())],
            )
        })
        .is_ok_and(|r| r.is_some())
    };
    let mut text: Vec<&str> = vec![
        "(r.media_id IS NOT NULL AND EXISTS (SELECT 1 FROM segments s WHERE s.media_id = r.media_id))",
    ];
    if has("resource_text") {
        text.push(
            "(r.media_id IS NULL AND EXISTS (SELECT 1 FROM resource_text t WHERE t.resource_id = r.id AND \
             length(t.text) > 120))",
        );
    }
    Ok(st
        .with(|db| {
            db.all(
                &format!(
                    "SELECT r.id FROM resources r WHERE ({}) AND NOT EXISTS (SELECT 1 FROM facts_runs f WHERE \
                     f.resource_id = r.id) ORDER BY r.id DESC LIMIT ?",
                    text.join(" OR ")
                ),
                &[Py::Int((most as i64).into())],
            )
        })?
        .iter()
        .filter_map(|r| r.values.first().and_then(as_i64))
        .collect())
}

impl Host for Night {
    fn free(&self, home: &Path, away: Duration) -> std::result::Result<(), String> {
        fusion_vitals::busy::idle(away)?;
        if let Some(what) = fusion_stores::backup_api::running() {
            return Err(format!("a backup is running ({what})"));
        }
        if let Some(free) = fusion_reads::storage::disk_free(home)
            && free < ROOM
        {
            return Err(format!(
                "there is only {:.1} GB free on the disk, and learning needs 5",
                free as f64 / f64::from(1 << 30)
            ));
        }
        Ok(())
    }

    fn awake(&self) -> Box<dyn std::any::Any + Send> {
        // the training's use of the graphics is Fusion's own, not another program's
        Box::new((Awake::new(), fusion_vitals::busy::on_graphics()))
    }

    fn connected(&self) -> Option<Connected> {
        client(&self.api).map(|c| Connected {
            provider: c.provider,
            base_url: c.base_url,
            model: c.model,
        })
    }

    fn write_questions(
        &self,
        st: &Store,
        home: &Path,
        writer: Writer,
        budget: f64,
        files: usize,
        stop: &dyn Fn() -> bool,
    ) -> Result<Wrote> {
        let mut out = Wrote::default();
        let skip = self
            .failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut todo = unread(st, files + skip.len())?;
        todo.retain(|id| !skip.contains(id));
        todo.truncate(files);
        if todo.is_empty() {
            return Ok(out);
        }
        let mut connected = None;
        if writer == Writer::Connected {
            match client(&self.api) {
                Some(c) => match left(&c, budget) {
                    Ok(l) if l <= 0.0 => {
                        out.note = format!(
                            "the month's limit for the connected AI ({}) is reached, so the models here wrote the \
                             questions",
                            fusion_spend::usd(budget)
                        );
                    }
                    Ok(_) => connected = Some(asked(c, budget)),
                    Err(why) => out.note = format!("{why}; the models here wrote the questions"),
                },
                None => out.note = "no AI is connected, so it was left to the models here".into(),
            }
        }
        let mut failed = 0;
        for id in todo {
            if stop() {
                break;
            }
            let t = make::target(st, &format!("x{id}"))?;
            let read = match &mut connected {
                Some(c) => c.read(st, &t),
                None => make::read(st, home, &t, false, "", "fusion", "night"),
            };
            match read {
                Ok(o) => {
                    failed = 0;
                    out.files += usize::from(o.questions > 0);
                    out.questions += o.questions;
                }
                // the limit was reached halfway through a file: nothing of it was kept, the rest is written here
                Err(e) if e.kind == "OverBudget" => {
                    out.note = format!("{}, so the models here wrote the rest", e.message);
                    connected = None;
                }
                Err(e) => {
                    eprintln!("learning: no questions about x{id}: {}", e.message);
                    self.failed
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(id);
                    failed += 1;
                    if failed >= FAILS {
                        out.note = e.message;
                        break;
                    }
                }
            }
        }
        Ok(out)
    }
}

/// macOS kept from falling asleep while the night learns: `caffeinate -i`, which macOS has, ended with it (and by
/// itself if Fusion goes: `-w`). Elsewhere a computer left on stays on.
struct Awake(Option<std::process::Child>);

impl Awake {
    fn new() -> Awake {
        if !cfg!(target_os = "macos") {
            return Awake(None);
        }
        Awake(
            std::process::Command::new("/usr/bin/caffeinate")
                .args(["-i", "-w", &std::process::id().to_string()])
                .spawn()
                .map_err(|e| eprintln!("learning: the computer can't be kept awake: {e}"))
                .ok(),
        )
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
