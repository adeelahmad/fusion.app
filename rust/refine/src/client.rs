//! OpenRefine's HTTP API, as Fusion uses it (ADR-056). OpenRefine calls it unversioned; these commands were checked
//! against 3.10.1's `webapp/modules/core/MOD-INF/controller.js` and its API page:
//!
//! - `GET /command/core/get-version`, `GET /command/core/get-csrf-token` (`{token}`; every POST carries it as
//!   `csrf_token` in the query);
//! - `POST /command/core/create-project-from-upload` (multipart: `project-file`, `project-name`, `format`
//!   `text/line-based/*sv`, `options`): answers with a redirect to `/project?project=<id>`;
//! - `GET /command/core/get-operations?project=` (`{entries: [{description, operation}]}`: the history that can be
//!   replayed; an entry without `operation` can't be);
//! - `POST /command/core/apply-operations` (`project`, `operations`: a JSON list): `{code: ok | pending | error}`;
//!   `GET /command/core/get-processes?project=` while it works;
//! - `POST /command/core/export-rows` (`project`, `format=csv`, `engine`): the rows, all of them (no facets);
//! - `POST /command/core/delete-project` (`project`).
//!
//! OpenRefine has no login: Fusion's own runs on 127.0.0.1 only and takes requests for that host only.

use std::time::Duration;

use serde_json::{Value, json};

/// The engine every export uses: no facets, rows (all of them).
pub const ALL_ROWS: &str = r#"{"facets":[],"mode":"row-based"}"#;

/// The importer's options for Fusion's tables: comma-separated, a header line, quotes (cells with line breaks), every
/// cell kept as text.
pub fn import_options(name: &str) -> Value {
    json!({
        "encoding": "UTF-8",
        "separator": ",",
        "ignoreLines": -1,
        "headerLines": 1,
        "skipDataLines": 0,
        "limit": -1,
        "storeBlankRows": true,
        "guessCellValueTypes": false,
        "processQuotes": true,
        "quoteCharacter": "\"",
        "storeBlankCellsAsNulls": false,
        "trimStrings": false,
        "includeFileSources": false,
        "includeArchiveFileName": false,
        "projectName": name,
    })
}

/// An OpenRefine, by its address.
pub struct Client {
    url: String,
    agent: ureq::Agent,
}

fn unreachable(url: &str, e: impl std::fmt::Display) -> String {
    format!("OpenRefine at {url} isn't answering: {e}")
}

