//! What the node does with a job (see main.rs).
//!
//! Azure, as documented (read 2026-12-07): client-credentials tokens from
//! `login.microsoftonline.com/{tenant}/oauth2/v2.0/token` (scope `https://management.azure.com/.default`, and
//! `https://storage.azure.com/.default` for blobs); jobs at `…/workspaces/{ws}/jobs/{id}` (PUT a `Command` job,
//! GET its `properties.status`: NotStarted, Starting, Preparing, Queued, Running, Finalizing, CancelRequested,
//! Completed, Failed, Canceled, NotResponding, Paused, Unknown; POST `…/cancel`); Put Blob up to 5000 MiB in one
//! call, else Put Block and Put Block List (blocks up to 4000 MiB, 50 000 of them); the Retail Prices API
//! (`prices.azure.com/api/retail/prices`, no key) for a VM size's list price.

use fusion_compute_kit::job::{self, fail, need, pending, setting, step};
use fusion_compute_kit::net::{self, status, why};
use fusion_compute_kit::sigv4::encode;
use serde_json::{Value, json};

const LOGIN: &str = "https://login.microsoftonline.com";
const MANAGEMENT: &str = "https://management.azure.com";
const PRICES: &str = "https://prices.azure.com/api/retail/prices";
const STORAGE_VERSION: &str = "2023-11-03";
/// Up to this, one Put Blob.
pub const SINGLE_MAX: u64 = 5000 << 20;
/// A block of a bigger blob.
pub const BLOCK: u64 = 512 << 20;
const MAX_BLOCKS: u64 = 50_000;

struct Ctx<'a> {
    tenant: &'a str,
    client: &'a str,
    secret: &'a str,
    /// `…/providers/Microsoft.MachineLearningServices/workspaces/{ws}`
    workspace: String,
    api_version: String,
    datastore: &'a str,
    run: String,
}

/// The storage a datastore names: `https://{account}.blob.{suffix}/{container}`.
struct Store {
    base: String,
    token: String,
}

impl Ctx<'_> {
    fn token(&self, scope: &str) -> Result<String, String> {
        let body = format!(
            "grant_type=client_credentials&client_id={}&client_secret={}&scope={}",
            encode(self.client, false),
            encode(self.secret, false),
            encode(scope, false)
        );
        let r = net::call(&json!({
            "method": "POST",
            "url": format!("{LOGIN}/{}/oauth2/v2.0/token", self.tenant),
            "headers": {"content-type": "application/x-www-form-urlencoded", "accept": "application/json"},
            "body": body,
        }));
        net::body_json(&r)["access_token"]
            .as_str()
            .filter(|_| status(&r) == 200)
            .map(str::to_string)
            .ok_or_else(|| {
                let b = net::body_json(&r);
                match b["error_description"].as_str() {
                    Some(d) => format!("signing in to Azure: {}", d.lines().next().unwrap_or(d)),
                    None => why("signing in to Azure", &r),
                }
            })
    }

    fn arm(&self, token: &str, method: &str, path: &str, body: Option<Value>) -> Value {
        let sep = if path.contains('?') { '&' } else { '?' };
        let mut req = json!({"method": method,
            "url": format!("{}{path}{sep}api-version={}", self.workspace, self.api_version),
            "headers": {"authorization": format!("Bearer {token}"), "accept": "application/json"}});
        if let Some(b) = body {
            req["headers"]["content-type"] = json!("application/json");
            req["body"] = json!(b.to_string());
        }
        net::call(&req)
    }

    /// The datastore's container, and a token for it.
    fn store(&self, arm_token: &str) -> Result<Store, String> {
        let r = self.arm(
            arm_token,
            "GET",
            &format!("/datastores/{}", self.datastore),
            None,
        );
        if status(&r) / 100 != 2 {
            return Err(why(
                &format!("looking up the datastore `{}`", self.datastore),
                &r,
            ));
        }
        let p = &net::body_json(&r)["properties"];
        let (Some(account), Some(container)) =
            (p["accountName"].as_str(), p["containerName"].as_str())
        else {
            return Err(format!(
                "the datastore `{}` isn't a blob container (set a blob datastore in Settings › Plugins)",
                self.datastore
            ));
        };
        let suffix = p["endpoint"].as_str().unwrap_or("core.windows.net");
        Ok(Store {
            base: format!("https://{account}.blob.{suffix}/{container}"),
            token: self.token("https://storage.azure.com/.default")?,
        })
    }

    fn blob(&self, s: &Store, method: &str, key: &str, query: &str, extra: Value) -> Value {
        let mut url = format!(
            "{}/{}",
            s.base,
            encode(&format!("{}/{key}", self.run), true)
        );
        if !query.is_empty() {
            url = format!("{url}?{query}");
        }
        let mut req = json!({"method": method, "url": url, "headers": {
            "authorization": format!("Bearer {}", s.token),
            "x-ms-version": STORAGE_VERSION,
            "x-ms-date": http_date(job::now() as u64),
        }});
        if let (Some(r), Some(e)) = (req.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                if k == "headers" {
                    if let (Some(h), Some(more)) = (r["headers"].as_object_mut(), v.as_object()) {
                        h.extend(more.clone());
                    }
                } else {
                    r.insert(k.clone(), v.clone());
                }
            }
        }
        net::call(&req)
    }

    /// The run's blobs deleted (best effort: what's left, in words).
    fn clean(&self, s: &Store) -> Vec<String> {
        ["job.tar", "out/out.tar", "out/progress.jsonl"]
            .iter()
            .filter_map(|k| {
                let r = self.blob(s, "DELETE", k, "", json!({}));
                (!matches!(status(&r), 200..=299 | 404)).then(|| {
                    format!(
                        "{} (delete {}/{}/{k} yourself: it holds your clips)",
                        why("deleting", &r),
                        s.base,
                        self.run
                    )
                })
            })
            .collect()
    }
}

