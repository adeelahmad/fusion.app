//! The Cloudflare v4 API calls the named tunnel needs, behind a trait so tests use a fake: the zone of the
//! user's domain, the tunnel (made or found again), its ingress and its DNS record. The real one is the
//! `cloudflare` crate's client; its request types are used as they are, and the answers are read leniently (only
//! the fields used here), so a field Cloudflare adds or drops doesn't break the set-up.

use std::fmt::Debug;
use std::marker::PhantomData;

use async_trait::async_trait;
use cloudflare::endpoints::cfd_tunnel::{ConfigurationSrc, create_tunnel};
use cloudflare::endpoints::dns::dns::{CreateDnsRecordParams, DnsContent, UpdateDnsRecordParams};
use cloudflare::framework::Environment;
use cloudflare::framework::auth::Credentials;
use cloudflare::framework::client::ClientConfig;
use cloudflare::framework::client::async_api::Client;
use cloudflare::framework::endpoint::spec::EndpointSpec;
use cloudflare::framework::endpoint::{Method, RequestBody};
use cloudflare::framework::response::{ApiFailure, ApiResult, ApiSuccess};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TunnelInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DnsRecord {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub proxied: bool,
}

/// What the named tunnel's set-up asks of Cloudflare.
#[async_trait]
pub trait Cloudflare: Send + Sync {
    /// The id of the zone (the domain) named so.
    async fn zone_id(&self, zone: &str) -> Result<String, String>;
    /// The account's tunnels with this name that aren't deleted.
    async fn tunnels(&self, account: &str, name: &str) -> Result<Vec<TunnelInfo>, String>;
    /// A new tunnel whose ingress Cloudflare keeps (config_src cloudflare).
    async fn create_tunnel(
        &self,
        account: &str,
        name: &str,
        secret: &[u8],
    ) -> Result<TunnelInfo, String>;
    /// The tunnel's token (what `cloudflared tunnel run --token` takes; its secret is in it).
    async fn tunnel_token(&self, account: &str, tunnel_id: &str) -> Result<String, String>;
    /// The tunnel's ingress rules, all of them at once.
    async fn put_ingress(
        &self,
        account: &str,
        tunnel_id: &str,
        ingress: &Value,
    ) -> Result<(), String>;
    /// The zone's records with this exact name.
    async fn dns_records(&self, zone_id: &str, name: &str) -> Result<Vec<DnsRecord>, String>;
    async fn create_cname(&self, zone_id: &str, name: &str, target: &str) -> Result<(), String>;
    async fn update_cname(
        &self,
        zone_id: &str,
        record_id: &str,
        name: &str,
        target: &str,
    ) -> Result<(), String>;
}

/// A list in an answer (`result: [...]`).
#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct Rows<T>(Vec<T>);
impl<T: DeserializeOwned + Debug> ApiResult for Rows<T> {}

/// A text answer (`result: "..."`).
#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct Text(String);
impl ApiResult for Text {}

/// An answer whose fields aren't needed.
#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct Any(#[expect(dead_code, reason = "read only to check that the answer is JSON")] Value);
impl ApiResult for Any {}

#[derive(Debug, Deserialize)]
struct Zone {
    id: String,
}

impl ApiResult for TunnelInfo {}

/// One call: the method, the path under /client/v4/, the query and the JSON body; the answer's `result` as `T`.
#[derive(Debug)]
struct Call<T> {
    method: Method,
    path: String,
    query: Option<String>,
    body: Option<String>,
    answer: PhantomData<fn() -> T>,
}

impl<T> Call<T> {
    fn new(method: Method, path: String) -> Call<T> {
        Call {
            method,
            path,
            query: None,
            body: None,
            answer: PhantomData,
        }
    }

    fn query(mut self, pairs: &[(&str, &str)]) -> Call<T> {
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.extend_pairs(pairs);
        self.query = Some(q.finish());
        self
    }

    fn body<B: serde::Serialize>(mut self, body: &B) -> Result<Call<T>, String> {
        self.body = Some(serde_json::to_string(body).map_err(|e| e.to_string())?);
        Ok(self)
    }
}

impl<T: ApiResult> EndpointSpec for Call<T> {
    type JsonResponse = T;
    type ResponseType = ApiSuccess<T>;

    fn method(&self) -> Method {
        self.method.clone()
    }

    fn path(&self) -> String {
        self.path.clone()
    }

    fn query(&self) -> Option<String> {
        self.query.clone()
    }

    fn body(&self) -> Option<RequestBody<'_>> {
        self.body.clone().map(RequestBody::Json)
    }
}

/// Cloudflare's words for what went wrong.
fn said(e: &ApiFailure) -> String {
    match e {
        ApiFailure::Error(status, errors) => {
            let messages: Vec<String> = errors
                .errors
                .iter()
                .map(|e| format!("{} (code {})", e.message, e.code))
                .collect();
            if messages.is_empty() {
                format!("Cloudflare answered {status}")
            } else {
                format!("Cloudflare: {}", messages.join("; "))
            }
        }
        ApiFailure::Invalid(e) => format!("Cloudflare can't be reached or answered oddly: {e}"),
    }
}