impl Client {
    pub fn new(url: &str) -> Client {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_recv_response(Some(Duration::from_secs(600)))
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        Client {
            url: url.trim_end_matches('/').to_string(),
            agent,
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Where the owner works on a project (in a browser).
    pub fn project_url(&self, project: i64) -> String {
        format!("{}/project?project={project}", self.url)
    }

    fn text(
        &self,
        what: &str,
        r: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<(u16, String), String> {
        let mut r = r.map_err(|e| unreachable(&self.url, e))?;
        let status = r.status().as_u16();
        let text = r
            .body_mut()
            .with_config()
            .limit(1024 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| unreachable(&self.url, e))?;
        if !(200..300).contains(&status) {
            let short: String = text.chars().take(300).collect();
            return Err(format!("OpenRefine said {status} to {what}: {short}"));
        }
        Ok((status, text))
    }

    fn json(
        &self,
        what: &str,
        r: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Value, String> {
        let (_, text) = self.text(what, r)?;
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| format!("OpenRefine's answer to {what} isn't JSON: {e}"))?;
        if v.get("code").and_then(Value::as_str) == Some("error") {
            let m = v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("an error");
            return Err(format!("OpenRefine refused {what}: {m}"));
        }
        Ok(v)
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        let r = self.agent.get(&format!("{}{path}", self.url)).call();
        self.json(path, r)
    }

    /// A form POST to a command, with the CSRF token.
    fn post_form(&self, command: &str, form: &[(&str, &str)]) -> Result<(u16, String), String> {
        let token = self.csrf()?;
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form.iter().copied())
            .finish();
        let r = self
            .agent
            .post(&format!(
                "{}/command/core/{command}?csrf_token={}",
                self.url,
                form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>()
            ))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body.as_bytes());
        self.text(command, r)
    }

    /// Whether it answers at all.
    pub fn alive(&self) -> bool {
        self.agent
            .get(&format!("{}/command/core/get-version", self.url))
            .config()
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .call()
            .is_ok_and(|r| r.status().is_success())
    }

    /// Its version (`3.10.1`).
    pub fn version(&self) -> Result<String, String> {
        let v = self.get("/command/core/get-version")?;
        Ok(v.get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }

    /// A CSRF token for the next POST.
    pub fn csrf(&self) -> Result<String, String> {
        let v = self.get("/command/core/get-csrf-token")?;
        v.get("token")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "OpenRefine gave no CSRF token".to_string())
    }

    /// A project made from a CSV table: its id.
    pub fn create(&self, name: &str, csv: &str) -> Result<i64, String> {
        let token = self.csrf()?;
        let boundary = format!(
            "fusion-{:016x}{:016x}",
            fastrand::u64(..),
            fastrand::u64(..)
        );
        let mut body: Vec<u8> = Vec::with_capacity(csv.len() + 2048);
        let mut part = |field: &str, file: Option<&str>, value: &[u8]| {
            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            match file {
                Some(f) => body.extend_from_slice(
                    format!(
                        "Content-Disposition: form-data; name=\"{field}\"; filename=\"{f}\"\r\nContent-Type: text/csv\r\n\r\n"
                    )
                    .as_bytes(),
                ),
                None => body.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{field}\"\r\n\r\n").as_bytes(),
                ),
            }
            body.extend_from_slice(value);
            body.extend_from_slice(b"\r\n");
        };
        part("project-name", None, name.as_bytes());
        part("format", None, b"text/line-based/*sv");
        part("options", None, import_options(name).to_string().as_bytes());
        part("project-file", Some("rows.csv"), csv.as_bytes());
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let r = self
            .agent
            .post(&format!(
                "{}/command/core/create-project-from-upload?csrf_token={}",
                self.url,
                form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>()
            ))
            .header(
                "Content-Type",
                &format!("multipart/form-data; boundary={boundary}"),
            )
            .send(&body[..]);
        let mut r = r.map_err(|e| unreachable(&self.url, e))?;
        let status = r.status().as_u16();
        let location = r
            .headers()
            .get("location")
            .and_then(|l| l.to_str().ok())
            .unwrap_or("")
            .to_string();
        let text = r
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .unwrap_or_default();
        if let Some(id) = project_in(&location) {
            return Ok(id);
        }
        let short: String = text.chars().take(300).collect();
        Err(format!(
            "OpenRefine didn't make the project (it said {status}): {short}"
        ))
    }

    /// The project's history that can be replayed: its operations, in order.
    pub fn operations(&self, project: i64) -> Result<Vec<Value>, String> {
        let v = self.get(&format!("/command/core/get-operations?project={project}"))?;
        Ok(operations_in(&v))
    }

    /// Operations applied to a project (a replay), waiting while OpenRefine works on them.
    pub fn apply(&self, project: i64, operations: &[Value]) -> Result<(), String> {
        let ops = Value::Array(operations.to_vec()).to_string();
        let p = project.to_string();
        let (_, text) = self.post_form(
            "apply-operations",
            &[("project", p.as_str()), ("operations", ops.as_str())],
        )?;
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| format!("OpenRefine's answer to apply-operations isn't JSON: {e}"))?;
        match v.get("code").and_then(Value::as_str) {
            Some("ok") => Ok(()),
            Some("pending") => self.wait(project),
            _ => Err(format!(
                "OpenRefine couldn't apply the operations: {}",
                v.get("message")
                    .and_then(Value::as_str)
                    .unwrap_or(&text.chars().take(300).collect::<String>())
            )),
        }
    }

    /// Waits for the project's long operations to finish (up to an hour).
    fn wait(&self, project: i64) -> Result<(), String> {
        for _ in 0..3600 {
            let v = self.get(&format!("/command/core/get-processes?project={project}"))?;
            let busy = v
                .get("processes")
                .and_then(Value::as_array)
                .is_some_and(|p| !p.is_empty());
            if !busy {
                return Ok(());
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Err("OpenRefine is still working on the operations after an hour".into())
    }

    /// Every row of the project, as CSV.
    pub fn export_csv(&self, project: i64) -> Result<String, String> {
        let p = project.to_string();
        let (_, text) = self.post_form(
            "export-rows",
            &[
                ("project", p.as_str()),
                ("format", "csv"),
                ("engine", ALL_ROWS),
            ],
        )?;
        Ok(text)
    }

    /// The project deleted (from OpenRefine's workspace).
    pub fn delete(&self, project: i64) -> Result<(), String> {
        let p = project.to_string();
        self.post_form("delete-project", &[("project", p.as_str())])
            .map(|_| ())
    }
}

/// The project id in a redirect (`/project?project=1234`).
pub fn project_in(location: &str) -> Option<i64> {
    let q = location.split_once('?')?.1;
    form_urlencoded::parse(q.as_bytes())
        .find(|(k, _)| k == "project")
        .and_then(|(_, v)| v.trim().parse().ok())
}

/// The operations in `get-operations`' answer (entries without one, which can't be replayed, left out); a plain
/// list of operations (as OpenRefine's "Extract" gives) is taken as it is.
pub fn operations_in(v: &Value) -> Vec<Value> {
    if let Some(list) = v.as_array() {
        return list
            .iter()
            .map(|x| x.get("operation").cloned().unwrap_or_else(|| x.clone()))
            .filter(|o| o.get("op").is_some())
            .collect();
    }
    v.get("entries")
        .and_then(Value::as_array)
        .map(|es| {
            es.iter()
                .filter_map(|e| e.get("operation").cloned())
                .filter(|o| o.get("op").is_some())
                .collect()
        })
        .unwrap_or_default()
}
