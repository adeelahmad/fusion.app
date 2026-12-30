//! A question asked of Fusion from a chat app (`/api/talk`, which only reads the library: ADR-155), and its answer.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::app_api::AppApi;

/// An answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// Markdown.
    pub text: String,
    /// The conversation: the next question of it carries this.
    pub chat: Option<i64>,
    /// What it cites: `[{id, name}]`.
    pub sources: Value,
}

/// Asks, and waits up to `limit`, calling `waiting` about once every `beat` (to say "typing…"). `Ok(None)`: `stop`
/// came first. An error is what went wrong, in words.
pub async fn ask<F, Fut>(
    api: &AppApi,
    question: &str,
    chat: Option<i64>,
    limit: Duration,
    beat: Duration,
    stop: &CancellationToken,
    waiting: F,
) -> Result<Option<Answer>, String>
where
    F: Fn() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut body = json!({"question": question});
    if let Some(c) = chat {
        body["chat_id"] = json!(c);
    }
    waiting().await;
    let begun = api.post("/api/talk", &body).await?;
    let id = begun["id"]
        .as_str()
        .ok_or("Fusion didn't start the question")?
        .to_string();
    let at = format!("/api/talk/{id}");
    let (started, mut said) = (Instant::now(), Instant::now());
    let mut have = 0;
    let mut misses = 0;
    let text = loop {
        // (this answers once there's more than `have`, or after 2 seconds)
        let look = have.to_string();
        let query = [("have", look.as_str())];
        let got = tokio::select! {
            () = stop.cancelled() => {
                let _ = api.delete(&at).await;
                return Ok(None);
            }
            got = api.get(&at, &query) => got,
        };
        match got {
            Ok(v) => {
                misses = 0;
                let text = v["text"].as_str().unwrap_or_default();
                have = text.chars().count();
                if v["over"] == true {
                    let wrong = v["wrong"].as_str().unwrap_or_default().trim();
                    if !wrong.is_empty() {
                        return Err(wrong.to_string());
                    }
                    break text.trim().to_string();
                }
            }
            Err(e) => {
                misses += 1;
                if misses >= 30 {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        if started.elapsed() >= limit {
            let _ = api.delete(&at).await;
            return Err("it was taking too long".into());
        }
        if said.elapsed() >= beat {
            waiting().await;
            said = Instant::now();
        }
        // (a fast answer grows with every word: a look every so often is enough)
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    // (an answer without its sources is still an answer)
    let sources = api
        .get(&format!("/api/ask/runs/{id}"), &[])
        .await
        .map(|v| v["result"]["sources"].clone())
        .unwrap_or_default();
    Ok(Some(Answer {
        text,
        chat: begun["chat_id"].as_i64(),
        sources,
    }))
}
