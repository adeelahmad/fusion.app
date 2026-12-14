//! Labelling in Label Studio (ADR-034, part 2): Fusion doesn't draw a labelling screen of its own. The pairs waiting
//! for an answer are pushed to a Label Studio project as tasks ("Similar" or "Not similar", keys 1 and 2, Skip), and
//! the answers are pulled back into `tune_labels` (by the owner, via `labelstudio`; a skipped task is a skip).
//!
//! Label Studio runs where [`Where`] says: in a microsandbox VM of Fusion's own ([`crate::host`], builds with the
//! sandbox) or at an address the owner gives (one they run themselves). Its address, its token and the login are in
//! `<home>/tune/label-studio.json` (owner-only), never in a flow, an event or a log.
//!
//! The API used (Label Studio 1.23, checked against the real thing): `GET /api/projects?title=`,
//! `POST /api/projects`, `POST /api/projects/{id}/import`, `GET /api/tasks?project=&page=&page_size=`,
//! `GET /api/projects/{id}/export?exportType=JSON`, with `Authorization: Token <token>`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::{self, Label, value_error};

/// The project's title in Label Studio.
pub const PROJECT: &str = "Fusion: similar?";

/// The labelling screen: the two sides, then one choice. `$b_title` says whether the second side is a passage or a
/// topic.
pub const CONFIG: &str = r#"<View>
  <Header value="Are these two about the same thing?"/>
  <Text name="a" value="$a"/>
  <Header value="$b_title" size="5"/>
  <Text name="b" value="$b"/>
  <Choices name="similar" toName="a,b" choice="single-radio" showInline="true" required="true">
    <Choice value="Similar" hotkey="1"/>
    <Choice value="Not similar" hotkey="2"/>
  </Choices>
</View>"#;

/// Where Label Studio is.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Where {
    /// In a microsandbox VM Fusion runs (the default in builds with the sandbox).
    #[default]
    Sandbox,
    /// At an address the owner gave, with its token.
    Address,
}

/// `<home>/tune/label-studio.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Setup {
    #[serde(default)]
    pub mode: Where,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub token: String,
    /// The login made for the VM's Label Studio (shown to the owner to sign in once).
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub password: String,
    /// The host port the VM's Label Studio is published on (127.0.0.1 only).
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub project: Option<i64>,
    /// Where Fusion's own runs: "" (Settings › Sandboxes), `here` or `node:<id>` (ADR-100). On a node its data
    /// stays there and it's reached here at `127.0.0.1:<port>` over the nodes' link.
    #[serde(default)]
    pub run_on: String,
}

/// The setup's name in the home (fusion_config::vault keeps it in the OS's secret store when the home uses one).
const REL: &str = "tune/label-studio.json";

fn path(home: &Path) -> PathBuf {
    crate::adapter::dir(home).join("label-studio.json")
}