/// The real API, with the user's API token.
pub struct CloudflareClient {
    client: Client,
}

impl CloudflareClient {
    /// `base`: another address than api.cloudflare.com/client/v4/ (a stand-in, for tests).
    pub fn new(api_token: &str, base: Option<&str>) -> Result<CloudflareClient, String> {
        let environment = match base {
            Some(b) => Environment::Custom(format!("{}/", b.trim_end_matches('/'))),
            None => Environment::Production,
        };
        let client = Client::new(
            Credentials::UserAuthToken {
                token: api_token.trim().to_string(),
            },
            ClientConfig::default(),
            environment,
        )
        .map_err(|e| format!("a client for Cloudflare's API: {e}"))?;
        Ok(CloudflareClient { client })
    }

    async fn call<T: ApiResult + Send + Sync>(&self, call: Call<T>) -> Result<T, String> {
        self.client
            .request(&call)
            .await
            .map(|a| a.result)
            .map_err(|e| said(&e))
    }
}

/// A CNAME to the tunnel, through Cloudflare's proxy (ttl 1: automatic).
fn cname(target: &str) -> (Option<u32>, Option<bool>, DnsContent) {
    (
        Some(1),
        Some(true),
        DnsContent::CNAME {
            content: target.to_string(),
        },
    )
}

#[async_trait]
impl Cloudflare for CloudflareClient {
    async fn zone_id(&self, zone: &str) -> Result<String, String> {
        let zones: Rows<Zone> = self
            .call(Call::new(Method::GET, "zones".into()).query(&[("name", zone)]))
            .await?;
        zones
            .0
            .into_iter()
            .next()
            .map(|z| z.id)
            .ok_or_else(|| format!("Cloudflare has no domain {zone} that this API token can see"))
    }

    async fn tunnels(&self, account: &str, name: &str) -> Result<Vec<TunnelInfo>, String> {
        let call = Call::new(Method::GET, format!("accounts/{account}/cfd_tunnel"))
            .query(&[("name", name), ("is_deleted", "false")]);
        let rows: Rows<TunnelInfo> = self.call(call).await?;
        Ok(rows.0.into_iter().filter(|t| t.name == name).collect())
    }

    async fn create_tunnel(
        &self,
        account: &str,
        name: &str,
        secret: &[u8],
    ) -> Result<TunnelInfo, String> {
        let secret = secret.to_vec();
        let params = create_tunnel::Params {
            name,
            tunnel_secret: &secret,
            config_src: &ConfigurationSrc::Cloudflare,
            metadata: None,
        };
        self.call(Call::new(Method::POST, format!("accounts/{account}/cfd_tunnel")).body(&params)?)
            .await
    }

    async fn tunnel_token(&self, account: &str, tunnel_id: &str) -> Result<String, String> {
        let token: Text = self
            .call(Call::new(
                Method::GET,
                format!("accounts/{account}/cfd_tunnel/{tunnel_id}/token"),
            ))
            .await?;
        Ok(token.0)
    }

    async fn put_ingress(
        &self,
        account: &str,
        tunnel_id: &str,
        ingress: &Value,
    ) -> Result<(), String> {
        let call = Call::<Any>::new(
            Method::PUT,
            format!("accounts/{account}/cfd_tunnel/{tunnel_id}/configurations"),
        )
        .body(&serde_json::json!({"config": {"ingress": ingress}}))?;
        self.call(call).await.map(|_| ())
    }

    async fn dns_records(&self, zone_id: &str, name: &str) -> Result<Vec<DnsRecord>, String> {
        let call =
            Call::new(Method::GET, format!("zones/{zone_id}/dns_records")).query(&[("name", name)]);
        let rows: Rows<DnsRecord> = self.call(call).await?;
        Ok(rows.0)
    }

    async fn create_cname(&self, zone_id: &str, name: &str, target: &str) -> Result<(), String> {
        let (ttl, proxied, content) = cname(target);
        let params = CreateDnsRecordParams {
            ttl,
            priority: None,
            proxied,
            name,
            content,
        };
        let call =
            Call::<Any>::new(Method::POST, format!("zones/{zone_id}/dns_records")).body(&params)?;
        self.call(call).await.map(|_| ())
    }

    async fn update_cname(
        &self,
        zone_id: &str,
        record_id: &str,
        name: &str,
        target: &str,
    ) -> Result<(), String> {
        let (ttl, proxied, content) = cname(target);
        let params = UpdateDnsRecordParams {
            ttl,
            proxied,
            name,
            content,
        };
        let call = Call::<Any>::new(
            Method::PUT,
            format!("zones/{zone_id}/dns_records/{record_id}"),
        )
        .body(&params)?;
        self.call(call).await.map(|_| ())
    }
}
