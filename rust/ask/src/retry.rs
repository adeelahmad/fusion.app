//! Trying again, safely: which failures can mend, how long to wait (exponential backoff with jitter,
//! the server's Retry-After honoured), when to give up, and a breaker that skips a backend that keeps
//! failing for a while.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// HTTP statuses that mean busy, rate-limited or gateway trouble (llm.py's RETRY_STATUS).
pub const RETRY_STATUS: [u16; 12] = [408, 409, 425, 429, 500, 502, 503, 504, 520, 522, 524, 529];

/// What Fusion's own model says it is while it's fetched or loaded (its `type` in the error).
const STARTING: &str = "model_loading";
/// A policy that waits at least this long between tries is one that can wait for it.
const STARTING_CAP: Duration = Duration::from_secs(20);
/// How long that's waited for: 1.1 GB takes half an hour on a slow line.
const STARTS_WITHIN: Duration = Duration::from_secs(40 * 60);

/// A call that failed: what happened, and whether trying again can mend it.
#[derive(Debug, Clone, Default)]
pub struct Failure {
    pub message: String,
    pub status: u16,
    pub retryable: bool,
    pub retry_after: Option<Duration>,
    /// Fusion's own model is being fetched or loaded: worth waiting for, and no failure to count.
    pub starting: bool,
    /// The model refused the tools (it has no tool calling): go on with JSON replies.
    pub tools_unsupported: bool,
    pub cancelled: bool,
    /// A paid call held back by an AI budget (ADR-065): Some(true) waits for room, Some(false) fails.
    pub over_budget: Option<bool>,
}

impl Failure {
    pub fn fatal(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            ..Failure::default()
        }
    }

    pub fn transient(message: impl Into<String>) -> Failure {
        Failure {
            message: message.into(),
            retryable: true,
            ..Failure::default()
        }
    }

    pub fn cancelled() -> Failure {
        Failure {
            message: "stopped".into(),
            cancelled: true,
            ..Failure::default()
        }
    }

    /// From an HTTP answer that wasn't a success: retryable for RETRY_STATUS.
    pub fn http(who: &str, status: u16, body: &str, retry_after: Option<Duration>) -> Failure {
        let what = match status {
            429 => "is rate-limiting",
            503 | 529 => "is busy",
            _ if RETRY_STATUS.contains(&status) => "had trouble",
            _ => "answered",
        };
        let starting = status == 503 && body.contains(STARTING);
        // (it says itself what it's doing)
        let says = starting
            .then(|| serde_json::from_str::<Value>(body).ok())
            .flatten()
            .and_then(|v| Some(v["error"]["message"].as_str()?.to_string()));
        Failure {
            message: says
                .unwrap_or_else(|| format!("{who} {what} ({status}): {}", short(body, 300))),
            status,
            retryable: RETRY_STATUS.contains(&status),
            retry_after,
            starting,
            ..Failure::default()
        }
    }

    /// From reqwest: a connection that couldn't be made or broke, a timeout (all retryable), or a
    /// request that couldn't be built (not).
    pub fn network(who: &str, e: &reqwest::Error) -> Failure {
        let retryable = e.is_timeout() || e.is_connect() || e.is_request() || e.is_body();
        let mut text = e.to_string();
        let mut src = std::error::Error::source(e);
        while let Some(s) = src {
            text.push_str(": ");
            text.push_str(&s.to_string());
            src = s.source();
        }
        let certificate = text.to_lowercase().contains("certificate");
        Failure {
            message: format!("can't reach {who}: {}", short(&text, 300)),
            retryable: retryable && !certificate,
            ..Failure::default()
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// `Retry-After`: seconds, or an HTTP date.
pub fn retry_after(value: Option<&str>) -> Option<Duration> {
    let v = value?.trim();
    if let Ok(s) = v.parse::<f64>() {
        return (s.is_finite() && s >= 0.0).then(|| Duration::from_secs_f64(s.min(86_400.0)));
    }
    let when = http_date(v)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    Some(Duration::from_secs_f64((when - now).clamp(0.0, 86_400.0)))
}

/// An HTTP date (IMF-fixdate: `Wed, 21 Oct 2015 07:28:00 GMT`) as seconds since 1970.
fn http_date(v: &str) -> Option<f64> {
    let parts: Vec<&str> = v.split_whitespace().collect();
    let [_, day, month, year, time, zone] = parts.as_slice() else {
        return None;
    };
    if !zone.eq_ignore_ascii_case("GMT") {
        return None;
    }
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let m = MONTHS.iter().position(|x| x.eq_ignore_ascii_case(month))? as i64 + 1;
    let (d, y): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    let hms: Vec<i64> = time
        .split(':')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    let [h, mi, se] = hms.as_slice() else {
        return None;
    };
    if !(1..=31).contains(&d) || !(1..=9999).contains(&y) {
        return None;
    }
    let days = pycompat::datetime::ymd_to_ord(y, m, d) - pycompat::datetime::ymd_to_ord(1970, 1, 1);
    Some((days * 86_400 + h * 3600 + mi * 60 + se) as f64)
}

/// The text, cut to `n` characters.
pub fn short(text: &str, n: usize) -> String {
    let t = text.trim();
    if t.chars().count() <= n {
        return t.to_string();
    }
    let mut out: String = t.chars().take(n).collect();
    out.push('…');
    out
}

/// How often and how long to wait: the AI settings' ai_retries, ai_retry_forever and ai_backoff_max.
#[derive(Debug, Clone)]
pub struct Policy {
    pub retries: u32,
    pub forever: bool,
    pub base: Duration,
    pub cap: Duration,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            retries: 5,
            forever: false,
            base: Duration::from_secs(2),
            cap: Duration::from_secs(300),
        }
    }
}

