//! Putting the job into an S3 store (AWS, or RunPod's S3 API): one PUT when it's small enough, else a multipart
//! upload, part by part, so a job over 5 GB still goes (the host sends each part from the file with
//! `body_range`, without it passing through the module).

use serde_json::{Value, json};

use crate::net::{status, why};

/// Up to this, one PUT (S3 takes 5 GiB in one).
pub const SINGLE_MAX: u64 = 5 << 30;
/// A multipart upload's part (S3: 5 MiB to 5 GiB, at most 10 000 parts).
pub const PART: u64 = 512 << 20;
const MAX_PARTS: u64 = 10_000;

/// One signed call to the object: `(method, query, extra)` with `query` (`uploads`, `partNumber=1&uploadId=…`)
/// put after the object's URL and `extra` merged into the request (`body`, `body_file`, `body_range`).
pub type ObjectCall<'a> = dyn Fn(&str, &str, Value) -> Value + 'a;

/// `file` (a work-folder path, `/work/job.tar`) of `size` bytes put as the object, in parts of `part` when it's
/// over `single_max`. A multipart upload that fails is aborted (so the store keeps no parts).
pub fn put(
    call: &ObjectCall<'_>,
    file: &str,
    size: u64,
    single_max: u64,
    part: u64,
) -> Result<(), String> {
    if size <= single_max {
        let r = call("PUT", "", json!({"body_file": file}));
        return if status(&r) / 100 == 2 {
            Ok(())
        } else {
            Err(why("uploading the job", &r))
        };
    }
    let part = part.max(size.div_ceil(MAX_PARTS)).max(5 << 20);
    let r = call("POST", "uploads", json!({}));
    let body = r["body"].as_str().unwrap_or("");
    let Some(id) = tag(body, "UploadId").filter(|_| status(&r) / 100 == 2) else {
        return Err(why("starting a multipart upload", &r));
    };
    let id_q = crate::sigv4::encode(&id, false);
    let mut done = String::new();
    let mut offset = 0u64;
    let mut n = 1u64;
    while offset < size {
        let len = part.min(size - offset);
        let r = call(
            "PUT",
            &format!("partNumber={n}&uploadId={id_q}"),
            json!({"body_file": file, "body_range": [offset, len]}),
        );
        let etag = r["headers"]["etag"]
            .as_str()
            .or(r["headers"]["ETag"].as_str())
            .unwrap_or("")
            .to_string();
        if status(&r) / 100 != 2 || etag.is_empty() {
            let _ = call("DELETE", &format!("uploadId={id_q}"), json!({}));
            return Err(why(&format!("uploading part {n} of the job"), &r));
        }
        done.push_str(&format!(
            "<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>",
            xml_escape(&etag)
        ));
        offset += len;
        n += 1;
    }
    let r = call(
        "POST",
        &format!("uploadId={id_q}"),
        json!({"body": format!("<CompleteMultipartUpload>{done}</CompleteMultipartUpload>"),
               "headers": {"content-type": "application/xml"}}),
    );
    // S3 may answer 200 and still say it failed, in the body
    if status(&r) / 100 != 2 || r["body"].as_str().unwrap_or("").contains("<Error>") {
        let _ = call("DELETE", &format!("uploadId={id_q}"), json!({}));
        return Err(why("finishing the multipart upload", &r));
    }
    Ok(())
}

/// The text of the first `<name>…</name>` in an XML answer.
pub fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(xml[start..end].trim().to_string()).filter(|s| !s.is_empty())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn a_small_job_is_one_put() {
        let seen = RefCell::new(Vec::new());
        let call = |m: &str, q: &str, e: Value| {
            seen.borrow_mut().push((m.to_string(), q.to_string(), e));
            json!({"status": 200, "headers": {}})
        };
        put(&call, "/work/job.tar", 100, 1000, 10).unwrap();
        let s = seen.borrow();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].0, "PUT");
        assert_eq!(s[0].2["body_file"], "/work/job.tar");
        assert!(s[0].2.get("body_range").is_none());
    }

    #[test]
    fn a_big_job_goes_in_parts_and_is_finished() {
        let seen = RefCell::new(Vec::new());
        let call = |m: &str, q: &str, e: Value| {
            seen.borrow_mut()
                .push((m.to_string(), q.to_string(), e.clone()));
            match (m, q) {
                ("POST", "uploads") => json!({"status": 200, "headers": {},
                    "body": "<InitiateMultipartUploadResult><UploadId>a/b+c</UploadId></InitiateMultipartUploadResult>"}),
                ("PUT", q) => {
                    let n = q.split('&').next().unwrap_or("");
                    json!({"status": 200, "headers": {"etag": format!("\"{n}\"")}})
                }
                _ => {
                    json!({"status": 200, "headers": {}, "body": "<CompleteMultipartUploadResult/>"})
                }
            }
        };
        // 12 MiB in parts of (at least) 5 MiB: 5 + 5 + 2
        let size = 12 << 20;
        put(&call, "/work/job.tar", size, 1 << 20, 5 << 20).unwrap();
        let s = seen.borrow();
        assert_eq!(s.len(), 5, "{s:?}");
        assert_eq!(s[1].1, "partNumber=1&uploadId=a%2Fb%2Bc");
        assert_eq!(s[1].2["body_range"], json!([0, 5 << 20]));
        assert_eq!(s[3].2["body_range"], json!([10 << 20, 2 << 20]));
        let done = s[4].2["body"].as_str().unwrap();
        assert_eq!(s[4].1, "uploadId=a%2Fb%2Bc");
        assert!(
            done.contains("<PartNumber>3</PartNumber><ETag>&quot;partNumber=3&quot;</ETag>"),
            "{done}"
        );
    }

    #[test]
    fn a_failed_part_aborts_the_upload() {
        let seen = RefCell::new(Vec::new());
        let call = |m: &str, q: &str, _e: Value| {
            seen.borrow_mut().push((m.to_string(), q.to_string()));
            match (m, q) {
                ("POST", "uploads") => json!({"status": 200, "headers": {},
                    "body": "<UploadId>u1</UploadId>"}),
                ("PUT", q) if q.starts_with("partNumber=2") => {
                    json!({"status": 500, "body": "slow down"})
                }
                ("PUT", _) => json!({"status": 200, "headers": {"etag": "\"e\""}}),
                _ => json!({"status": 204, "headers": {}}),
            }
        };
        let e = put(&call, "/work/job.tar", 12 << 20, 1, 5 << 20).unwrap_err();
        assert!(e.contains("part 2"), "{e}");
        let s = seen.borrow();
        assert_eq!(
            s.last().unwrap(),
            &("DELETE".to_string(), "uploadId=u1".to_string())
        );
    }
}