/// The setup as saved (a default one when there's none).
pub fn setup(home: &Path) -> Setup {
    fusion_config::vault::read_to_string(home, REL)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The setup saved, readable by the owner only.
pub fn save(home: &Path, s: &Setup) -> Result<()> {
    let p = path(home);
    let text = serde_json::to_string_pretty(s).map_err(|e| value_error(e.to_string()))?;
    // the OS's secret store when the home keeps its secrets there, else the file (owner-only)
    fusion_config::vault::write_or_disk(home, REL, text.as_bytes())
        .map_err(|e| fusion_config::path::os_error(&e, &p.to_string_lossy()))
}

/// Random hex from the OS's generator (`len` bytes).
pub fn secret(len: usize) -> String {
    let mut b = vec![0u8; len];
    if getrandom::fill(&mut b).is_err() {
        // (no OS generator: still unguessable enough for a login bound to 127.0.0.1)
        let mut r = fastrand::Rng::new();
        r.fill(&mut b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The setup for a VM of Fusion's own: a login and token made once and kept.
pub fn sandbox_setup(home: &Path) -> Result<Setup> {
    let mut s = setup(home);
    let fresh = s.mode != Where::Sandbox || s.token.is_empty();
    if fresh {
        s = Setup {
            mode: Where::Sandbox,
            token: secret(20),
            email: "you@fusion.local".into(),
            password: secret(12),
            run_on: s.run_on.clone(),
            ..Setup::default()
        };
    }
    if s.port == 0 {
        s.port = free_port()?;
    }
    s.url = format!("http://127.0.0.1:{}", s.port);
    save(home, &s)?;
    Ok(s)
}

fn free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| PyError::new("OSError", format!("no free port for Label Studio: {e}")))?;
    l.local_addr()
        .map(|a| a.port())
        .map_err(|e| PyError::new("OSError", e.to_string()))
}

/// A Label Studio, by its address and token.
pub struct Client {
    url: String,
    token: String,
    agent: ureq::Agent,
}

fn unreachable(url: &str, e: impl std::fmt::Display) -> PyError {
    PyError::new(
        "ConnectionError",
        format!("Label Studio at {url} isn't answering: {e}"),
    )
}

impl Client {
    pub fn new(url: &str, token: &str) -> Client {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_recv_response(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .into();
        Client {
            url: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            agent,
        }
    }

    fn answer(
        &self,
        what: &str,
        r: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Value> {
        let mut r = r.map_err(|e| unreachable(&self.url, e))?;
        let status = r.status().as_u16();
        let text = r
            .body_mut()
            .with_config()
            .limit(256 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| unreachable(&self.url, e))?;
        if status == 401 || status == 403 {
            return Err(PyError::new(
                "PermissionError",
                format!(
                    "Label Studio refused the token ({what}): check it in Label Studio's Account & Settings"
                ),
            ));
        }
        if !(200..300).contains(&status) {
            let short: String = text.chars().take(300).collect();
            return Err(PyError::new(
                "RuntimeError",
                format!("Label Studio said {status} to {what}: {short}"),
            ));
        }
        serde_json::from_str(&text).map_err(|e| {
            PyError::new(
                "RuntimeError",
                format!("Label Studio's answer to {what} isn't JSON: {e}"),
            )
        })
    }

    fn get(&self, path: &str) -> Result<Value> {
        let r = self
            .agent
            .get(&format!("{}{path}", self.url))
            .header("Authorization", &format!("Token {}", self.token))
            .call();
        self.answer(path, r)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let r = self
            .agent
            .post(&format!("{}{path}", self.url))
            .header("Authorization", &format!("Token {}", self.token))
            .header("Content-Type", "application/json")
            .send(body.to_string().as_bytes());
        self.answer(path, r)
    }

    /// Whether it answers at all (its health page needs no token).
    pub fn alive(&self) -> bool {
        self.agent
            .get(&format!("{}/health", self.url))
            .config()
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .call()
            .is_ok_and(|r| r.status().is_success())
    }

    /// The project's id: the one with [`PROJECT`]'s title, made when there's none.
    pub fn project(&self) -> Result<i64> {
        let found = self.get(&format!(
            "/api/projects?title={}&page_size=100",
            form_urlencoded::byte_serialize(PROJECT.as_bytes()).collect::<String>()
        ))?;
        let list = found
            .get("results")
            .and_then(Value::as_array)
            .cloned()
            .or_else(|| found.as_array().cloned())
            .unwrap_or_default();
        if let Some(id) = list
            .iter()
            .find(|p| p.get("title").and_then(Value::as_str) == Some(PROJECT))
            .and_then(|p| p.get("id").and_then(Value::as_i64))
        {
            return Ok(id);
        }
        let made = self.post(
            "/api/projects",
            &json!({
                "title": PROJECT,
                "description": "Pairs from your recordings, picked by Fusion. Your answers teach search by meaning what similar means to you (1 similar, 2 not similar). Fusion pulls them back.",
                "label_config": CONFIG,
                "maximum_annotations": 1,
                "show_skip_button": true,
                "enable_empty_annotation": false,
            }),
        )?;
        made.get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| PyError::new("RuntimeError", "Label Studio made no project"))
    }

    /// Tasks put in: one per pair, `data.pair` its id.
    pub fn import(&self, project: i64, pairs: &[(i64, String, String, bool)]) -> Result<usize> {
        if pairs.is_empty() {
            return Ok(0);
        }
        let tasks: Vec<Value> = pairs
            .iter()
            .map(|(id, a, b, topic)| {
                json!({"data": {"pair": id, "a": a, "b": b,
                                "b_title": if *topic { "A topic" } else { "Another passage" }}})
            })
            .collect();
        let r = self.post(
            &format!("/api/projects/{project}/import"),
            &Value::Array(tasks),
        )?;
        Ok(r.get("task_count")
            .and_then(Value::as_u64)
            .map_or(pairs.len(), |n| n as usize))
    }

    /// Every task's id by its pair's id.
    pub fn task_ids(&self, project: i64) -> Result<HashMap<i64, i64>> {
        let mut out = HashMap::new();
        for page in 1..=10_000 {
            let r = self.get(&format!(
                "/api/tasks?project={project}&page={page}&page_size=500&fields=all"
            ));
            let r = match r {
                Ok(r) => r,
                // past the last page Label Studio says 404
                Err(e) if page > 1 && e.message.contains(" 404 ") => break,
                Err(e) => return Err(e),
            };
            let tasks = r
                .get("tasks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for t in &tasks {
                if let (Some(id), Some(pair)) = (
                    t.get("id").and_then(Value::as_i64),
                    t.pointer("/data/pair").and_then(Value::as_i64),
                ) {
                    out.insert(pair, id);
                }
            }
            if tasks.len() < 500 {
                break;
            }
        }
        Ok(out)
    }

    /// A project of its own (a dataset version opened for labelling, ADR-092): its id.
    pub fn create_project(&self, title: &str, about: &str, config: &str) -> Result<i64> {
        let made = self.post(
            "/api/projects",
            &json!({
                "title": title,
                "description": about,
                "label_config": config,
                "maximum_annotations": 1,
                "show_skip_button": true,
                "enable_empty_annotation": false,
            }),
        )?;
        made.get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| PyError::new("RuntimeError", "Label Studio made no project"))
    }

    /// Tasks put into a project as they are (`[{data: {...}}]`): how many it took.
    pub fn import_tasks(&self, project: i64, tasks: &[Value]) -> Result<usize> {
        if tasks.is_empty() {
            return Ok(0);
        }
        let r = self.post(
            &format!("/api/projects/{project}/import"),
            &Value::Array(tasks.to_vec()),
        )?;
        Ok(r.get("task_count")
            .and_then(Value::as_u64)
            .map_or(tasks.len(), |n| n as usize))
    }

    /// A project's JSON export: its tasks, each with its annotations.
    pub fn export(&self, project: i64) -> Result<Value> {
        self.get(&format!("/api/projects/{project}/export?exportType=JSON"))
    }

    /// Where the owner labels a project.
    pub fn project_url(&self, project: i64) -> String {
        format!("{}/projects/{project}/data", self.url)
    }

    /// Its address.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Signs in to its web pages as a browser would (Django's login form: the CSRF cookie from the login page, then
    /// the form posted with it), and gives back the session cookie's value, so Fusion can hand that session to the
    /// owner's browser instead of showing them a login.
    pub fn sign_in(&self, email: &str, password: &str) -> Result<String> {
        let login = format!("{}/user/login/", self.url);
        let r = self
            .agent
            .get(&login)
            .config()
            .max_redirects(0)
            .build()
            .call()
            .map_err(|e| unreachable(&self.url, e))?;
        let csrf = set_cookie(&r, "csrftoken").ok_or_else(|| {
            PyError::new(
                "RuntimeError",
                "Label Studio's login page set no CSRF cookie: sign in by hand",
            )
        })?;
        let form = format!(
            "csrfmiddlewaretoken={}&email={}&password={}",
            form_escape(&csrf),
            form_escape(email),
            form_escape(password)
        );
        let r = self
            .agent
            .post(&login)
            .config()
            .max_redirects(0)
            .build()
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Cookie", &format!("csrftoken={csrf}"))
            .header("Referer", &login)
            .send(form.as_bytes())
            .map_err(|e| unreachable(&self.url, e))?;
        set_cookie(&r, "sessionid").ok_or_else(|| {
            PyError::new(
                "PermissionError",
                format!(
                    "Label Studio didn't take the login Fusion made for it (it answered {}): sign in by hand",
                    r.status().as_u16()
                ),
            )
        })
    }

    /// The answers: (pair id, label, task id), the newest annotation of each task.
    pub fn answers(&self, project: i64) -> Result<Vec<(i64, Label, i64)>> {
        let r = self.get(&format!("/api/projects/{project}/export?exportType=JSON"))?;
        Ok(parse_export(&r))
    }
}

/// A cookie's value from a response's Set-Cookie headers (empty values, such as a deleted cookie, don't count).
fn set_cookie(r: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    r.headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .filter_map(|kv| kv.trim().split_once('='))
        .filter(|(k, v)| *k == name && !v.is_empty() && *v != "\"\"")
        .map(|(_, v)| v.to_string())
        .next_back()
}

/// A form value, percent-encoded (application/x-www-form-urlencoded).
fn form_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The answers in an export (Label Studio's JSON export: tasks with their annotations).
pub fn parse_export(r: &Value) -> Vec<(i64, Label, i64)> {
    let mut out = Vec::new();
    for t in r.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let (Some(task), Some(pair)) = (
            t.get("id").and_then(Value::as_i64),
            t.pointer("/data/pair").and_then(Value::as_i64),
        ) else {
            continue;
        };
        let anns = t
            .get("annotations")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let newest = anns.iter().max_by(|x, y| {
            let at = |a: &Value| {
                a.get("updated_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            at(x).cmp(&at(y))
        });
        let Some(a) = newest else { continue };
        if a.get("was_cancelled").and_then(Value::as_bool) == Some(true) {
            out.push((pair, Label::Skipped, task));
            continue;
        }
        let choice = a.get("result").and_then(Value::as_array).and_then(|rs| {
            rs.iter().find_map(|x| {
                x.pointer("/value/choices/0")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        });
        match choice.as_deref() {
            Some("Similar") => out.push((pair, Label::Similar, task)),
            Some("Not similar") => out.push((pair, Label::NotSimilar, task)),
            _ => {}
        }
    }
    out
}

/// What a sync did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Synced {
    pub project: i64,
    pub pushed: usize,
    pub pulled: usize,
    pub waiting: usize,
}

/// Answers pulled in (an answer given in Fusion since stays), then the pairs waiting pushed as tasks.
pub fn sync(st: &Store, home: &Path, c: &Client) -> Result<Synced> {
    let project = c.project()?;
    let mut s = setup(home);
    if s.project != Some(project) {
        s.project = Some(project);
        save(home, &s)?;
    }
    let mut pulled = 0;
    for (pair, label, task) in c.answers(project)? {
        let Some(row) = store::pair(st, pair)? else {
            continue;
        };
        let same = row.get("label").and_then(Value::as_i64) == Some(label.code())
            && row.get("by").and_then(Value::as_str) == Some("owner");
        let answered_here = row.get("via").and_then(Value::as_str) == Some("api");
        if !same && !answered_here {
            store::label(st, pair, label, "owner", "labelstudio")?;
            pulled += 1;
        }
        store::set_task(st, pair, task)?;
    }
    let waiting = store::unpushed(st, 500)?;
    let pushed = c.import(project, &waiting)?;
    if pushed > 0 {
        for (pair, task) in c.task_ids(project)? {
            store::set_task(st, pair, task)?;
        }
    }
    Ok(Synced {
        project,
        pushed,
        pulled,
        waiting: store::pairs(st, "waiting", 1000, None)?.len(),
    })
}
