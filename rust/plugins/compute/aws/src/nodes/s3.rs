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

/// The object, brought in as a new resource (a child of the item's), with its S3 facts.
pub fn get(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "S3 get";
    let bucket = need(job, "bucket", what)?;
    let key = need(job, "key", what)?;
    let name = file_name(key);
    let mut p = json!({"bucket": bucket, "key": key});
    pass(job, &["version_id"], &mut p);
    let a = aws.call(
        "s3",
        "GetObject",
        &p,
        json!({"save_to": format!("/work/{name}")}),
    )?;
    let object = json!({
        "bucket": bucket, "key": key, "url": format!("s3://{bucket}/{key}"),
        "size": a["content_length"], "e_tag": a["e_tag"], "content_type": a["content_type"],
        "last_modified": a["last_modified"], "version_id": a["version_id"],
    });
    let kind = match text(job, "kind") {
        "" => kind_of(&name),
        k => k,
    };
    let mut res =
        json!({"kind": kind, "path": name, "name": name, "facts": {"s3": object.clone()}});
    if let Some(m) = a["content_type"].as_str().filter(|m| !m.is_empty()) {
        res["mime"] = json!(m);
    }
    Ok(json!({"outputs": {"object": object}, "resources": [res]}))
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
