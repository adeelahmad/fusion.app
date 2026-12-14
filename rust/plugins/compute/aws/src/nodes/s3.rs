//! `s3_get`, `s3_put`, `s3_list`, `s3_delete`, `s3_presign`.

use fusion_compute_kit::aws::presign::MAX_SECONDS;
use fusion_compute_kit::aws::{Aws, Fault};
use fusion_compute_kit::upload;
use serde_json::{Value, json};

use super::{fill, need, outputs, pass, text};

/// Objects `s3_list` gives at most, over all its pages.
pub const LIST_MAX: u64 = 10_000;

/// A Fusion resource kind from a file name.
pub fn kind_of(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map_or("", |(_, e)| e)
        .to_ascii_lowercase();
    match ext.as_str() {
        "wav" | "mp3" | "m4a" | "flac" | "ogg" | "opus" | "aac" | "aiff" | "wma" => "audio",
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => "video",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "tif" | "tiff" | "bmp"
        | "avif" => "image",
        "pdf" | "docx" | "doc" | "odt" | "pptx" | "xlsx" | "xls" | "ods" | "epub" | "txt"
        | "md" | "rtf" | "csv" | "json" => "document",
        "eml" => "email",
        "html" | "htm" => "webpage",
        "zip" | "tar" | "gz" | "tgz" | "7z" => "archive",
        _ => "other",
    }
}

/// A file name for the work folder from a key (its last part, safe).
fn file_name(key: &str) -> String {
    let last = key.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let clean: String = last
        .chars()
        .map(|c| if c.is_control() || c == '\\' { '_' } else { c })
        .collect();
    match clean.as_str() {
        "" | "." | ".." => "object".into(),
        _ => clean,
    }
}

/// One object downloaded into the work folder: its S3 details and the new resource for it, found again by its
/// `part` (`s3://bucket/key`, with `?versionId=` for a version) so a run with no item (ADR-113) doesn't add it twice.
fn fetch(
    aws: &Aws,
    job: &Value,
    bucket: &str,
    key: &str,
    version: Option<&str>,
    used: &mut Vec<String>,
) -> Result<(Value, Value), Fault> {
    // two keys with the same last part (a/x.wav, b/x.wav) get different files
    let mut name = file_name(key);
    let mut n = 1;
    while used.contains(&name) {
        n += 1;
        name = match file_name(key).rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{n}.{ext}"),
            _ => format!("{}-{n}", file_name(key)),
        };
    }
    used.push(name.clone());
    let mut p = json!({"bucket": bucket, "key": key});
    if let Some(v) = version.filter(|v| !v.is_empty()) {
        p["version_id"] = json!(v);
    }
    let a = aws.call(
        "s3",
        "GetObject",
        &p,
        json!({"save_to": format!("/work/{name}")}),
    )?;
    let url = format!("s3://{bucket}/{key}");
    let object = json!({
        "bucket": bucket, "key": key, "url": url,
        "size": a["content_length"], "e_tag": a["e_tag"], "content_type": a["content_type"],
        "last_modified": a["last_modified"], "version_id": a["version_id"],
    });
    let kind = match text(job, "kind") {
        "" => kind_of(&name),
        k => k,
    };
    let part = match version.filter(|v| !v.is_empty()) {
        Some(v) => format!("{url}?versionId={v}"),
        None => url,
    };
    let mut res = json!({"kind": kind, "path": name, "name": file_name(key), "part": part,
                         "facts": {"s3": object.clone()}});
    if let Some(m) = a["content_type"].as_str().filter(|m| !m.is_empty()) {
        res["mime"] = json!(m);
    }
    Ok((object, res))
}