/// `Sun, 06 Nov 1994 08:49:37 GMT` for seconds since 1970.
pub fn http_date(t: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = t / 86_400;
    let secs = t % 86_400;
    // civil from days (Howard Hinnant's algorithm)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{}, {d:02} {} {y} {:02}:{:02}:{:02} GMT",
        DAYS[(days % 7) as usize],
        MONTHS[(m - 1) as usize],
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// Standard base64 (a block's id).
pub fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn ctx(job: &Value) -> Result<Ctx<'_>, String> {
    let sub = need(job, "subscription_id", "The subscription id")?;
    let rg = need(job, "resource_group", "The resource group")?;
    let ws = need(job, "workspace", "The Azure Machine Learning workspace")?;
    let run = job["params"]["name"].as_str().unwrap_or("job");
    Ok(Ctx {
        tenant: need(job, "tenant_id", "The directory (tenant) id")?,
        client: need(job, "client_id", "The app (client) id")?,
        secret: need(job, "client_secret", "The client secret")?,
        workspace: format!(
            "{MANAGEMENT}/subscriptions/{sub}/resourceGroups/{rg}/providers/Microsoft.MachineLearningServices/workspaces/{ws}"
        ),
        api_version: match setting(job, "api_version") {
            "" => "2025-09-01".into(),
            v => v.to_string(),
        },
        datastore: match setting(job, "datastore") {
            "" => "workspaceblobstore",
            d => d,
        },
        run: format!("fusion/{}", job::slug(run, 40)),
    })
}

fn max_seconds(job: &Value) -> u64 {
    let h = job["settings"]["max_hours"]
        .as_f64()
        .unwrap_or(4.0)
        .clamp(0.25, 72.0);
    (h * 3600.0) as u64
}

fn vm(job: &Value) -> &str {
    match setting(job, "instance_type") {
        "" => "Standard_NC4as_T4_v3",
        t => t,
    }
}

pub fn answer(job: &Value) -> Value {
    let c = match ctx(job) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let ck = job["checkpoint"].clone();
    match job["params"]["action"].as_str().unwrap_or("start") {
        "quote" => quote(job),
        "check" => check(job, &c),
        "start" if ck.is_null() => start(job, &c),
        "start" | "poll" => poll(&c, ck),
        "stop" => stop(&c, &ck),
        other => fail(format!("unknown action `{other}`")),
    }
}

/// The VM size's hourly price: the owner's own ("Price per hour"), else Azure's Linux pay-as-you-go list price in
/// the region (an estimate: Azure ML bills the VM), and whether it's an estimate.
fn price(job: &Value) -> Result<(f64, bool), String> {
    if let Some(p) = job["settings"]["usd_per_hour"]
        .as_f64()
        .filter(|p| *p > 0.0)
    {
        return Ok((p, false));
    }
    let region = match setting(job, "region") {
        "" => "eastus",
        r => r,
    };
    let filter = format!(
        "serviceName eq 'Virtual Machines' and armRegionName eq '{region}' and armSkuName eq '{}' and priceType eq 'Consumption'",
        vm(job)
    );
    let r = net::call(&json!({"method": "GET",
        "url": format!("{PRICES}?$filter={}", encode(&filter, false)),
        "headers": {"accept": "application/json"}}));
    if status(&r) != 200 {
        return Err(why("asking Azure its prices", &r));
    }
    net::body_json(&r)["Items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| {
            let sku = i["skuName"].as_str().unwrap_or("");
            let product = i["productName"].as_str().unwrap_or("");
            !sku.contains("Spot") && !sku.contains("Low Priority") && !product.contains("Windows")
        })
        .filter_map(|i| i["unitPrice"].as_f64())
        .filter(|p| *p > 0.0)
        .reduce(f64::min)
        .map(|p| (p, true))
        .ok_or_else(|| {
            format!(
                "Azure lists no Linux price for a {} in {region}: set \"Price per hour\" in the plugin's settings \
                 (Settings › Plugins)",
                vm(job)
            )
        })
}

