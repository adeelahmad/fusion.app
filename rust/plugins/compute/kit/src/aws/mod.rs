//! AWS for plugin nodes (the serverless track): one client that signs and sends AWS's four protocols, reads
//! the answers, and sorts errors into Fusion's failure classes.
//!
//! - [`Aws::json`]: the JSON protocol (`x-amz-target`; SQS, Step Functions, EventBridge, DynamoDB, ECS,
//!   CloudWatch Logs, SageMaker);
//! - [`Aws::rest_json`]: REST with JSON bodies (Lambda, Batch);
//! - [`Aws::query`]: the Query protocol, form in and XML out (STS, SNS, EC2, IAM);
//! - [`Aws::s3`]: S3's REST-XML (bodies and files pass through `body_file`/`save_to`, never the module).
//!
//! Keys come from the plugin's settings ([`Aws::from_job`]): `access_key_id`, `secret_access_key`,
//! `session_token`, `region`; with `assume_role_arn` (and `external_id`) the keys first assume that role
//! through STS and every call uses the role's temporary keys ([`sts`]). `endpoint` sends every service to one
//! address (LocalStack, moto); `<service>_endpoint` (`s3_endpoint`, `sqs_endpoint`) sends one service elsewhere
//! (MinIO). Left empty, AWS's own addresses for the region.

pub mod call;
pub mod error;
pub mod presign;
#[rustfmt::skip]
mod model;
pub mod shape;
pub mod sts;
pub mod xml;

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

pub use error::{Class, Fault};

use crate::job::{self, setting};
use crate::net;
use crate::sigv4::{self, Keys, UNSIGNED, sha256_hex};

/// One AWS account and region, as the plugin's settings name them.
#[derive(Clone, Debug, Default)]
pub struct Aws {
    pub keys: Keys,
    pub region: String,
    /// One address for every service (an emulator), or `""`.
    pub endpoint: String,
    /// Addresses for single services (`s3` → `http://localhost:9000`).
    pub endpoints: BTreeMap<String, String>,
    /// A fixed time to sign at (tests); None: now.
    pub time: Option<u64>,
}

/// A successful answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub status: u64,
    /// Header names in lower case.
    pub headers: Map<String, Value>,
    /// The body as text (`""` when it was saved to a file, or wasn't text).
    pub body: String,
    /// The body as base64 when it wasn't text.
    pub body_base64: Option<String>,
    /// Bytes written to `save_to`, when the call saved its body.
    pub saved: Option<u64>,
}

impl Answer {
    fn from_reply(r: &Value) -> Answer {
        Answer {
            status: net::status(r),
            headers: r["headers"].as_object().cloned().unwrap_or_default(),
            body: r["body"].as_str().unwrap_or("").to_string(),
            body_base64: r["body_base64"].as_str().map(str::to_string),
            saved: r["saved"].as_u64(),
        }
    }

    /// A header's value (`""` when absent).
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(&name.to_ascii_lowercase())
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    /// The body as JSON (an empty object when the body is empty or isn't JSON).
    pub fn json(&self) -> Value {
        if self.body.trim().is_empty() {
            return json!({});
        }
        serde_json::from_str(&self.body).unwrap_or_else(|_| json!({}))
    }

    /// The body as XML.
    pub fn xml(&self, what: &str) -> Result<xml::Element, Fault> {
        xml::parse(&self.body)
            .map_err(|e| Fault::setup(what, format!("AWS's answer isn't XML Fusion can read: {e}")))
    }
}

/// The part of a URL after the host.
pub struct Target<'a> {
    pub method: &'a str,
    /// Path and query, already encoded (`/2015-03-31/functions/f/invocations?Qualifier=1`).
    pub path: &'a str,
}

impl Aws {
    /// The client from a job's plugin settings; assumes `assume_role_arn` when it is set.
    pub fn from_job(job: &Value) -> Result<Aws, Fault> {
        let mut aws = Aws::from_settings(&job["settings"])?;
        let role = setting(job, "assume_role_arn");
        if !role.is_empty() {
            let session = match setting(job, "role_session_name") {
                "" => "fusion".to_string(),
                s => s.to_string(),
            };
            aws.keys = sts::assume_role(&aws, role, &session, setting(job, "external_id"), 3600)?;
        }
        Ok(aws)
    }