/// The objects an S3 event notification names (`{"Records": [{"s3": {"bucket": {"name"}, "object": {"key"}}}]}`,
/// as SQS, SNS or EventBridge carry it), or a list of them; keys are URL-encoded there (`+` for a space).
pub(super) fn event_objects(v: &Value) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    let mut add = |r: &Value| {
        let (b, k) = if r["s3"].is_object() {
            (&r["s3"]["bucket"]["name"], &r["s3"]["object"]["key"])
        } else {
            // EventBridge's "Object Created": {"detail": {"bucket": {"name"}, "object": {"key"}}}
            (
                &r["detail"]["bucket"]["name"],
                &r["detail"]["object"]["key"],
            )
        };
        if let (Some(b), Some(k)) = (b.as_str(), k.as_str()) {
            let decoded = if r["s3"].is_object() {
                url_decode(k)
            } else {
                k.to_string()
            };
            let version = r["s3"]["object"]["versionId"]
                .as_str()
                .or(r["detail"]["object"]["version-id"].as_str())
                .map(str::to_string);
            out.push((b.to_string(), decoded, version));
        }
    };
    match v {
        Value::Array(a) => a.iter().for_each(|x| {
            for e in event_objects(x) {
                out.push(e);
            }
        }),
        Value::Object(_) => match v["Records"].as_array() {
            Some(rs) => rs.iter().for_each(&mut add),
            None => add(v),
        },
        // an SQS body or SNS message is text holding the event
        Value::String(s) => {
            if let Ok(inner) = serde_json::from_str::<Value>(s) {
                let inner = match inner["Message"].as_str() {
                    Some(m) => serde_json::from_str(m).unwrap_or(inner),
                    None => inner,
                };
                if !inner.is_string() {
                    out = event_objects(&inner);
                }
            }
        }
        _ => {}
    }
    out
}

/// S3 event keys are URL-encoded with `+` for a space.
fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The object (or every object an S3 event wired to `event` names), brought in as new resources: children of the
/// item's, or, in a run with no item (ADR-113), resources of their own.
pub fn get(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "S3 get";
    let mut used = Vec::new();
    let event = &job["inputs"]["event"];
    if !event.is_null() {
        let objects = event_objects(event);
        let mut found = Vec::new();
        let mut resources = Vec::new();
        for (b, k, v) in objects.iter().take(LIST_MAX as usize) {
            match fetch(aws, job, b, k, v.as_deref(), &mut used) {
                Ok((o, r)) => {
                    found.push(o);
                    resources.push(r);
                }
                // deleted since the event was sent: nothing to bring in
                Err(f) if f.not_found() && f.code != "NoSuchBucket" => {}
                Err(f) => return Err(f),
            }
        }
        return Ok(
            json!({"outputs": {"objects": found, "count": resources.len()}, "resources": resources}),
        );
    }
    let bucket = need(job, "bucket", what)?;
    let key = need(job, "key", what)?;
    let version = job["params"]["version_id"].as_str();
    let (object, res) = fetch(aws, job, bucket, key, version, &mut used)?;
    Ok(
        json!({"outputs": {"object": object, "objects": [object.clone()], "count": 1}, "resources": [res]}),
    )
}

