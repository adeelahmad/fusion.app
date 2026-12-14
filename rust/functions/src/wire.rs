//! The emulator's invoke endpoint, spoken over a plain HTTP/1.1 connection to `127.0.0.1`, and what its answers
//! mean.

use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::{FnError, TIMED_OUT};

/// The path the emulator answers (Lambda's Invoke API, with the emulator's one function `function`).
pub const INVOKE: &str = "/2015-03-31/functions/function/invocations";
/// The most of an answer read (Lambda's synchronous limit is 6 MB).
pub const MAX_ANSWER: usize = 32 << 20;

/// An HTTP answer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Sends one request and reads the whole answer (`Connection: close`).
pub async fn request(
    port: u16,
    method: &str,
    path: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<Answer, String> {
    let work = async {
        let mut s = TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(|e| format!("couldn't reach the function's sandbox: {e}"))?;
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes())
            .await
            .map_err(|e| format!("couldn't send the invocation: {e}"))?;
        s.write_all(body)
            .await
            .map_err(|e| format!("couldn't send the invocation: {e}"))?;
        let mut raw = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = s
                .read(&mut buf)
                .await
                .map_err(|e| format!("the sandbox's answer broke off: {e}"))?;
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if raw.len() > MAX_ANSWER {
                return Err(format!(
                    "the function's answer is over {} MB",
                    MAX_ANSWER >> 20
                ));
            }
        }
        parse(&raw)
    };
    tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| "timed out".to_string())?
}

/// Reads a raw HTTP/1.1 answer (a chunked body too).
pub fn parse(raw: &[u8]) -> Result<Answer, String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("the sandbox closed the connection without an answer")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or("the sandbox's answer has no status")?;
    let chunked = lines.any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    let rest = &raw[split + 4..];
    let body = if chunked {
        dechunk(rest)?
    } else {
        rest.to_vec()
    };
    Ok(Answer { status, body })
}

fn dechunk(mut b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let end = b
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("a chunked answer broke off")?;
        let size_text = String::from_utf8_lossy(&b[..end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "a chunked answer has a bad chunk size")?;
        b = &b[end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if b.len() < size {
            return Err("a chunked answer broke off".into());
        }
        out.extend_from_slice(&b[..size]);
        b = b.get(size + 2..).unwrap_or(&[]);
    }
}

/// What an answer means: the handler's result, or Lambda's error.
pub fn outcome(a: &Answer, timeout_s: u32) -> Result<Value, FnError> {
    let text = String::from_utf8_lossy(&a.body);
    let trimmed = text.trim();
    // the emulator's own timeout answer is plain text with 200
    if trimmed.starts_with("Task timed out after") {
        return Err(FnError::new(TIMED_OUT, trimmed));
    }
    let parsed = serde_json::from_str::<Value>(trimmed).ok();
    if let Some(e) = parsed.as_ref().and_then(as_error) {
        return Err(e);
    }
    match a.status {
        200..=299 => Ok(parsed.unwrap_or_else(|| Value::String(text.into_owned()))),
        504 => Err(FnError::new(
            TIMED_OUT,
            format!("Task timed out after {timeout_s}.00 seconds"),
        )),
        s => Err(FnError::new(
            "Lambda.Unknown",
            if trimmed.is_empty() {
                format!("the function's sandbox answered {s}")
            } else {
                format!("the function's sandbox answered {s}: {trimmed}")
            },
        )),
    }
}

/// Lambda's error document: `errorType` and `errorMessage`, and nothing else but `stackTrace`, `requestId`,
/// `cause`.
fn as_error(v: &Value) -> Option<FnError> {
    let o = v.as_object()?;
    let error_type = o.get("errorType")?.as_str()?;
    let message = o.get("errorMessage").and_then(Value::as_str)?;
    let only_error_keys = o.keys().all(|k| {
        matches!(
            k.as_str(),
            "errorType" | "errorMessage" | "stackTrace" | "requestId" | "cause" | "trace"
        )
    });
    if !only_error_keys {
        return None;
    }
    let stack = o
        .get("stackTrace")
        .or_else(|| o.get("trace"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(FnError {
        error_type: if error_type.is_empty() {
            "Lambda.Unknown".into()
        } else {
            error_type.into()
        },
        error_message: message.into(),
        stack_trace: stack,
        logs: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(status: u16, body: &str) -> Answer {
        Answer {
            status,
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn answers_mean_results_or_lambdas_errors() {
        assert_eq!(
            outcome(&a(200, r#"{"ok": true}"#), 3).ok(),
            Some(serde_json::json!({"ok": true}))
        );
        assert_eq!(
            outcome(&a(200, "plain words"), 3).ok(),
            Some(Value::String("plain words".into()))
        );
        let e = outcome(
            &a(
                200,
                r#"{"errorType": "ValueError", "errorMessage": "bad", "stackTrace": ["  File x"], "requestId": ""}"#,
            ),
            3,
        )
        .err()
        .unwrap_or_default();
        assert_eq!(
            (e.error_type.as_str(), e.error_message.as_str()),
            ("ValueError", "bad")
        );
        assert_eq!(e.stack_trace.len(), 1);
        // a result that merely has an errorType field among others is a result
        assert!(
            outcome(
                &a(
                    200,
                    r#"{"errorType": "x", "errorMessage": "y", "orders": []}"#
                ),
                3
            )
            .is_ok()
        );
        let e = outcome(
            &a(
                502,
                r#"{"errorType":"Runtime.ExitError","errorMessage":"exit status 3"}"#,
            ),
            3,
        )
        .err()
        .unwrap_or_default();
        assert_eq!(e.error_type, "Runtime.ExitError");
        let e = outcome(&a(200, "Task timed out after 3.00 seconds"), 3)
            .err()
            .unwrap_or_default();
        assert_eq!(e.error_type, TIMED_OUT);
        assert_eq!(
            outcome(&a(500, ""), 3).err().unwrap_or_default().error_type,
            "Lambda.Unknown"
        );
    }

    #[test]
    fn raw_answers_parse_plain_and_chunked() {
        let p = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi").unwrap_or_default();
        assert_eq!((p.status, p.body.as_slice()), (200, b"hi".as_slice()));
        let p = parse(
            b"HTTP/1.1 202 Accepted\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
        )
        .unwrap_or_default();
        assert_eq!((p.status, p.body.as_slice()), (202, b"abcde".as_slice()));
        assert!(parse(b"").is_err());
    }
}