fn quote(job: &Value) -> Value {
    match price(job) {
        Ok((p, estimated)) => json!({"outputs": {
            "usd_per_hour": p,
            "max_hours": max_seconds(job) as f64 / 3600.0,
            "estimated": estimated,
            "what": match setting(job, "compute") {
                "" => format!("1 × {} (serverless) in {}", vm(job), setting(job, "region")),
                c => format!("1 node of the compute cluster {c} ({})", vm(job)),
            },
        }}),
        Err(e) => fail(e),
    }
}

/// Whether the settings work, spending nothing (2026-12-08): the service principal signs in, the workspace is
/// there, the datastore is a blob container the principal may write (a small file written, read back and deleted),
/// and the VM size has a price. No job is started.
fn check(job: &Value, c: &Ctx<'_>) -> Value {
    let mut steps = Vec::new();
    let mut extra = json!({});
    let arm = match c.token("https://management.azure.com/.default") {
        Ok(t) => {
            steps.push(step("Sign in", true, "the app's client secret works"));
            t
        }
        Err(e) => {
            steps.push(step(
                "Sign in",
                false,
                format!("{e} (check the tenant id, app id and client secret)"),
            ));
            return job::checked(steps, extra);
        }
    };
    let w = c.arm(&arm, "GET", "", None);
    steps.push(step(
        "Workspace",
        status(&w) / 100 == 2,
        if status(&w) / 100 == 2 {
            format!(
                "found {} in {}",
                setting(job, "workspace"),
                net::body_json(&w)["location"].as_str().unwrap_or("its region")
            )
        } else {
            format!(
                "{} (check the subscription, resource group and workspace names, and give the app Contributor                  on the workspace)",
                why("looking up the workspace", &w)
            )
        },
    ));
    if status(&w) / 100 == 2 {
        match c.store(&arm) {
            Ok(s) => {
                let body = "Fusion's check of the Azure ML datastore. Safe to delete.";
                let put = c.blob(
                    &s,
                    "PUT",
                    "check.txt",
                    "",
                    json!({"body": body, "headers": {"x-ms-blob-type": "BlockBlob", "content-type": "text/plain"}}),
                );
                let got = c.blob(&s, "GET", "check.txt", "", json!({}));
                let same = got["body"].as_str() == Some(body);
                steps.push(step(
                    "Datastore",
                    status(&put) / 100 == 2 && status(&got) / 100 == 2 && same,
                    if status(&put) / 100 != 2 {
                        format!(
                            "{} (give the app Storage Blob Data Contributor on the workspace's storage account)",
                            why("writing a file", &put)
                        )
                    } else if status(&got) / 100 != 2 {
                        why("reading it back", &got)
                    } else if !same {
                        "the file read back isn't the one written".into()
                    } else {
                        format!("wrote, read back and deleted a file in {}", s.base)
                    },
                ));
                let _ = c.blob(&s, "DELETE", "check.txt", "", json!({}));
            }
            Err(e) => steps.push(step("Datastore", false, e)),
        }
    }
    match price(job) {
        Ok((p, estimated)) => {
            steps.push(step(
                "Price",
                true,
                format!(
                    "{} at ${p:.2} an hour{}",
                    vm(job),
                    if estimated {
                        " (Azure's list price, an estimate)"
                    } else {
                        ""
                    }
                ),
            ));
            extra["usd_per_hour"] = json!(p);
        }
        Err(e) => steps.push(step("Price", false, e)),
    }
    job::checked(steps, extra)
}