/// Every object under a prefix (newer than `newer_than_s` seconds ago, when set), brought in as resources: S3 as a
/// source, run on a schedule with no item (ADR-113). Each is found again by its `s3://` part, so a second run
/// doesn't add it twice (but downloads it again: set `newer_than_s` to the schedule's interval and a little).
pub fn import(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "S3 import";
    let bucket = need(job, "bucket", what)?;
    let max = job["params"]["max_objects"]
        .as_u64()
        .unwrap_or(100)
        .clamp(1, 1000) as usize;
    let since = job["params"]["newer_than_s"]
        .as_u64()
        .filter(|s| *s > 0)
        .map(|s| (fusion_compute_kit::job::now() as u64).saturating_sub(s));
    let mut keys = Vec::new();
    let mut token = String::new();
    loop {
        let mut p = json!({"bucket": bucket, "max_keys": 1000});
        if !text(job, "prefix").is_empty() {
            p["prefix"] = json!(text(job, "prefix"));
        }
        pass(job, &["start_after"], &mut p);
        if !token.is_empty() {
            p["continuation_token"] = json!(token);
        }
        let a = aws.call("s3", "ListObjectsV2", &p, json!({}))?;
        for o in a["contents"].as_array().into_iter().flatten() {
            let key = o["key"].as_str().unwrap_or("");
            if key.is_empty() || key.ends_with('/') {
                continue;
            }
            let modified = modified_s(o["last_modified"].as_str().unwrap_or(""));
            if since.is_some_and(|t| modified.is_some_and(|m| m < t)) {
                continue;
            }
            keys.push(key.to_string());
        }
        token = a["next_continuation_token"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if a["is_truncated"] != true || token.is_empty() || keys.len() >= max * 10 {
            break;
        }
    }
    let more = keys.len() > max;
    let mut used = Vec::new();
    let mut found = Vec::new();
    let mut resources = Vec::new();
    for k in keys.iter().take(max) {
        let (o, r) = fetch(aws, job, bucket, k, None, &mut used)?;
        found.push(o);
        resources.push(r);
    }
    Ok(
        json!({"outputs": {"objects": found, "count": resources.len(), "more": more}, "resources": resources}),
    )
}

/// Seconds since 1970 from S3's `2026-12-14T04:00:00.000Z` (ListObjectsV2's LastModified).
pub(super) fn modified_s(t: &str) -> Option<u64> {
    let num = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, s) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    // days from the civil date (Howard Hinnant's algorithm)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + s).ok()
}

/// The item's file (or the `text` or `json` wired in) put as an object.
pub fn put(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "S3 put";
    let bucket = need(job, "bucket", what)?;
    let key = match text(job, "key") {
        "" => fill("{name}", job),
        k => fill(k, job),
    };
    if key.is_empty() {
        return Err(Fault::setup(
            what,
            "set the param `key` (the item has no name to use)",
        ));
    }
    let mut p = json!({"bucket": bucket, "key": key});
    pass(
        job,
        &[
            "content_type",
            "storage_class",
            "server_side_encryption",
            "ssekms_key_id",
            "metadata",
            "tagging",
            "cache_control",
            "content_disposition",
        ],
        &mut p,
    );
    let inline = match (&job["inputs"]["text"], &job["inputs"]["json"]) {
        (Value::String(t), _) => Some(t.clone()),
        (_, Value::Null) => None,
        (_, j) => Some(j.to_string()),
    };
    let answer = match inline {
        Some(body) => {
            p["body"] = json!(body);
            aws.call("s3", "PutObject", &p, json!({}))?
        }
        None => {
            let path = job["resource"]["path"].as_str().unwrap_or("");
            if !path.starts_with("/input/") {
                return Err(Fault::setup(
                    what,
                    "the item has no file to put: wire `text` or `json`, or run it on a file",
                ));
            }
            if p.get("content_type").is_none()
                && let Some(m) = job["resource"]["mime"].as_str().filter(|m| !m.is_empty())
            {
                p["content_type"] = json!(m);
            }
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if size > upload::SINGLE_MAX {
                multipart(aws, bucket, &key, path, size)?
            } else {
                aws.call("s3", "PutObject", &p, json!({"body_file": path}))?
            }
        }
    };
    Ok(outputs(json!({"object": {
        "bucket": bucket, "key": key, "url": format!("s3://{bucket}/{key}"),
        "e_tag": answer["e_tag"], "version_id": answer["version_id"],
    }})))
}

