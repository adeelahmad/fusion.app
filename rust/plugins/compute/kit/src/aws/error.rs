//! AWS's errors read from any of its protocols and sorted into Fusion's failure classes, with what to do.
//!
//! - throttling (`Throttling`, `SlowDown`, `TooManyRequestsException`, HTTP 429...) → rate limited: the engine
//!   waits and tries again;
//! - AWS's own trouble (5xx, `InternalError`, `ServiceUnavailable`, a call that never got an answer) →
//!   transient: tried again;
//! - everything else (keys, permissions, a bucket or function that isn't there, a bad request) → permanent,
//!   with a hint that says what to check.

use serde_json::{Value, json};

use super::xml;

/// How a failed call should be treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Try again soon (AWS's own trouble, or no answer).
    Transient,
    /// AWS asked to slow down: try again after this many seconds.
    RateLimited(u64),
    /// Trying again won't help until something is changed.
    Permanent,
}

/// A failed AWS call.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub class: Class,
    /// AWS's error code (`AccessDenied`, `NoSuchKey`), or `""` when there was no answer.
    pub code: String,
    /// AWS's own message, or the host's error.
    pub message: String,
    /// The HTTP status (0: no answer).
    pub status: u64,
    /// What the owner should check, in words (may be empty).
    pub hint: String,
    /// What was being done (`S3 GetObject`), for the message.
    pub what: String,
}

/// Seconds waited after a throttle when AWS doesn't say.
pub const THROTTLE_WAIT_S: u64 = 10;

const THROTTLED: [&str; 14] = [
    "Throttling",
    "ThrottlingException",
    "ThrottledException",
    "RequestThrottled",
    "RequestThrottledException",
    "RequestLimitExceeded",
    "TooManyRequestsException",
    "ProvisionedThroughputExceededException",
    "TransactionInProgressException",
    "SlowDown",
    "BandwidthLimitExceeded",
    "EC2ThrottledException",
    "PriorRequestNotComplete",
    "LimitExceededException",
];

const TRANSIENT: [&str; 10] = [
    "InternalError",
    "InternalFailure",
    "InternalServerError",
    "InternalServerException",
    "ServiceUnavailable",
    "ServiceUnavailableException",
    "ServiceException",
    "RequestTimeout",
    "RequestTimeoutException",
    "IDPCommunicationError",
];

impl Fault {
    /// A fault with no answer from AWS (the host couldn't send the call, or refused the host).
    pub fn unsent(what: &str, error: &str, refused: bool) -> Fault {
        Fault {
            class: if refused {
                Class::Permanent
            } else {
                Class::Transient
            },
            code: String::new(),
            message: error.to_string(),
            status: 0,
            hint: if refused {
                "the address isn't one the plugin may reach: use AWS's own, or localhost for an emulator".into()
            } else {
                String::new()
            },
            what: what.to_string(),
        }
    }

    /// A fault the plugin found itself (a missing setting, a bad param): permanent, with what to do.
    pub fn setup(what: &str, message: impl Into<String>) -> Fault {
        Fault {
            class: Class::Permanent,
            code: "FusionSetup".into(),
            message: message.into(),
            status: 0,
            hint: String::new(),
            what: what.to_string(),
        }
    }

    /// The fault in a host reply that wasn't a success (`what`: what was being done).
    pub fn from_reply(what: &str, r: &Value) -> Fault {
        if let Some(e) = r["error"].as_str() {
            return Fault::unsent(what, e, r["refused"] == true);
        }
        let status = r["status"].as_u64().unwrap_or(0);
        let body = r["body"].as_str().unwrap_or("");
        let header = |name: &str| r["headers"][name].as_str().unwrap_or("").trim().to_string();
        let (mut code, message) = read_body(body);
        if code.is_empty() {
            // REST-JSON services put the type in a header; S3's HEAD answers have no body at all
            code = header("x-amzn-errortype");
        }
        let code = strip_code(&std::mem::take(&mut code));
        let code = if code.is_empty() {
            status_code(status).to_string()
        } else {
            code
        };
        let retry_after = header("retry-after").parse::<u64>().ok();
        let class = classify(status, &code, retry_after);
        let hint = hint_for(&code, status);
        Fault {
            class,
            code,
            message,
            status,
            hint,
            what: what.to_string(),
        }
    }

    /// The fault in words: what was being done, AWS's code and message, and what to check.
    pub fn words(&self) -> String {
        let mut s = format!("{}: ", self.what);
        match (self.status, self.code.as_str()) {
            (0, "") | (0, "FusionSetup") => s.push_str(&self.message),
            (st, code) => {
                s.push_str(&format!("AWS answered {code}"));
                if st != 0 {
                    s.push_str(&format!(" (HTTP {st})"));
                }
                if !self.message.is_empty() {
                    s.push_str(&format!(": {}", self.message));
                }
            }
        }
        if !self.hint.is_empty() {
            s.push_str(&format!(" ({})", self.hint));
        }
        s
    }

