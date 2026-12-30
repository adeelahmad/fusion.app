//! Web results beside a search's own (ADR-141): the words typed, asked of a SearXNG server whose address the owner
//! gives. Off until turned on. Nothing from the archive is sent: the caller hands over only the words typed and the
//! web's own operators. Fusion never reads another search engine's result pages for this; those get a link to open.

use std::time::Duration;

use serde_json::{Value, json};

use crate::retry::{Failure, short};
use crate::service::Ask;
use crate::settings::Backend;
use crate::web::searxng_request;

const WAIT: Duration = Duration::from_secs(12);
/// The most of a server's answer that is read.
const MOST: usize = 4 * 1024 * 1024;

/// What it is told of time: SearXNG's own ranges.
const RANGES: [&str; 4] = ["day", "week", "month", "year"];

/// Links that open the same search in the browser.
fn links(q: &str) -> Vec<Value> {
    [
        ("DuckDuckGo", "https://duckduckgo.com/"),
        ("Google", "https://www.google.com/search"),
    ]
    .iter()
    .filter_map(|(name, base)| {
        let url = url::Url::parse_with_params(base, &[("q", q)]).ok()?;
        Some(json!({"name": name, "url": url.as_str()}))
    })
    .collect()
}

fn host(address: &str) -> String {
    url::Url::parse(address)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_default()
}

/// One result as the page shows it; None for one without a web address.
fn shown(r: &Value) -> Option<Value> {
    let address = r["url"].as_str()?;
    let u = url::Url::parse(address).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let text = |k: &str| r[k].as_str().unwrap_or_default().trim().to_string();
    let title = text("title");
    Some(json!({
        "title": if title.is_empty() { address.to_string() } else { short(&title, 200) },
        "url": u.as_str(), "site": host(address), "snippet": short(&text("content"), 400),
        "dated": text("publishedDate"),
        "engines": r["engines"].as_array().cloned().unwrap_or_default(),
    }))
}

struct Problem(&'static str, String);

async fn ask(
    http: &reqwest::Client,
    b: &Backend,
    password: &str,
    q: &str,
    page: u32,
    when: &str,
) -> Result<Vec<Value>, Problem> {
    let mut req = searxng_request(http, b, password, q)
        .query(&[("pageno", page.to_string())])
        .timeout(WAIT);
    if RANGES.contains(&when) {
        req = req.query(&[("time_range", when)]);
    }
    let failed = |e: &reqwest::Error| Problem("failed", Failure::network("The server", e).message);
    let mut r = req.send().await.map_err(|e| failed(&e))?;
    let status = r.status().as_u16();
    let mut body = Vec::new();
    while let Some(c) = r.chunk().await.map_err(|e| failed(&e))? {
        body.extend_from_slice(&c);
        if body.len() > MOST {
            return Err(Problem(
                "failed",
                "The server sent more than a page of results, so it was stopped.".into(),
            ));
        }
    }
    let not_for_apps = || {
        Problem(
            "not_for_apps",
            "This server doesn't let apps search. If it's yours, add json under search: formats: in its settings.yml."
                .into(),
        )
    };
    match status {
        200..=299 => {}
        401 => {
            return Err(Problem(
                "sign_in",
                "This server needs a sign-in. Check the user name and password in Settings › Search and chats."
                    .into(),
            ));
        }
        403 => return Err(not_for_apps()),
        429 => {
            return Err(Problem(
                "busy",
                "This server says there have been too many searches. Try again in a few minutes."
                    .into(),
            ));
        }
        _ => {
            return Err(Problem(
                "failed",
                format!("The server answered with an error ({status})."),
            ));
        }
    }
    let doc: Value = serde_json::from_slice(&body).map_err(|_| not_for_apps())?;
    Ok(doc["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(shown)
        .collect())
}

impl Ask {
    /// The web's results for these words. `state`: off, no_address, nothing_to_ask, found, nothing, not_for_apps,
    /// sign_in, busy or failed; `message` says what to do.
    pub async fn web_results(&self, q: &str, page: u32, when: &str) -> Value {
        let (s, _) = self.files.load();
        let b = &s.web.searxng;
        let server = host(&b.url);
        let mut out = json!({
            "q": q, "page": page.max(1), "server": server, "results": [], "links": if q.is_empty() { vec![] } else { links(q) },
        });
        let mut say = |state: &str, message: String| {
            out["state"] = json!(state);
            out["message"] = json!(message);
            out.clone()
        };
        if !s.search.web {
            return say(
                "off",
                "Web results are off. Turn them on in Settings › Search and chats.".into(),
            );
        }
        if b.url.is_empty() {
            return say(
                "no_address",
                "Give the address of a SearXNG server in Settings › Search and chats to see web results here."
                    .into(),
            );
        }
        if q.is_empty() {
            return say(
                "nothing_to_ask",
                "This search only names things in your archive, so nothing was sent to the web."
                    .into(),
            );
        }
        let password = self.files.secrets_now().searxng_password;
        match ask(&self.http, b, &password, q, page.max(1), when).await {
            Ok(hits) if hits.is_empty() => say("nothing", "The web search found nothing.".into()),
            Ok(hits) => {
                let mut v = say(
                    "found",
                    format!(
                        "Only the words you typed were sent, to {server}. Whoever runs it can see them."
                    ),
                );
                v["results"] = json!(hits);
                v
            }
            Err(Problem(state, message)) => say(state, message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_and_links() {
        let r = shown(&json!({"title": " Lease law ", "url": "https://www.example.org/a?b=1", "content": "All of it",
                              "engines": ["one"]}))
        .unwrap_or_default();
        assert_eq!(r["title"], "Lease law");
        assert_eq!(r["site"], "example.org");
        assert!(shown(&json!({"title": "x", "url": "javascript:alert(1)"})).is_none());
        assert_eq!(
            links("a & b")[0]["url"],
            "https://duckduckgo.com/?q=a+%26+b"
        );
    }
}
