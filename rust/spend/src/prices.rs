//! What a model call costs: USD per million tokens in and out, and whether the endpoint is paid at all.
//!
//! The order a price is found in ([`Prices::price`]):
//! 1. the user's own entry for the endpoint (`endpoints` in `<home>/prices.json`, keyed by the endpoint's id, its
//!    provider or its server): `paid: false` makes every call to it free; `input`/`output` set its price;
//! 2. the user's own entry for the model (`models`, a pattern with `*` matched against the model's id);
//! 3. a server on this computer or the local network (Ollama, LM Studio, `localhost`, private addresses): free;
//! 4. Fusion's default table ([`DEFAULTS`], labelled an estimate, dated [`DEFAULTS_AS_OF`]);
//! 5. otherwise the fallback price (`fallback`, $5 in and $25 out by default), marked estimated, so an unknown paid
//!    model still counts against budgets until the user gives its price.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// When the default table's prices were read from the providers' pages.
pub const DEFAULTS_AS_OF: &str = "2026-12-04";

/// Fusion's default prices (USD per million tokens, in and out), by the start of the model's id. The longest match
/// wins. Estimates: the providers change them; the user's own entries come first.
pub const DEFAULTS: &[(&str, f64, f64)] = &[
    // Anthropic (first-party API rates)
    ("claude-fable-5-2", 8.0, 40.0),
    ("claude-mythos-5-2", 8.0, 40.0),
    ("claude-fable-5", 10.0, 50.0),
    ("claude-mythos-5", 10.0, 50.0),
    ("claude-opus-5-5", 4.0, 20.0),
    ("claude-opus-5", 5.0, 25.0),
    ("claude-opus-4", 5.0, 25.0),
    ("claude-sonnet-5", 2.0, 10.0),
    ("claude-sonnet-4", 3.0, 15.0),
    ("claude-haiku-5", 0.10, 0.50),
    ("claude-haiku-4", 1.0, 5.0),
    // OpenAI
    ("gpt-5-nano", 0.05, 0.40),
    ("gpt-5-mini", 0.25, 2.0),
    ("gpt-5", 1.25, 10.0),
    ("gpt-4.1-nano", 0.10, 0.40),
    ("gpt-4.1-mini", 0.40, 1.60),
    ("gpt-4.1", 2.0, 8.0),
    ("gpt-4o-mini", 0.15, 0.60),
    ("gpt-4o", 2.50, 10.0),
    ("o4-mini", 1.10, 4.40),
    ("o3", 2.0, 8.0),
    // Google
    ("gemini-3.5-flash", 0.75, 4.50),
    ("gemini-3-flash", 0.50, 3.0),
    ("gemini-3-pro", 2.0, 12.0),
    ("gemini-3.1-pro", 2.0, 12.0),
    ("gemini-2.5-pro", 1.25, 10.0),
    ("gemini-2.5-flash-lite", 0.10, 0.40),
    ("gemini-2.5-flash", 0.30, 2.50),
    // DeepSeek (api.deepseek.com, read 2026-12-14; cache-miss input): the cheap model's default (ADR-123)
    ("deepseek-chat", 0.14, 0.28),
    ("deepseek-reasoner", 0.14, 0.28),
    ("deepseek-v4-flash", 0.14, 0.28),
    ("deepseek-v4-pro", 1.74, 3.48),
];

/// What one model call is made to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// `main` (Settings › AI), an Ask endpoint's id, or the provider a node names itself.
    pub endpoint: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
}

impl Target {
    pub fn new(endpoint: &str, provider: &str, base_url: &str, model: &str) -> Target {
        Target {
            endpoint: endpoint.to_string(),
            provider: provider.to_string(),
            base_url: base_url.to_string(),
            model: model.to_string(),
        }
    }
}

/// A price found for a call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Price {
    /// USD per million tokens in.
    pub input: f64,
    /// USD per million tokens out.
    pub output: f64,
    /// Counts against budgets.
    pub paid: bool,
    /// Where it came from: `endpoint`, `model`, `local`, `table` or `fallback`.
    pub from: String,
    /// Not the user's own price nor a free server: an estimate.
    pub estimated: bool,
}

impl Price {
    pub fn free(from: &str) -> Price {
        Price {
            input: 0.0,
            output: 0.0,
            paid: false,
            from: from.into(),
            estimated: false,
        }
    }