    /// The node's reply for this fault: `{"error", "retry", "retry_after_s"}`.
    pub fn reply(&self) -> Value {
        match self.class {
            Class::Permanent => json!({"error": self.words()}),
            Class::Transient => json!({"error": self.words(), "retry": true}),
            Class::RateLimited(s) => {
                json!({"error": self.words(), "retry": true, "retry_after_s": s})
            }
        }
    }

    /// Whether AWS said the thing isn't there (a missing key, bucket, function, queue...).
    pub fn not_found(&self) -> bool {
        self.status == 404
            || matches!(
                self.code.as_str(),
                "NoSuchKey"
                    | "NoSuchBucket"
                    | "NotFound"
                    | "ResourceNotFoundException"
                    | "NoSuchEntity"
                    | "AWS.SimpleQueueService.NonExistentQueue"
                    | "QueueDoesNotExist"
                    | "ExecutionDoesNotExist"
                    | "StateMachineDoesNotExist"
            )
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words())
    }
}

/// AWS's code and message from an error body in any of its protocols (JSON, REST-XML, Query XML).
fn read_body(body: &str) -> (String, String) {
    let t = body.trim_start();
    if t.starts_with('{') {
        let v: Value = serde_json::from_str(t).unwrap_or(Value::Null);
        let code = ["__type", "code", "Code", "errorType"]
            .iter()
            .find_map(|k| v[*k].as_str())
            .unwrap_or("");
        let message = ["message", "Message", "errorMessage"]
            .iter()
            .find_map(|k| v[*k].as_str())
            .unwrap_or("");
        return (code.to_string(), message.to_string());
    }
    if t.starts_with('<') {
        if let Ok(e) = xml::parse(t) {
            // S3: <Error><Code>; Query: <ErrorResponse><Error><Code>; EC2: <Response><Errors><Error><Code>
            let err = if e.name == "Error" {
                Some(&e)
            } else {
                e.find("Error")
            };
            if let Some(err) = err {
                return (
                    err.text_at(&["Code"]).unwrap_or("").to_string(),
                    err.text_at(&["Message"]).unwrap_or("").to_string(),
                );
            }
        }
        return (String::new(), String::new());
    }
    (String::new(), t.chars().take(300).collect())
}

/// `com.amazonaws.sqs#QueueDoesNotExist` or `ThrottlingException:http://...` → the bare code.
fn strip_code(code: &str) -> String {
    let c = code.rsplit_once('#').map_or(code, |(_, c)| c);
    let c = c.split_once(':').map_or(c, |(c, _)| c);
    c.trim().to_string()
}

fn status_code(status: u64) -> &'static str {
    match status {
        400 => "BadRequest",
        401 | 403 => "AccessDenied",
        404 => "NotFound",
        409 => "Conflict",
        412 => "PreconditionFailed",
        429 => "TooManyRequestsException",
        301 | 307 => "PermanentRedirect",
        s if s >= 500 => "InternalError",
        _ => "Unknown",
    }
}

fn classify(status: u64, code: &str, retry_after: Option<u64>) -> Class {
    if status == 429 || THROTTLED.contains(&code) {
        return Class::RateLimited(retry_after.unwrap_or(THROTTLE_WAIT_S).clamp(1, 3600));
    }
    if status >= 500 || TRANSIENT.contains(&code) {
        return Class::Transient;
    }
    Class::Permanent
}

