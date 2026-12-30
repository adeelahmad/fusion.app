//! The app's own API, asked over HTTP on this machine with the app's token (web.token in pytts's home), as the web
//! app asks it (and the MCP server's tools): a question is Ask's job, /search the Search page's search, /status the
//! watcher's and the jobs' routes.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

/// Where the API is and how to sign in to it.
#[derive(Clone)]
pub struct AppApi {
    /// `http://127.0.0.1:8767`
    base: String,
    /// web.token in pytts's home (read at each call: it can be replaced while the app runs).
    token_file: PathBuf,
    client: reqwest::Client,
}

/// The address to reach an API listening on `host`: this machine's loopback when it listens on every address (or
/// none is given).
pub fn base_for(host: &str, port: u16) -> String {
    let host = host.trim();
    let reach = match host {
        "" | "0.0.0.0" | "localhost" => "127.0.0.1".to_string(),
        "::" | "[::]" | "::1" | "[::1]" => "[::1]".to_string(),
        h if h.contains(':') && !h.starts_with('[') => format!("[{h}]"),
        h => h.to_string(),
    };
    format!("http://{reach}:{port}")
}

impl AppApi {
    pub fn new(base: &str, token_file: PathBuf) -> Result<AppApi, String> {
        let client = reqwest::Client::builder()
            // the API is on this machine: never through a proxy
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| format!("an HTTP client: {e}"))?;
        Ok(AppApi {
            base: base.trim_end_matches('/').to_string(),
            token_file,
            client,
        })
    }

    fn token(&self) -> String {
        std::fs::read_to_string(&self.token_file)
            .map(|t| t.trim().to_string())
            .unwrap_or_default()
    }

    /// GET a route (`path` starts with /api/), with `query` as name/value pairs.
    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        let req = self.client.get(format!("{}{path}", self.base)).query(query);
        self.send(req, Duration::from_secs(120)).await
    }

    /// POST a JSON body to a route (a change: X-Fusion, and X-Pytts for an app from before the rename).
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let req = self
            .client
            .post(format!("{}{path}", self.base))
            .header("X-Fusion", "1")
            .header("X-Pytts", "1")
            .json(body);
        self.send(req, Duration::from_secs(120)).await
    }

    /// DELETE a route.
    pub async fn delete(&self, path: &str) -> Result<Value, String> {
        let req = self
            .client
            .delete(format!("{}{path}", self.base))
            .header("X-Fusion", "1")
            .header("X-Pytts", "1");
        self.send(req, Duration::from_secs(30)).await
    }

    async fn send(&self, req: reqwest::RequestBuilder, timeout: Duration) -> Result<Value, String> {
        let answer = req
            .bearer_auth(self.token())
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    "Fusion took too long to answer".to_string()
                } else {
                    format!("Fusion didn't answer ({})", e.without_url())
                }
            })?;
        let status = answer.status();
        let text = answer
            .text()
            .await
            .map_err(|e| format!("Fusion's answer was cut off ({})", e.without_url()))?;
        let value = serde_json::from_str::<Value>(&text);
        if status.is_success() {
            return value.map_err(|_| "Fusion's answer isn't JSON".to_string());
        }
        // the API's errors are {"error": "..."}
        let said = value
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| text.chars().take(200).collect());
        Err(match status.as_u16() {
            401 => "Fusion didn't take the app's token (web.token)".to_string(),
            404 if said.is_empty() || said.starts_with("404") => "not found".to_string(),
            _ => said,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_api_is_reached_on_this_machine() {
        assert_eq!(base_for("0.0.0.0", 8767), "http://127.0.0.1:8767");
        assert_eq!(base_for("", 8767), "http://127.0.0.1:8767");
        assert_eq!(base_for("::", 8767), "http://[::1]:8767");
        assert_eq!(base_for("192.168.1.5", 8767), "http://192.168.1.5:8767");
        assert_eq!(base_for("fe80::1", 8767), "http://[fe80::1]:8767");
    }
}
