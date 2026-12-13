//! Calls out through the host (`fusion.http`): JSON in, JSON out (P6 part 2, ADR-037, ADR-041).

use serde_json::{Value, json};

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "fusion")]
unsafe extern "C" {
    fn http(ptr: i32, len: i32) -> i32;
    fn http_read(dst: i32, cap: i32) -> i32;
}

/// One call: `{method, url, headers, body | body_file, save_to}`; the host's reply.
#[cfg(target_arch = "wasm32")]
pub fn call(req: &Value) -> Value {
    let bytes = req.to_string().into_bytes();
    let (Ok(ptr), Ok(len)) = (
        i32::try_from(bytes.as_ptr() as usize),
        i32::try_from(bytes.len()),
    ) else {
        return json!({"status": 0, "error": "the request is too big"});
    };
    // SAFETY: the host reads `len` bytes at `ptr`, which `bytes` owns for the call.
    let n = unsafe { http(ptr, len) };
    let Ok(n) = usize::try_from(n) else {
        return json!({"status": 0, "error": "the host couldn't read the request"});
    };
    let mut buf = vec![0u8; n];
    let (Ok(dst), Ok(cap)) = (i32::try_from(buf.as_mut_ptr() as usize), i32::try_from(n)) else {
        return json!({"status": 0, "error": "the reply is too big"});
    };
    // SAFETY: the host writes at most `cap` bytes at `dst`, which `buf` owns and has room for.
    let got = unsafe { http_read(dst, cap) };
    buf.truncate(usize::try_from(got).unwrap_or(0));
    serde_json::from_slice(&buf)
        .unwrap_or_else(|e| json!({"status": 0, "error": format!("the host's reply: {e}")}))
}

#[cfg(not(target_arch = "wasm32"))]
type Fake = Box<dyn FnMut(&Value) -> Value>;

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static FAKE: std::cell::RefCell<Option<Fake>> = std::cell::RefCell::new(None);
}

/// For tests on this computer: what answers the calls.
#[cfg(not(target_arch = "wasm32"))]
pub fn fake(f: impl FnMut(&Value) -> Value + 'static) {
    FAKE.with(|c| *c.borrow_mut() = Some(Box::new(f)));
}

/// One call (on this computer: the stand-in set with [`fake`]).
#[cfg(not(target_arch = "wasm32"))]
pub fn call(req: &Value) -> Value {
    FAKE.with(|c| match c.borrow_mut().as_mut() {
        Some(f) => f(req),
        None => json!({"status": 0, "error": "no network in this build"}),
    })
}

/// A reply's status (0: it wasn't sent).
pub fn status(r: &Value) -> u64 {
    r["status"].as_u64().unwrap_or(0)
}

/// A reply's body as JSON (Null when it isn't).
pub fn body_json(r: &Value) -> Value {
    r["body"]
        .as_str()
        .and_then(|b| serde_json::from_str(b).ok())
        .unwrap_or(Value::Null)
}

/// What went wrong with a call, in words: the host's error, or the status and the start of the body.
pub fn why(what: &str, r: &Value) -> String {
    if let Some(e) = r["error"].as_str() {
        return format!("{what}: {e}");
    }
    let body = r["body"].as_str().unwrap_or("");
    let mut shown: String = body.chars().take(300).collect();
    if let Some(m) = body_json(r)
        .get("message")
        .or(body_json(r).get("detail"))
        .and_then(Value::as_str)
    {
        shown = m.to_string();
    }
    format!("{what}: HTTP {} {}", status(r), shown.trim())
}