fn hint_for(code: &str, status: u64) -> String {
    let h = match code {
        "InvalidClientTokenId"
        | "InvalidAccessKeyId"
        | "UnrecognizedClientException"
        | "AuthFailure" => "check the access key id in Settings › Plugins › AWS",
        "SignatureDoesNotMatch" | "IncompleteSignature" => {
            "check the secret access key in Settings › Plugins › AWS"
        }
        "ExpiredToken" | "ExpiredTokenException" | "TokenRefreshRequired" => {
            "the session token has expired: set fresh keys, or a role to assume, in Settings › Plugins › AWS"
        }
        "RequestExpired" | "RequestTimeTooSkewed" => "check this computer's clock",
        "AccessDenied"
        | "AccessDeniedException"
        | "UnauthorizedOperation"
        | "Forbidden"
        | "MissingAuthenticationToken"
        | "AuthorizationError"
        | "UnauthorizedException" => {
            "the key or role isn't allowed to do this: check its IAM policy (the node's doc lists what it needs)"
        }
        "NoSuchBucket" => "check the bucket's name and region",
        "NoSuchKey" | "NotFound" => "check the key or name",
        "PermanentRedirect"
        | "AuthorizationHeaderMalformed"
        | "IllegalLocationConstraintException" => {
            "the bucket is in another region: set that region"
        }
        "ResourceNotFoundException"
        | "QueueDoesNotExist"
        | "AWS.SimpleQueueService.NonExistentQueue"
        | "StateMachineDoesNotExist"
        | "NoSuchEntity" => "check the name or ARN, and that it is in this region",
        "ValidationException"
        | "ValidationError"
        | "InvalidParameterValue"
        | "InvalidParameterException"
        | "InvalidParameterCombination"
        | "InvalidRequest"
        | "InvalidArgument"
        | "MissingParameter"
        | "SerializationException"
        | "BadRequest" => "check the node's params",
        "OptInRequired" | "SubscriptionRequiredException" => {
            "the account hasn't turned this service on in this region"
        }
        _ if status == 429 => "",
        _ => "",
    };
    h.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: u64, body: &str) -> Value {
        json!({"status": status, "headers": {}, "body": body})
    }

    #[test]
    fn reads_every_protocol() {
        let s3 = Fault::from_reply(
            "S3 GetObject",
            &reply(
                404,
                "<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code><Message>The specified key does not exist.</Message></Error>",
            ),
        );
        assert_eq!(
            (s3.code.as_str(), s3.class, s3.not_found()),
            ("NoSuchKey", Class::Permanent, true)
        );
        assert!(s3.words().contains("check the key"), "{}", s3.words());

        let q = Fault::from_reply(
            "SNS Publish",
            &reply(
                400,
                "<ErrorResponse><Error><Type>Sender</Type><Code>Throttling</Code><Message>Rate exceeded</Message></Error></ErrorResponse>",
            ),
        );
        assert_eq!(q.class, Class::RateLimited(THROTTLE_WAIT_S));

        let ec2 = Fault::from_reply(
            "EC2 RunInstances",
            &reply(
                403,
                "<Response><Errors><Error><Code>UnauthorizedOperation</Code><Message>no</Message></Error></Errors></Response>",
            ),
        );
        assert_eq!(ec2.code, "UnauthorizedOperation");
        assert!(ec2.hint.contains("IAM policy"));

        let json = Fault::from_reply(
            "SQS SendMessage",
            &reply(
                400,
                r#"{"__type":"com.amazonaws.sqs#QueueDoesNotExist","message":"The specified queue does not exist."}"#,
            ),
        );
        assert_eq!(json.code, "QueueDoesNotExist");
        assert!(json.not_found());

        let rest = Fault::from_reply(
            "Lambda Invoke",
            &json!({"status": 429, "headers": {"x-amzn-errortype": "TooManyRequestsException:http://internal", "retry-after": "3"}, "body": "{\"Message\":\"Rate exceeded\"}"}),
        );
        assert_eq!(rest.code, "TooManyRequestsException");
        assert_eq!(rest.class, Class::RateLimited(3));
        assert_eq!(rest.message, "Rate exceeded");
    }

    #[test]
    fn sorts_by_status_when_there_is_no_body() {
        let head = Fault::from_reply("S3 HeadObject", &reply(404, ""));
        assert_eq!(
            (head.code.as_str(), head.class),
            ("NotFound", Class::Permanent)
        );
        let busy = Fault::from_reply("x", &reply(503, ""));
        assert_eq!(busy.class, Class::Transient);
        let denied = Fault::from_reply("x", &reply(403, ""));
        assert_eq!(denied.code, "AccessDenied");
    }

    #[test]
    fn unsent_and_refused() {
        let f = Fault::from_reply("x", &json!({"status": 0, "error": "timed out"}));
        assert_eq!(f.class, Class::Transient);
        assert_eq!(f.reply(), json!({"error": "x: timed out", "retry": true}));
        let r = Fault::from_reply(
            "x",
            &json!({"status": 0, "error": "not declared", "refused": true}),
        );
        assert_eq!(r.class, Class::Permanent);
        assert!(r.reply()["retry"].is_null());
    }

    #[test]
    fn replies_carry_the_wait() {
        let f = Fault::from_reply(
            "x",
            &reply(400, r#"{"__type":"ThrottlingException","message":"slow"}"#),
        );
        assert_eq!(
            f.reply(),
            json!({"error": "x: AWS answered ThrottlingException (HTTP 400): slow", "retry": true, "retry_after_s": 10})
        );
        assert_eq!(
            Fault::setup("S3 get", "the param `bucket` is missing").words(),
            "S3 get: the param `bucket` is missing"
        );
    }
}