impl Policy {
    /// A short one for web searches and pages: a slow backend gives way to the next.
    pub fn quick() -> Policy {
        Policy {
            retries: 2,
            forever: false,
            base: Duration::from_millis(500),
            cap: Duration::from_secs(4),
        }
    }

    pub fn gives_up(&self, failures: u32) -> bool {
        !self.forever && failures > self.retries
    }

    /// The wait after the `failures`-th failure: half of base·2^(n-1) fixed and half random (so many
    /// callers don't come back at once), up to the cap; the server's Retry-After when it asked, up to
    /// the cap too, with a little jitter on top.
    pub fn wait(&self, failures: u32, asked: Option<Duration>) -> Duration {
        let cap = self.cap.max(Duration::from_millis(10));
        if let Some(a) = asked {
            let a = a.min(cap);
            let extra = a.mul_f64(fastrand::f64() * 0.1);
            return (a + extra).min(cap + cap / 10);
        }
        let exp = failures.saturating_sub(1).min(30);
        let full = self.base.saturating_mul(1u32 << exp.min(20)).min(cap);
        let half = full / 2;
        half + half.mul_f64(fastrand::f64())
    }
}

/// A note for the run's events while a call waits to try again (the web app's "ai.retry").
pub fn retry_note(why: &str, wait: Duration, try_no: u32, of: Option<u32>) -> Value {
    json!({
        "type": "ai.retry",
        "why": short(why, 200),
        "in": (wait.as_secs_f64() * 10.0).round() / 10.0,
        "try": try_no,
        "of": of,
    })
}

/// Sleep, unless cancelled first (false).
pub async fn pause(d: Duration, cancel: &CancellationToken) -> bool {
    tokio::select! {
        () = tokio::time::sleep(d) => true,
        () = cancel.cancelled() => false,
    }
}

/// Run `call` until it works, fails in a way trying again can't mend, the policy gives up or the run is
/// cancelled. `note` hears of each wait.
pub async fn with_retries<T, F, Fut>(
    policy: &Policy,
    cancel: &CancellationToken,
    note: &(dyn Fn(Value) + Send + Sync),
    mut call: F,
) -> Result<T, Failure>
where
    F: FnMut(u32) -> Fut,
    Fut: std::future::Future<Output = Result<T, Failure>>,
{
    let mut failures = 0u32;
    let since = Instant::now();
    let mut told = false;
    loop {
        if cancel.is_cancelled() {
            return Err(Failure::cancelled());
        }
        let out = tokio::select! {
            r = call(failures) => r,
            () = cancel.cancelled() => return Err(Failure::cancelled()),
        };
        match out {
            Ok(v) => return Ok(v),
            Err(e) if e.cancelled || !e.retryable => return Err(e),
            // (whoever asks for quick tries gives way as before)
            Err(e)
                if e.starting && policy.cap >= STARTING_CAP && since.elapsed() < STARTS_WITHIN =>
            {
                let wait = Duration::from_secs(5);
                if !std::mem::replace(&mut told, true) {
                    note(json!({"type": "note", "text": e.message}));
                }
                if !pause(wait, cancel).await {
                    return Err(Failure::cancelled());
                }
            }
            Err(e) => {
                failures += 1;
                if policy.gives_up(failures) {
                    let tries = failures;
                    return Err(Failure {
                        message: format!(
                            "{} - gave up after {tries} {}",
                            e.message,
                            if tries == 1 { "try" } else { "tries" }
                        ),
                        retryable: false,
                        ..e
                    });
                }
                let wait = policy.wait(failures, e.retry_after);
                note(retry_note(
                    &e.message,
                    wait,
                    failures,
                    (!policy.forever).then_some(policy.retries),
                ));
                if !pause(wait, cancel).await {
                    return Err(Failure::cancelled());
                }
            }
        }
    }
}