    /// USD for these tokens (0 when free).
    pub fn usd(&self, tokens_in: u64, tokens_out: u64) -> f64 {
        if !self.paid {
            return 0.0;
        }
        (tokens_in as f64 * self.input + tokens_out as f64 * self.output) / 1_000_000.0
    }
}

/// The user's entry for an endpoint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EndpointPrice {
    /// false: free (a subscription, a free tier, the user's own server); left out: decided by the price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<f64>,
}

/// The user's entry for a model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelPrice {
    /// The model's id, `*` for any run of characters (`gpt-5*`, `*/claude-sonnet-5-5`).
    #[serde(rename = "match")]
    pub pattern: String,
    pub input: f64,
    pub output: f64,
    #[serde(default = "yes")]
    pub paid: bool,
}

fn yes() -> bool {
    true
}

/// `<home>/prices.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prices {
    #[serde(default)]
    pub endpoints: BTreeMap<String, EndpointPrice>,
    #[serde(default)]
    pub models: Vec<ModelPrice>,
    /// USD per million tokens [in, out] for a paid model nobody priced; null: such calls cost 0 (not counted).
    #[serde(default = "fallback")]
    pub fallback: Option<[f64; 2]>,
    /// What other external services cost, per unit (ADR-112): the user's own entries, before [`SERVICE_DEFAULTS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServicePrice>,
}

/// The user's price for an external service other than a model (ADR-112): `http:api.example.com`,
/// `aws:s3:PutObject`, `machine:runpod:*`, matched with `*`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServicePrice {
    #[serde(rename = "match")]
    pub pattern: String,
    /// `request`, `hour`, `gb`, `minute` or `character`.
    pub unit: String,
    /// USD per one of `unit`.
    pub usd: f64,
}

/// Fusion's default prices for other services (ADR-112), as (pattern, unit, USD per unit): estimates read from the
/// providers' public price pages on [`SERVICE_DEFAULTS_AS_OF`] (us-east-1 for AWS). The user's entries come first;
/// a caller that knows its own price (a machine's quote, a provider's bill) passes it and this table isn't used.
pub const SERVICE_DEFAULTS: &[(&str, &str, f64)] = &[
    // S3 Standard: $0.005 per 1,000 PUT/COPY/POST/LIST, $0.0004 per 1,000 GET, $0.09 per GB out to the internet
    ("aws:s3:PutObject", "request", 0.000_005),
    ("aws:s3:CopyObject", "request", 0.000_005),
    ("aws:s3:UploadPart", "request", 0.000_005),
    ("aws:s3:CreateMultipartUpload", "request", 0.000_005),
    ("aws:s3:CompleteMultipartUpload", "request", 0.000_005),
    ("aws:s3:List*", "request", 0.000_005),
    ("aws:s3:GetObject", "request", 0.000_000_4),
    ("aws:s3:HeadObject", "request", 0.000_000_4),
    ("aws:s3:transfer-out", "gb", 0.09),
    // Lambda: $0.20 per million requests (compute is billed per GB-second: callers pass it as their own price)
    ("aws:lambda:Invoke", "request", 0.000_000_2),
    // SQS standard: $0.40 per million requests; SNS: $0.50 per million publishes
    ("aws:sqs:*", "request", 0.000_000_4),
    ("aws:sns:Publish", "request", 0.000_000_5),
    // Step Functions standard: $0.025 per 1,000 state transitions
    ("aws:states:StartExecution", "request", 0.000_025),
    // DynamoDB on demand: $0.625 per million writes, $0.125 per million reads
    ("aws:dynamodb:PutItem", "request", 0.000_000_625),
    ("aws:dynamodb:UpdateItem", "request", 0.000_000_625),
    ("aws:dynamodb:DeleteItem", "request", 0.000_000_625),
    ("aws:dynamodb:BatchWriteItem", "request", 0.000_000_625),
    ("aws:dynamodb:GetItem", "request", 0.000_000_125),
    ("aws:dynamodb:Query", "request", 0.000_000_125),
    ("aws:dynamodb:Scan", "request", 0.000_000_125),
];

/// When [`SERVICE_DEFAULTS`] was read.
pub const SERVICE_DEFAULTS_AS_OF: &str = "2026-12-14";

fn fallback() -> Option<[f64; 2]> {
    Some([5.0, 25.0])
}

impl Default for Prices {
    fn default() -> Prices {
        Prices {
            endpoints: BTreeMap::new(),
            models: Vec::new(),
            fallback: fallback(),
            services: Vec::new(),
        }
    }
}