/// A file over 5 GB, in parts (kit's upload, signed through the layer).
fn multipart(aws: &Aws, bucket: &str, key: &str, path: &str, size: u64) -> Result<Value, Fault> {
    let call = |method: &str, query: &str, extra: Value| -> Value {
        let mut extra = extra;
        let headers: Vec<(String, String)> = extra
            .as_object_mut()
            .and_then(|o| o.remove("headers"))
            .and_then(|h| h.as_object().cloned())
            .map(|h| {
                h.into_iter()
                    .map(|(k, v)| (k, v.as_str().unwrap_or("").to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let body = extra
            .as_object_mut()
            .and_then(|o| o.remove("body"))
            .and_then(|b| b.as_str().map(str::to_string));
        let mut url = aws.s3_url(bucket, key);
        if !query.is_empty() {
            url = format!("{url}?{query}");
        }
        aws.send("s3", method, &url, headers, body.as_deref(), extra)
    };
    upload::put(&call, path, size, upload::SINGLE_MAX, upload::PART)
        .map_err(|e| Fault::unsent("S3 put", &e, false))?;
    Ok(json!({}))
}

/// The objects under a prefix (every page, up to `max_keys` or [`LIST_MAX`]).
pub fn list(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "S3 list";
    let bucket = need(job, "bucket", what)?;
    let max = job["params"]["max_keys"]
        .as_u64()
        .unwrap_or(1000)
        .clamp(1, LIST_MAX);
    let mut objects = Vec::new();
    let mut prefixes = Vec::new();
    let mut token = String::new();
    let mut truncated;
    loop {
        let mut p = json!({"bucket": bucket, "max_keys": (max - objects.len() as u64).min(1000)});
        if !text(job, "prefix").is_empty() {
            p["prefix"] = json!(text(job, "prefix"));
        }
        pass(job, &["delimiter", "start_after"], &mut p);
        if !token.is_empty() {
            p["continuation_token"] = json!(token);
        }
        let a = aws.call("s3", "ListObjectsV2", &p, json!({}))?;
        for o in a["contents"].as_array().into_iter().flatten() {
            objects.push(json!({
                "key": o["key"], "size": o["size"], "e_tag": o["e_tag"],
                "last_modified": o["last_modified"], "storage_class": o["storage_class"],
                "url": format!("s3://{bucket}/{}", o["key"].as_str().unwrap_or("")),
            }));
        }
        for c in a["common_prefixes"].as_array().into_iter().flatten() {
            prefixes.push(c["prefix"].clone());
        }
        truncated = a["is_truncated"] == true;
        token = a["next_continuation_token"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if !truncated || token.is_empty() || objects.len() as u64 >= max {
            break;
        }
    }
    let keys: Vec<Value> = objects.iter().map(|o| o["key"].clone()).collect();
    Ok(outputs(json!({
        "objects": objects, "keys": keys, "prefixes": prefixes, "more": truncated,
    })))
}

/// An object deleted (a missing one counts as deleted).
pub fn delete(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "S3 delete";
    let bucket = need(job, "bucket", what)?;
    let key = fill(need(job, "key", what)?, job);
    let mut p = json!({"bucket": bucket, "key": key});
    pass(job, &["version_id"], &mut p);
    let a = match aws.call("s3", "DeleteObject", &p, json!({})) {
        Ok(a) => a,
        Err(f) if f.not_found() && f.code != "NoSuchBucket" => json!({}),
        Err(f) => return Err(f),
    };
    Ok(outputs(json!({"deleted": {
        "bucket": bucket, "key": key, "version_id": a["version_id"], "delete_marker": a["delete_marker"],
    }})))
}

/// A URL that lets whoever holds it get (or put) the object, for a while.
pub fn presign(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "S3 presign";
    let bucket = need(job, "bucket", what)?;
    let key = fill(need(job, "key", what)?, job);
    let method = match text(job, "method").to_ascii_uppercase().as_str() {
        "" | "GET" => "GET",
        "PUT" => "PUT",
        m => {
            return Err(Fault::setup(
                what,
                format!("`method` is GET or PUT, not {m}"),
            ));
        }
    };
    let seconds = job["params"]["expires_in"]
        .as_u64()
        .unwrap_or(3600)
        .clamp(1, MAX_SECONDS);
    let url = aws.presign(method, bucket, &key, seconds)?;
    let until = fusion_compute_kit::job::now() as u64 + seconds;
    Ok(outputs(json!({"url": url, "expires": until})))
}