/// Backends that keep failing are left alone for a while: after `THRESHOLD` failures in a row, for a
/// minute, doubling each time it opens again up to ten.
#[derive(Default)]
pub struct Breakers {
    state: Mutex<HashMap<String, Breaker>>,
}

#[derive(Default, Clone)]
struct Breaker {
    failures: u32,
    opened: u32,
    until: Option<Instant>,
}

const THRESHOLD: u32 = 3;

impl Breakers {
    /// None when the backend may be tried; else how long it's left alone still.
    pub fn resting(&self, name: &str) -> Option<Duration> {
        let st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let until = st.get(name)?.until?;
        until.checked_duration_since(Instant::now())
    }

    pub fn ok(&self, name: &str) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.remove(name);
    }

    pub fn failed(&self, name: &str) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let b = st.entry(name.to_string()).or_default();
        b.failures += 1;
        if b.failures >= THRESHOLD {
            b.opened += 1;
            let mins = (1u64 << (b.opened - 1).min(4)).min(10);
            b.until = Some(Instant::now() + Duration::from_secs(60 * mins));
            b.failures = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_with_jitter_and_honour_the_server() {
        let p = Policy::default();
        for n in 1..6 {
            let full = Duration::from_secs(2 * (1 << (n - 1)));
            let w = p.wait(n, None);
            assert!(w >= full / 2 && w <= full, "{n}: {w:?}");
        }
        assert!(p.wait(30, None) <= Duration::from_secs(300));
        let w = p.wait(1, Some(Duration::from_secs(30)));
        assert!(w >= Duration::from_secs(30) && w <= Duration::from_secs(33));
        assert!(p.wait(1, Some(Duration::from_secs(9999))) <= Duration::from_secs(330));
        assert!(!p.gives_up(5) && p.gives_up(6));
        let forever = Policy {
            forever: true,
            ..Policy::default()
        };
        assert!(!forever.gives_up(10_000));
    }

    #[test]
    fn retry_after_in_seconds_or_a_date() {
        assert_eq!(retry_after(Some("7")), Some(Duration::from_secs(7)));
        assert_eq!(retry_after(Some("-1")), None);
        assert_eq!(retry_after(None), None);
        assert_eq!(
            retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn a_breaker_rests_a_backend_that_keeps_failing() {
        let b = Breakers::default();
        b.failed("x");
        b.failed("x");
        assert!(b.resting("x").is_none());
        b.failed("x");
        assert!(b.resting("x").is_some());
        b.ok("x");
        assert!(b.resting("x").is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_model_being_fetched_is_waited_for() {
        let busy = || {
            Failure::http(
                "fusion",
                503,
                r#"{"error":{"message":"It is getting ready","type":"model_loading"}}"#,
                None,
            )
        };
        let (cancel, note) = (CancellationToken::new(), |_: Value| {});
        let tries = std::sync::atomic::AtomicU32::new(0);
        let call = |_| {
            let n = tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { if n < 60 { Err(busy()) } else { Ok(n) } }
        };
        let out = with_retries(&Policy::default(), &cancel, &note, call).await;
        assert_eq!(out.unwrap(), 60);
        // a search's answer gives way
        let out: Result<u32, Failure> =
            with_retries(&Policy::quick(), &cancel, &note, |_| async { Err(busy()) }).await;
        assert!(out.unwrap_err().message.starts_with("It is getting ready"));
    }

    #[tokio::test]
    async fn tries_again_until_it_works_and_stops_when_asked() {
        let p = Policy {
            base: Duration::from_millis(1),
            cap: Duration::from_millis(5),
            ..Policy::default()
        };
        let cancel = CancellationToken::new();
        let notes = std::sync::Arc::new(Mutex::new(Vec::new()));
        let n2 = notes.clone();
        let note = move |v: Value| n2.lock().unwrap().push(v);
        let out: Result<u32, Failure> = with_retries(&p, &cancel, &note, |n| async move {
            if n < 2 {
                Err(Failure::transient("busy"))
            } else {
                Ok(n)
            }
        })
        .await;
        assert_eq!(out.unwrap(), 2);
        assert_eq!(notes.lock().unwrap().len(), 2);
        let out: Result<u32, Failure> = with_retries(&p, &cancel, &note, |_| async {
            Err(Failure::fatal("bad key"))
        })
        .await;
        assert!(!out.unwrap_err().retryable);
        let out: Result<u32, Failure> = with_retries(&p, &cancel, &note, |_| async {
            Err(Failure::transient("busy"))
        })
        .await;
        assert!(out.unwrap_err().message.contains("gave up after 6 tries"));
        cancel.cancel();
        let out: Result<u32, Failure> = with_retries(&p, &cancel, &note, |_| async { Ok(1) }).await;
        assert!(out.unwrap_err().cancelled);
    }
}