/// Whether `pattern` (with `*`) matches `text`, case aside.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p = pattern.to_lowercase();
    let t = text.to_lowercase();
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let mut at = 0;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !t.starts_with(part) {
                return false;
            }
            at = part.len();
        } else if i == parts.len() - 1 {
            return t.len() >= at + part.len() && t[at..].ends_with(part);
        } else {
            match t[at..].find(part) {
                Some(k) => at += k + part.len(),
                None => return false,
            }
        }
    }
    true
}

/// Whether a server is on this computer or the local network (its calls cost nothing).
pub fn is_local(provider: &str, base_url: &str) -> bool {
    if base_url.trim().is_empty() {
        return matches!(provider, "ollama" | "lmstudio" | "fusion");
    }
    let rest = base_url
        .split("://")
        .nth(1)
        .unwrap_or(base_url)
        .split('/')
        .next()
        .unwrap_or("");
    // the host, without user info or port ([::1]:8080 keeps its brackets' inside)
    let host = rest.rsplit('@').next().unwrap_or(rest);
    let host = if let Some(h) = host.strip_prefix('[') {
        h.split(']').next().unwrap_or(h)
    } else {
        host.split(':').next().unwrap_or(host)
    }
    .to_lowercase();
    if host == "localhost" || host.ends_with(".local") || host == "::1" || host == "0.0.0.0" {
        return true;
    }
    let octets: Vec<u8> = host.split('.').filter_map(|o| o.parse().ok()).collect();
    if octets.len() == 4 {
        return octets[0] == 127
            || octets[0] == 10
            || (octets[0] == 192 && octets[1] == 168)
            || (octets[0] == 172 && (16..=31).contains(&octets[1]))
            || (octets[0] == 100 && (64..=127).contains(&octets[1]));
    }
    false
}

/// The model's id as the default table knows it: lower case, without a router's `vendor/` or Bedrock's `vendor.`
/// in front.
pub fn bare_model(model: &str) -> String {
    let m = model.trim().to_lowercase();
    let m = m.rsplit('/').next().unwrap_or(&m).to_string();
    for vendor in [
        "anthropic.",
        "us.anthropic.",
        "global.anthropic.",
        "eu.anthropic.",
    ] {
        if let Some(rest) = m.strip_prefix(vendor) {
            return rest.to_string();
        }
    }
    m
}

/// The default table's price for a model (longest matching start).
pub fn default_price(model: &str) -> Option<(f64, f64)> {
    let m = bare_model(model);
    DEFAULTS
        .iter()
        .filter(|(p, _, _)| m.starts_with(p))
        .max_by_key(|(p, _, _)| p.len())
        .map(|&(_, i, o)| (i, o))
}

impl Prices {
    /// The price of a call to `t` (module docs: the order).
    pub fn price(&self, t: &Target) -> Price {
        let entry = [&t.endpoint, &t.provider]
            .into_iter()
            .chain(std::iter::once(&t.base_url))
            .filter(|k| !k.is_empty())
            .find_map(|k| self.endpoints.get(k.as_str()));
        if let Some(e) = entry {
            if e.paid == Some(false) {
                return Price::free("endpoint");
            }
            if e.input.is_some() || e.output.is_some() {
                return Price {
                    input: e.input.unwrap_or(0.0),
                    output: e.output.unwrap_or(0.0),
                    paid: true,
                    from: "endpoint".into(),
                    estimated: false,
                };
            }
        }
        let paid_said = entry.and_then(|e| e.paid) == Some(true);
        let with_provider = format!("{}/{}", t.provider, t.model);
        if let Some(m) = self
            .models
            .iter()
            .find(|m| glob(&m.pattern, &t.model) || glob(&m.pattern, &with_provider))
        {
            return Price {
                input: m.input,
                output: m.output,
                paid: m.paid,
                from: "model".into(),
                estimated: false,
            };
        }
        if !paid_said && is_local(&t.provider, &t.base_url) {
            return Price::free("local");
        }
        if let Some((i, o)) = default_price(&t.model) {
            return Price {
                input: i,
                output: o,
                paid: true,
                from: "table".into(),
                estimated: true,
            };
        }
        match self.fallback {
            Some([i, o]) => Price {
                input: i,
                output: o,
                paid: true,
                from: "fallback".into(),
                estimated: true,
            },
            None => Price {
                input: 0.0,
                output: 0.0,
                paid: true,
                from: "fallback".into(),
                estimated: true,
            },
        }
    }
}