    /// The client from settings alone (no role assumed).
    pub fn from_settings(s: &Value) -> Result<Aws, Fault> {
        let get = |k: &str| s[k].as_str().unwrap_or("").trim().to_string();
        let need = |k: &str, label: &str| {
            let v = get(k);
            if v.is_empty() {
                Err(Fault::setup(
                    "AWS",
                    format!("{label} isn't set: set it in Settings › Plugins › AWS"),
                ))
            } else {
                Ok(v)
            }
        };
        let endpoints = s
            .as_object()
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| {
                        let svc = k.strip_suffix("_endpoint")?;
                        let v = v.as_str()?.trim().trim_end_matches('/');
                        (!v.is_empty()).then(|| (svc.to_string(), v.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Aws {
            keys: Keys {
                access: need("access_key_id", "The AWS access key id")?,
                secret: need("secret_access_key", "The AWS secret access key")?,
                token: get("session_token"),
            },
            region: need("region", "The AWS region")?,
            endpoint: get("endpoint").trim_end_matches('/').to_string(),
            endpoints,
            time: None,
        })
    }

    fn now(&self) -> u64 {
        self.time.unwrap_or_else(|| job::now() as u64)
    }

    /// Whether `service` goes to an address the owner set (an emulator, MinIO), not AWS's own.
    pub fn custom(&self, service: &str) -> bool {
        self.endpoints.contains_key(service) || !self.endpoint.is_empty()
    }

    /// The address of a service (no trailing `/`).
    pub fn url(&self, service: &str) -> String {
        if let Some(e) = self.endpoints.get(service) {
            return e.clone();
        }
        if !self.endpoint.is_empty() {
            return self.endpoint.clone();
        }
        let r = &self.region;
        let suffix = if r.starts_with("cn-") {
            "amazonaws.com.cn"
        } else {
            "amazonaws.com"
        };
        match service {
            "iam" => format!("https://iam.{suffix}"),
            // us-east-1's S3 answers on the global name too (and AWS's examples are signed for it)
            "s3" if r == "us-east-1" => "https://s3.amazonaws.com".to_string(),
            "sagemaker" => format!("https://api.sagemaker.{r}.{suffix}"),
            s => format!("https://{s}.{r}.{suffix}"),
        }
    }

    /// The region a service is signed for (IAM is global: us-east-1).
    fn signing_region(&self, service: &str) -> &str {
        if service == "iam" && !self.custom("iam") {
            "us-east-1"
        } else {
            &self.region
        }
    }

    /// Signs and sends one call. `body`: text sent and hashed; None with `extra.body_file` sends a file
    /// (unsigned payload for S3). `extra` adds the host's keys (`body_file`, `body_range`, `save_to`).
    pub fn send(
        &self,
        service: &str,
        method: &str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<&str>,
        extra: Value,
    ) -> Value {
        let payload = match body {
            Some(b) => sha256_hex(b.as_bytes()),
            None if service == "s3" => UNSIGNED.into(),
            None => sha256_hex(b""),
        };
        let signed = sigv4::sign(
            &self.keys,
            &sigv4::Request {
                method,
                url,
                region: self.signing_region(service),
                service,
                headers,
                payload,
                time: self.now(),
            },
        );
        let mut req =
            json!({"method": method, "url": url, "headers": sigv4::headers_json(&signed)});
        if let Some(b) = body {
            req["body"] = Value::String(b.to_string());
        }
        if let (Some(r), Some(e)) = (req.as_object_mut(), extra.as_object()) {
            r.extend(e.clone());
        }
        net::call(&req)
    }

    /// The answer, or the fault in it (`what`: what was being done, for the words).
    pub fn answer(what: &str, r: &Value) -> Result<Answer, Fault> {
        match net::status(r) {
            200..=299 => Ok(Answer::from_reply(r)),
            _ => Err(Fault::from_reply(what, r)),
        }
    }

    /// One call of a JSON-protocol API: `target` is `<prefix>.<Operation>` (`AmazonSQS.SendMessage`), `version`
    /// `1.0` or `1.1`. The answer's body as JSON.
    pub fn json(
        &self,
        service: &str,
        target: &str,
        version: &str,
        body: &Value,
    ) -> Result<Value, Fault> {
        let what = format!("{service} {}", target.rsplit('.').next().unwrap_or(target));
        let text = body.to_string();
        let url = format!("{}/", self.url(service));
        let r = self.send(
            service,
            "POST",
            &url,
            vec![
                (
                    "content-type".into(),
                    format!("application/x-amz-json-{version}"),
                ),
                ("x-amz-target".into(), target.into()),
            ],
            Some(&text),
            json!({}),
        );
        Aws::answer(&what, &r).map(|a| a.json())
    }

    /// One call of a REST-JSON API (Lambda, Batch). `headers` are sent and signed.
    pub fn rest_json(
        &self,
        service: &str,
        what: &str,
        t: Target<'_>,
        body: Option<&Value>,
        headers: Vec<(String, String)>,
    ) -> Result<Answer, Fault> {
        let url = format!("{}{}", self.url(service), t.path);
        let text = body.map(Value::to_string);
        let mut h = headers;
        if text.is_some() {
            h.push(("content-type".into(), "application/json".into()));
        }
        let r = self.send(service, t.method, &url, h, text.as_deref(), json!({}));
        Aws::answer(what, &r)
    }

    /// One call of a Query-protocol API (STS, SNS, EC2, IAM): `Action` and `Version` plus `params` (already
    /// flattened: `Attributes.entry.1.key`). The answer as XML (`<ActionResponse>`).
    pub fn query(
        &self,
        service: &str,
        version: &str,
        action: &str,
        params: &[(String, String)],
    ) -> Result<xml::Element, Fault> {
        let what = format!("{service} {action}");
        let mut form = format!(
            "Action={}&Version={}",
            sigv4::encode(action, false),
            version
        );
        for (k, v) in params {
            form.push_str(&format!(
                "&{}={}",
                sigv4::encode(k, false),
                sigv4::encode(v, false)
            ));
        }
        let url = format!("{}/", self.url(service));
        let r = self.send(
            service,
            "POST",
            &url,
            vec![(
                "content-type".into(),
                "application/x-www-form-urlencoded; charset=utf-8".into(),
            )],
            Some(&form),
            json!({}),
        );
        Aws::answer(&what, &r)?.xml(&what)
    }

    /// The URL of an S3 object (or of the bucket when `key` is empty, or of S3 when `bucket` is too): AWS's
    /// virtual-hosted style, path style for a set address or a bucket name with dots.
    pub fn s3_url(&self, bucket: &str, key: &str) -> String {
        let key = sigv4::encode(key, true);
        if bucket.is_empty() {
            return format!("{}/", self.url("s3"));
        }
        if self.custom("s3") || bucket.contains('.') {
            return format!("{}/{bucket}/{key}", self.url("s3"));
        }
        let base = self.url("s3");
        let host = base.trim_start_matches("https://");
        format!("https://{bucket}.{host}/{key}")
    }

    /// One S3 call. `query` is already encoded (`list-type=2&prefix=a%2Fb`); `extra` adds the host's keys
    /// (`body_file`, `save_to`, `body_range`). `what` names it for the words (`S3 GetObject`).
    #[expect(clippy::too_many_arguments, reason = "an S3 call has this many parts")]
    pub fn s3(
        &self,
        what: &str,
        method: &str,
        bucket: &str,
        key: &str,
        query: &str,
        headers: Vec<(String, String)>,
        body: Option<&str>,
        extra: Value,
    ) -> Result<Answer, Fault> {
        let mut url = self.s3_url(bucket, key);
        if !query.is_empty() {
            url = format!("{url}?{query}");
        }
        let r = self.send("s3", method, &url, headers, body, extra);
        Aws::answer(what, &r)
    }
}

/// A list flattened the Query way: `prefix.member.1=a`, `prefix.member.2=b`.
pub fn members(prefix: &str, items: &[String]) -> Vec<(String, String)> {
    items
        .iter()
        .enumerate()
        .map(|(i, v)| (format!("{prefix}.member.{}", i + 1), v.clone()))
        .collect()
}

#[cfg(test)]
mod tests;
