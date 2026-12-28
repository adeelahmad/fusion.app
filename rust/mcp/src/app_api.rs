//! The app's own API, asked over HTTP on this machine with the app's token (web.token in pytts's home), as the
//! web app asks it: the MCP tools stay a thin layer over the routes the app already answers.

use std::path::PathBuf;
use std::time::Duration;

use reqwest::Url;
use serde_json::Value;

/// Where the API is and how to sign in to it.
#[derive(Clone)]
pub struct AppApi {
    /// `http://127.0.0.1:8767`
    base: Url,
    /// web.token in pytts's home (read at each call: it can be replaced while the app runs).
    token_file: PathBuf,
    client: reqwest::Client,
}

/// The address to reach an API listening on `host`: this machine's loopback when it listens on every
/// address (or none is given).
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
        let base = Url::parse(base).map_err(|e| format!("the API's address {base}: {e}"))?;
        Ok(AppApi {
            base,
            token_file,
            client,
        })
    }

    pub fn base(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    fn token(&self) -> String {
        std::fs::read_to_string(&self.token_file)
            .map(|t| t.trim().to_string())
            .unwrap_or_default()
    }

    /// The route's address, each segment percent-encoded (a name with `/` or `?` in it stays one segment).
    pub fn url(&self, segments: &[&str]) -> Result<Url, String> {
        if let Some(bad) = segments
            .iter()
            .find(|s| s.is_empty() || **s == "." || **s == "..")
        {
            return Err(format!("not a name Fusion knows: {bad:?}"));
        }
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| "the API's address can't take a path".to_string())?
            .clear()
            .extend(segments);
        Ok(url)
    }

    /// GET a route; `query` as name/value pairs (a name may repeat).
    pub async fn get(
        &self,
        segments: &[&str],
        query: &[(String, String)],
    ) -> Result<Value, String> {
        let req = self.client.get(self.url(segments)?).query(query);
        self.send(req, Duration::from_secs(120)).await
    }

    /// POST a JSON body to a route (a change: X-Fusion, and X-Pytts for an app from before the rename).
    pub async fn post(&self, segments: &[&str], body: &Value) -> Result<Value, String> {
        let req = self
            .client
            .post(self.url(segments)?)
            .header("X-Fusion", "1")
            .header("X-Pytts", "1")
            .json(body);
        self.send(req, Duration::from_secs(300)).await
    }

    /// PUT a JSON body to a route (a change, as `post`).
    pub async fn put(&self, segments: &[&str], body: &Value) -> Result<Value, String> {
        let req = self
            .client
            .put(self.url(segments)?)
            .header("X-Fusion", "1")
            .header("X-Pytts", "1")
            .json(body);
        self.send(req, Duration::from_secs(60)).await
    }

    /// PATCH a JSON body to a route (a change, as `post`).
    pub async fn patch(&self, segments: &[&str], body: &Value) -> Result<Value, String> {
        let req = self
            .client
            .patch(self.url(segments)?)
            .header("X-Fusion", "1")
            .header("X-Pytts", "1")
            .json(body);
        self.send(req, Duration::from_secs(60)).await
    }

    /// DELETE a route (a change, as `post`).
    pub async fn delete(&self, segments: &[&str]) -> Result<Value, String> {
        let req = self
            .client
            .delete(self.url(segments)?)
            .header("X-Fusion", "1")
            .header("X-Pytts", "1");
        self.send(req, Duration::from_secs(60)).await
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
                    format!("Fusion didn't answer: {e}")
                }
            })?;
        let status = answer.status();
        let text = answer
            .text()
            .await
            .map_err(|e| format!("Fusion's answer was cut off: {e}"))?;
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
        assert_eq!(base_for("localhost", 1), "http://127.0.0.1:1");
        assert_eq!(base_for("127.0.0.1", 8767), "http://127.0.0.1:8767");
        assert_eq!(base_for("::", 8767), "http://[::1]:8767");
        assert_eq!(base_for("192.168.1.5", 8767), "http://192.168.1.5:8767");
        assert_eq!(base_for("fe80::1", 8767), "http://[fe80::1]:8767");
    }

    #[test]
    fn names_stay_one_segment() {
        let api = AppApi::new(
            "http://127.0.0.1:8767",
            PathBuf::from("/nonexistent/web.token"),
        )
        .unwrap();
        assert_eq!(
            api.url(&["api", "people", "Unknown 1"]).unwrap().as_str(),
            "http://127.0.0.1:8767/api/people/Unknown%201"
        );
        assert_eq!(
            api.url(&["api", "people", "a/../../settings?x#y"])
                .unwrap()
                .path(),
            "/api/people/a%2F..%2F..%2Fsettings%3Fx%23y"
        );
        assert!(api.url(&["api", "people", ".."]).is_err());
        assert!(api.url(&["api", "people", ""]).is_err());
    }
}