/// The job put as one blob, or in blocks when it's bigger than one Put Blob takes.
fn upload(c: &Ctx<'_>, s: &Store, file: &str, size: u64) -> Result<(), String> {
    let blob = |extra: Value| -> Value {
        let mut e = extra;
        e["headers"]["x-ms-blob-type"] = json!("BlockBlob");
        e
    };
    if size <= SINGLE_MAX {
        let r = c.blob(s, "PUT", "job.tar", "", blob(json!({"body_file": file})));
        return if status(&r) / 100 == 2 {
            Ok(())
        } else {
            Err(why("uploading the job", &r))
        };
    }
    let part = BLOCK.max(size.div_ceil(MAX_BLOCKS));
    let mut list = String::new();
    let (mut offset, mut n) = (0u64, 0u64);
    while offset < size {
        let len = part.min(size - offset);
        let id = base64(format!("{n:06}").as_bytes());
        let r = c.blob(
            s,
            "PUT",
            "job.tar",
            &format!("comp=block&blockid={}", encode(&id, false)),
            json!({"body_file": file, "body_range": [offset, len]}),
        );
        if status(&r) / 100 != 2 {
            return Err(why(&format!("uploading part {} of the job", n + 1), &r));
        }
        list.push_str(&format!("<Latest>{id}</Latest>"));
        offset += len;
        n += 1;
    }
    let r = c.blob(
        s,
        "PUT",
        "job.tar",
        "comp=blocklist",
        json!({"body": format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList>{list}</BlockList>"),
               "headers": {"content-type": "application/xml"}}),
    );
    if status(&r) / 100 != 2 {
        return Err(why("finishing the upload", &r));
    }
    Ok(())
}

/// The environment the job runs in, made from the Docker image (once per image: its version is the image's hash).
fn environment(c: &Ctx<'_>, token: &str, image: &str) -> Result<String, String> {
    let version = &fusion_compute_kit::sigv4::sha256_hex(image.as_bytes())[..12];
    let path = format!("/environments/fusion-train/versions/{version}");
    let r = c.arm(
        token,
        "PUT",
        &path,
        Some(json!({"properties": {"image": image, "osType": "Linux",
                                   "description": "Fusion's trainer (made by its Azure plugin)"}})),
    );
    // an environment version never changes: one there already is the same
    if status(&r) / 100 != 2 && status(&r) != 409 {
        return Err(why("making the environment", &r));
    }
    Ok(format!(
        "{}{path}",
        c.workspace.trim_start_matches(MANAGEMENT)
    ))
}

fn start(job: &Value, c: &Ctx<'_>) -> Value {
    let bundle = job["params"]["bundle"].as_str().unwrap_or("job.tar");
    let command = job["params"]["command"].as_str().unwrap_or("sh remote.sh");
    let work = job["work"].as_str().unwrap_or("/work");
    let size = match job::size(work, bundle) {
        Ok(s) => s,
        Err(e) => return fail(format!("the job to upload: {e}")),
    };
    let arm = match c.token("https://management.azure.com/.default") {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let s = match c.store(&arm) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    if let Err(e) = upload(c, &s, &format!("/work/{bundle}"), size) {
        return fail(e);
    }
    let image = match setting(job, "image") {
        "" => "runpod/pytorch:1.0.2-cu1281-torch280-ubuntu2404",
        i => i,
    };
    let env = match environment(c, &arm, image) {
        Ok(e) => e,
        Err(e) => {
            let left = c.clean(&s);
            return fail(if left.is_empty() {
                e
            } else {
                format!("{e}; {}", left.join("; "))
            });
        }
    };
    let max = max_seconds(job);
    let name = format!(
        "fusion-{}-{}",
        job::slug(job["params"]["name"].as_str().unwrap_or("job"), 40),
        job::now() as u64
    );
    let ds = format!("azureml://datastores/{}/paths/{}", c.datastore, c.run);
    let mut props = json!({
        "jobType": "Command",
        "displayName": name,
        "experimentName": "fusion",
        "command": format!(
            "set -u; mkdir -p /w && tar -xf ${{{{inputs.job}}}} -C /w && cd /w && \
             FUSION_RESULT=${{{{outputs.result}}}}/out.tar \
             FUSION_PROGRESS=${{{{outputs.result}}}}/progress.jsonl FUSION_MAX_SECONDS={max} {command}"
        ),
        "environmentId": env,
        "inputs": {"job": {"jobInputType": "uri_file", "mode": "ReadOnlyMount", "uri": format!("{ds}/job.tar")}},
        "outputs": {"result": {"jobOutputType": "uri_folder", "mode": "ReadWriteMount", "uri": format!("{ds}/out/")}},
        "resources": {"instanceCount": 1},
        "limits": {"jobLimitsType": "Command", "timeout": format!("PT{max}S")},
        "environmentVariables": {"FUSION_MAX_SECONDS": max.to_string()},
    });
    match setting(job, "compute") {
        "" => props["resources"]["instanceType"] = json!(vm(job)),
        cluster => {
            props["computeId"] = json!(format!(
                "{}/computes/{cluster}",
                c.workspace.trim_start_matches(MANAGEMENT)
            ))
        }
    }
    let r = c.arm(
        &arm,
        "PUT",
        &format!("/jobs/{name}"),
        Some(json!({"properties": props})),
    );
    if status(&r) / 100 != 2 {
        let left = c.clean(&s);
        let mut m = why("starting the Azure ML job", &r);
        if let Some(e) = net::body_json(&r)["error"]["message"].as_str() {
            m = format!("starting the Azure ML job: {e}");
        }
        if !left.is_empty() {
            m = format!("{m}; {}", left.join("; "));
        }
        return fail(m);
    }
    let rate = price(job).map_or(0.0, |(p, _)| p);
    pending(
        json!({"job": name, "started": job::now(), "usd_per_hour": rate, "run": c.run,
               "message": format!("Azure ML job {name} queued on a {}", vm(job))}),
        60,
    )
}

fn billed(ck: &Value) -> Value {
    let hours = (job::now() - ck["started"].as_f64().unwrap_or(0.0)) / 3600.0;
    let rate = ck["usd_per_hour"].as_f64().unwrap_or(0.0);
    json!({"hours": hours, "usd_per_hour": rate, "usd": hours * rate, "estimated": true})
}

fn poll(c: &Ctx<'_>, mut ck: Value) -> Value {
    let Some(name) = ck["job"].as_str().map(str::to_string) else {
        return fail("the checkpoint names no Azure ML job: start again");
    };
    let arm = match c.token("https://management.azure.com/.default") {
        Ok(t) => t,
        Err(e) => {
            ck["message"] = json!(e);
            return pending(ck, 120);
        }
    };
    let r = c.arm(&arm, "GET", &format!("/jobs/{name}"), None);
    if status(&r) / 100 != 2 {
        ck["message"] = json!(why("asking Azure ML", &r));
        return pending(ck, 120);
    }
    let state = net::body_json(&r)["properties"]["status"]
        .as_str()
        .unwrap_or("")
        .to_string();
    match state.as_str() {
        "Completed" | "Failed" | "Canceled" | "NotResponding" => {}
        s => {
            if s == "Running"
                && let Ok(st) = c.store(&arm)
            {
                let p = c.blob(&st, "GET", "out/progress.jsonl", "", json!({}));
                job::keep_progress(&mut ck, p["body"].as_str().filter(|_| status(&p) == 200));
            }
            ck["message"] = json!(match s {
                "Running" => format!(
                    "training on Azure ({:.0} min so far)",
                    (job::now() - ck["started"].as_f64().unwrap_or(0.0)) / 60.0
                ),
                "" => "waiting for Azure ML".to_string(),
                s => format!("Azure ML: {s}"),
            });
            return pending(ck, 60);
        }
    }
    let s = match c.store(&arm) {
        Ok(s) => s,
        Err(e) => {
            ck["message"] = json!(e);
            return pending(ck, 120);
        }
    };
    if state != "Completed" {
        let left = c.clean(&s);
        let mut m = format!("the Azure ML job {name} is {}", state.to_lowercase());
        if !left.is_empty() {
            m = format!("{m}; {}", left.join("; "));
        }
        return job::fail_with(m, billed(&ck));
    }
    let got = c.blob(
        &s,
        "GET",
        "out/out.tar",
        "",
        json!({"save_to": "/work/out.tar"}),
    );
    if status(&got) / 100 != 2 || got.get("saved").is_none() {
        return job::fail_with(why("downloading the result", &got), billed(&ck));
    }
    let left = c.clean(&s);
    let mut facts = billed(&ck);
    facts["bytes"] = got["saved"].clone();
    if !left.is_empty() {
        facts["warning"] = json!(left.join("; "));
    }
    job::done("out.tar", facts)
}

fn stop(c: &Ctx<'_>, ck: &Value) -> Value {
    let arm = match c.token("https://management.azure.com/.default") {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let mut left = Vec::new();
    if let Some(name) = ck["job"].as_str() {
        let r = c.arm(&arm, "POST", &format!("/jobs/{name}/cancel"), None);
        if !matches!(status(&r), 200..=299 | 404 | 409) {
            left.push(format!(
                "{} (cancel {name} in Azure ML studio)",
                why("canceling the job", &r)
            ));
        }
    }
    match c.store(&arm) {
        Ok(s) => left.extend(c.clean(&s)),
        Err(e) => left.push(e),
    }
    if left.is_empty() {
        job::stopped()
    } else {
        fail(left.join("; "))
    }
}

#[cfg(test)]
mod tests;
