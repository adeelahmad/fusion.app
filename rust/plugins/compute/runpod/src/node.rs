//! What the node does with a job (see main.rs).

use fusion_compute_kit::job::{self, chosen, fail, max_seconds, need, pending, setting, step};
use fusion_compute_kit::net::{self, status, why};
use fusion_compute_kit::sigv4::{self, Keys, UNSIGNED};
use fusion_compute_kit::upload;
use serde_json::{Value, json};

/// RunPod's network volumes: at most this many GB.
pub const MAX_VOLUME_GB: u64 = 4096;
/// A network volume's storage, USD per GB per month (RunPod's list price, under 1 TB): counted per hour of the run.
pub const VOLUME_USD_GB_MONTH: f64 = 0.07;
const MOUNT: &str = "/runpod-volume";
/// A spot pod taken back this many times: the run gives up (it says so) rather than keep paying for restarts.
pub const MAX_INTERRUPTIONS: u64 = 6;
/// RunPod's GraphQL API: spot (interruptible) pods are only there (its REST API v2 has none, 2026-12-14; RunPod
/// retires the GraphQL API in early 2027, when spot pods should move to the REST API).
const GRAPHQL: &str = "https://api.runpod.io/graphql";
/// The trainer's torch (2.15, from PyPI) is built for CUDA 13: a pod on a host whose driver is older can't use its
/// GPU, so pods ask for at least this.
pub const MIN_CUDA: &str = "13.0";
/// The GPU named `cheapest` (a trial's default): the lowest-priced one with stock in the data center, with at
/// least this much memory (GB).
pub const CHEAPEST_MIN_GB: u64 = 8;

struct Ctx<'a> {
    api: String,
    graphql: String,
    cloud: &'static str,
    key: &'a str,
    s3: String,
    dc: &'a str,
    /// RunPod's S3 API keys: set, the job goes through a network volume; not, through the pod's HTTPS proxy.
    keys: Option<Keys>,
    run: String,
    work: &'a str,
}

impl Ctx<'_> {
    fn api_call(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let mut req = json!({"method": method, "url": format!("{}{path}", self.api),
            "headers": {"authorization": format!("Bearer {}", self.key), "accept": "application/json"}});
        if let Some(b) = body {
            req["headers"]["content-type"] = json!("application/json");
            req["body"] = json!(b.to_string());
        }
        net::call(&req)
    }

    /// A GraphQL call: its `data`, or what went wrong in words.
    fn graphql(&self, what: &str, query: &str, variables: Value) -> Result<Value, String> {
        let req = json!({"method": "POST", "url": self.graphql,
            "headers": {"authorization": format!("Bearer {}", self.key), "content-type": "application/json",
                        "accept": "application/json"},
            "body": json!({"query": query, "variables": variables}).to_string()});
        let r = net::call(&req);
        let b = net::body_json(&r);
        if let Some(e) = b["errors"].as_array().and_then(|l| l.first()) {
            return Err(format!(
                "{what}: {}",
                e["message"].as_str().unwrap_or("RunPod refused it")
            ));
        }
        if status(&r) / 100 != 2 || b["data"].is_null() {
            return Err(why(what, &r));
        }
        Ok(b["data"].clone())
    }

    fn s3_call(&self, method: &str, volume: &str, key: &str, query: &str, extra: Value) -> Value {
        let Some(keys) = &self.keys else {
            return json!({"status": 0, "error": "the RunPod S3 keys aren't set"});
        };
        let mut url = format!(
            "{}/{volume}/{}",
            self.s3,
            sigv4::encode(&format!("{}/{key}", self.run), true)
        );
        if !query.is_empty() {
            url = format!("{url}?{query}");
        }
        let headers = sigv4::sign(
            keys,
            &sigv4::Request {
                method,
                url: &url,
                region: self.dc,
                service: "s3",
                headers: vec![],
                payload: UNSIGNED.into(),
                time: job::now() as u64,
            },
        );
        let mut req =
            json!({"method": method, "url": url, "headers": sigv4::headers_json(&headers)});
        if let (Some(r), Some(e)) = (req.as_object_mut(), extra.as_object()) {
            r.extend(e.clone());
        }
        net::call(&req)
    }

    /// The pod and the volume removed; what couldn't be, in words.
    fn clean(&self, ck: &Value) -> Vec<String> {
        let mut left = Vec::new();
        if let Some(pod) = ck["pod"].as_str().filter(|p| !p.is_empty()) {
            let r = self.api_call("DELETE", &format!("/pods/{pod}"), None);
            if !matches!(status(&r), 200..=299 | 404) {
                left.push(format!(
                    "{} (remove the pod {pod} in RunPod's console)",
                    why("removing the pod", &r)
                ));
            }
        }
        if let Some(vol) = ck["volume"].as_str() {
            for key in ["job.tar", "out.tar", "progress.jsonl"] {
                let _ = self.s3_call("DELETE", vol, key, "", json!({}));
            }
            let r = self.api_call("DELETE", &format!("/network-volumes/{vol}"), None);
            if !matches!(status(&r), 200..=299 | 404) {
                left.push(format!(
                    "{} (remove the network volume {vol} in RunPod's console: it holds your clips)",
                    why("removing the volume", &r)
                ));
            }
        }
        left
    }

    fn fail_clean(&self, ck: &Value, message: String) -> Value {
        let left = self.clean(ck);
        if left.is_empty() {
            fail(message)
        } else {
            fail(format!("{message}; {}", left.join("; ")))
        }
    }
}

fn ctx(job: &Value) -> Result<Ctx<'_>, String> {
    let dc = need(job, "data_center", "The data center")?;
    let s3 = match setting(job, "s3") {
        "" => format!("https://s3api-{}.runpod.io", dc.to_ascii_lowercase()),
        s => s.trim_end_matches('/').to_string(),
    };
    let run = job["params"]["name"].as_str().unwrap_or("job");
    Ok(Ctx {
        cloud: match chosen(job, "cloud").to_ascii_uppercase().as_str() {
            "COMMUNITY" => "COMMUNITY",
            _ => "SECURE",
        },
        api: match setting(job, "api") {
            "" => "https://api.runpod.io/v2".into(),
            a => a.trim_end_matches('/').to_string(),
        },
        graphql: match setting(job, "graphql") {
            "" => GRAPHQL.into(),
            a => a.trim_end_matches('/').to_string(),
        },
        key: need(job, "api_key", "The RunPod API key")?,
        s3,
        dc,
        keys: match (setting(job, "s3_access_key"), setting(job, "s3_secret_key")) {
            ("", "") => None,
            ("", _) | (_, "") => {
                return Err("Only one of the RunPod S3 keys is set: set both (for jobs over 20 GB), or clear \
                            both to send the job through the pod's HTTPS proxy, in Settings › Plugins › RunPod"
                    .into());
            }
            (access, secret) => Some(Keys {
                access: access.to_string(),
                secret: secret.to_string(),
                token: String::new(),
            }),
        },
        run: format!("fusion-{}", job::slug(run, 40)),
        work: job["work"].as_str().unwrap_or("/work"),
    })
}

pub fn answer(job: &Value) -> Value {
    let c = match ctx(job) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let ck = job["checkpoint"].clone();
    match job["params"]["action"].as_str().unwrap_or("start") {
        "quote" => quote(job, &c),
        "check" => check(job, &c),
        "start" if ck.is_null() && c.keys.is_none() && spot(job) => fail(
            "a spot pod resumes from its checkpoints on a network volume, which needs the RunPod S3 keys: set them in \
             Settings › Plugins › RunPod, or train without spot",
        ),
        "start" if ck.is_null() && c.keys.is_none() => proxy::start(job, &c),
        "start" if ck.is_null() => start(job, &c),
        "start" | "poll" if ck["mode"] == "proxy" => proxy::poll(&c, ck),
        "start" | "poll" => poll(job, &c, ck),
        "stop" => {
            let left = c.clean(&ck);
            if left.is_empty() {
                job::stopped()
            } else {
                fail(left.join("; "))
            }
        }
        other => fail(format!("unknown action `{other}`")),
    }
}

/// The GPU this run asks for (`params.gpu`, else the setting): `cheapest` is resolved from RunPod's catalog.
fn gpu_of(job: &Value, c: &Ctx<'_>) -> Result<String, String> {
    match chosen(job, "gpu") {
        "" => Err("The GPU type isn't set: set it in Settings › Plugins, then train again".into()),
        g if g.eq_ignore_ascii_case("cheapest") => cheapest(c).map(|(id, _)| id),
        g => Ok(g.to_string()),
    }
}

/// RunPod's GPU catalog with stock levels for one GPU per pod in this cloud, for the trainer's CUDA.
fn catalog(c: &Ctx<'_>) -> Result<Vec<Value>, String> {
    let r = c.api_call(
        "GET",
        &format!(
            "/catalog/gpus?include=AVAILABILITY&product=POD&count=1&cloud={}&minCudaVersion={MIN_CUDA}",
            c.cloud
        ),
        None,
    );
    if status(&r) / 100 != 2 {
        return Err(why("reading RunPod's GPU catalog", &r));
    }
    Ok(net::body_json(&r)["gpus"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// The stock of a catalog GPU in the data center (`NONE` when it isn't there).
fn stock<'a>(g: &'a Value, dc: &str) -> &'a str {
    g["dataCenters"]
        .as_array()
        .and_then(|l| l.iter().find(|d| d["id"] == dc))
        .and_then(|d| d["availability"].as_str())
        .unwrap_or("NONE")
}

fn cloud_key(c: &Ctx<'_>) -> &'static str {
    if c.cloud == "COMMUNITY" {
        "community"
    } else {
        "secure"
    }
}

/// The lowest-priced GPU with stock in the data center (and at least [`CHEAPEST_MIN_GB`]): its id and price.
fn cheapest(c: &Ctx<'_>) -> Result<(String, f64), String> {
    let key = cloud_key(c);
    catalog(c)?
        .iter()
        .filter(|g| stock(g, c.dc) != "NONE")
        .filter(|g| g["memory"].as_u64().unwrap_or(0) >= CHEAPEST_MIN_GB)
        .filter_map(|g| {
            let p = g["price"][key].as_f64().filter(|p| *p > 0.0)?;
            Some((g["id"].as_str()?.to_string(), p))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or_else(|| {
            format!(
                "RunPod has no GPU with stock in {} on its {key} cloud now: pick another data center or cloud",
                c.dc
            )
        })
}

/// The GPU's hourly price from RunPod's catalog (per GPU, for the cloud set), before a run.
fn gpu_price(gpu: &str, c: &Ctx<'_>) -> Result<f64, String> {
    let r = c.api_call(
        "GET",
        &format!("/catalog/gpus/{}", sigv4::encode(gpu, false)),
        None,
    );
    if status(&r) / 100 != 2 {
        return Err(why(&format!("asking RunPod the price of a {gpu}"), &r));
    }
    let b = net::body_json(&r);
    // one GPU, or a list holding it
    let g = match &b["gpus"] {
        Value::Array(list) => list
            .iter()
            .find(|g| g["id"] == gpu)
            .cloned()
            .unwrap_or(Value::Null),
        _ => b,
    };
    let cloud = cloud_key(c);
    g["price"][cloud]
        .as_f64()
        .filter(|p| *p > 0.0)
        .ok_or_else(|| {
            format!("RunPod gave no {cloud} cloud price for a {gpu} (is the GPU type right?)")
        })
}

/// Whether the run asks for a spot (interruptible) pod: `params.spot`, else the setting.
fn spot(job: &Value) -> bool {
    job["params"]["spot"]
        .as_bool()
        .or(job["settings"]["spot"].as_bool())
        .unwrap_or(false)
}

/// The bid per GPU an hour for a spot pod: the setting, else RunPod's lowest bid for the GPU now.
fn bid(job: &Value, c: &Ctx<'_>, gpu: &str) -> Result<f64, String> {
    if let Some(b) = job["settings"]["bid_usd_per_hour"]
        .as_f64()
        .filter(|b| *b > 0.0)
    {
        return Ok(b);
    }
    let d = c.graphql(
        &format!("asking RunPod the lowest spot bid for a {gpu}"),
        "query Bid($id: String!) { gpuTypes(input: {id: $id}) { id lowestPrice(input: {gpuCount: 1}) \
         { minimumBidPrice uninterruptablePrice } } }",
        json!({"id": gpu}),
    )?;
    d["gpuTypes"]
        .as_array()
        .and_then(|l| l.first())
        .and_then(|g| g["lowestPrice"]["minimumBidPrice"].as_f64())
        .filter(|b| *b > 0.0)
        .ok_or_else(|| {
            format!(
                "RunPod has no spot {gpu} to bid on now: set a bid in Settings › Plugins › RunPod, pick another GPU, \
                 or turn spot off"
            )
        })
}

/// The command a pod runs: the job unpacked and trained (its checkpoints kept on the volume, so a spot pod taken
/// back and started again resumes), then the pod removes itself.
fn pod_script(c: &Ctx<'_>, job: &Value) -> String {
    let command = job["params"]["command"].as_str().unwrap_or("sh remote.sh");
    let dir = format!("{MOUNT}/{}", c.run);
    format!(
        "set -u; if [ ! -f {dir}/out.tar ]; then mkdir -p /w {dir}/ck && tar -xf {dir}/job.tar -C /w && cd /w && \
         FUSION_RESULT={dir}/out.tar FUSION_PROGRESS={dir}/progress.jsonl FUSION_CHECKPOINT_DIR={dir}/ck FUSION_MAX_SECONDS={max} {command}; fi; \
         curl -s -X DELETE -H \"Authorization: Bearer $RUNPOD_API_KEY\" \"https://api.runpod.io/v2/pods/$RUNPOD_POD_ID\" \
         >/dev/null 2>&1; sleep infinity",
        max = max_seconds(job)
    )
}

/// A pod for the run on its volume: on-demand (REST API v2), or spot at `bid` (GraphQL). Its id and its rate.
fn start_pod(
    c: &Ctx<'_>,
    job: &Value,
    gpu: &str,
    volume: &str,
    bid: Option<f64>,
) -> Result<(String, Option<f64>), String> {
    let script = pod_script(c, job);
    if let Some(bid) = bid {
        let d = c.graphql(
            &format!("starting a spot {gpu} pod (bid ${bid:.2} an hour)"),
            "mutation Spot($input: PodRentInterruptableInput!) { podRentInterruptable(input: $input) \
             { id costPerHr desiredStatus } }",
            json!({"input": {
                "name": c.run, "imageName": setting(job, "image"), "gpuTypeId": gpu, "gpuCount": 1,
                "bidPerGpu": bid, "cloudType": c.cloud, "dataCenterId": c.dc, "networkVolumeId": volume,
                "volumeMountPath": MOUNT, "containerDiskInGb": 60, "volumeInGb": 0,
                "dockerArgs": format!("bash -c '{}'", script.replace('\'', "'\\''")),
                "startSsh": false,
            }}),
        )?;
        let p = &d["podRentInterruptable"];
        let id = p["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            format!("RunPod gave no spot {gpu} pod: none may be free at ${bid:.2} an hour")
        })?;
        return Ok((id.to_string(), p["costPerHr"].as_f64().or(Some(bid))));
    }
    let r = c.api_call(
        "POST",
        "/pods",
        Some(json!({
            "name": c.run,
            "image": setting(job, "image"),
            "gpu": {"id": gpu, "count": 1, "minCudaVersion": MIN_CUDA},
            "cloud": c.cloud,
            "dataCenterIds": [c.dc],
            "disk": 60,
            "mounts": {"network": [{"volumeId": volume, "path": MOUNT}]},
            "entrypoint": ["bash", "-c"],
            "cmd": [script],
        })),
    );
    match net::body_json(&r)["id"]
        .as_str()
        .filter(|_| status(&r) == 201)
    {
        Some(id) => Ok((id.to_string(), net::body_json(&r)["cost"].as_f64())),
        None => {
            let hint = if status(&r) == 400 {
                format!(
                    ": maybe no {gpu} is free in {} now (pick another GPU type or data center)",
                    c.dc
                )
            } else {
                String::new()
            };
            Err(format!("{}{hint}", why("starting a pod", &r)))
        }
    }
}

fn volume_usd_per_hour(gb: u64) -> f64 {
    gb as f64 * VOLUME_USD_GB_MONTH / 730.0
}

/// What a run costs an hour, before it starts: the GPU (RunPod's catalog) and a volume of about 20 GB.
fn quote(job: &Value, c: &Ctx<'_>) -> Value {
    let price = |gpu: &str| {
        if spot(job) {
            bid(job, c, gpu)
        } else {
            gpu_price(gpu, c)
        }
    };
    match gpu_of(job, c).and_then(|gpu| price(&gpu).map(|p| (gpu, p))) {
        Ok((gpu, p)) => json!({"outputs": {
            "usd_per_hour": p + if c.keys.is_some() { volume_usd_per_hour(20) } else { 0.0 },
            "max_hours": max_seconds(job) as f64 / 3600.0,
            // a spot pod's bid is the most it pays an hour; it may pay less
            "estimated": spot(job),
            "what": format!("1 × {gpu} ({}{} cloud) in {}", if spot(job) { "spot, " } else { "" }, cloud_key(c), c.dc),
            "gpu": gpu,
            "spot": spot(job),
        }}),
        Err(e) => fail(e),
    }
}

/// Whether the settings work, spending (almost) nothing: the API key reads the catalog, the GPU has stock in the
/// data center, and (when they're set) the S3 keys write, read and delete a small file on a 10 GB volume made for
/// the check and removed after it (its storage for those seconds costs a tiny fraction of a cent). No pod is
/// started.
fn check(job: &Value, c: &Ctx<'_>) -> Value {
    let mut steps = Vec::new();
    let mut extra = json!({});
    match catalog(c) {
        Ok(list) => {
            steps.push(step(
                "API key",
                true,
                format!("RunPod's catalog lists {} GPU types", list.len()),
            ));
            match gpu_of(job, c) {
                Ok(gpu) => {
                    let g = list.iter().find(|g| g["id"] == gpu.as_str());
                    let p = g.and_then(|g| g["price"][cloud_key(c)].as_f64());
                    let s = g.map_or("NONE", |g| stock(g, c.dc));
                    steps.push(step(
                        "GPU",
                        g.is_some() && s != "NONE",
                        match (g, p) {
                            (None, _) => format!(
                                "no {gpu} in RunPod's catalog for the {} cloud with CUDA {MIN_CUDA} (check the GPU \
                                 type's spelling, or pick another)",
                                cloud_key(c)
                            ),
                            (Some(_), _) if s == "NONE" => format!(
                                "no {gpu} free in {} now: pick another GPU type or data center",
                                c.dc
                            ),
                            (Some(_), p) => format!(
                                "{gpu} in {}: stock {}, {} an hour",
                                c.dc,
                                s.to_lowercase(),
                                p.map_or("no price".into(), |p| format!("${p:.2}"))
                            ),
                        },
                    ));
                    extra["gpu"] = json!(gpu);
                    extra["usd_per_hour"] = json!(p);
                }
                Err(e) => steps.push(step("GPU", false, e)),
            }
            if let Ok((id, p)) = cheapest(c) {
                extra["cheapest"] = json!({"gpu": id, "usd_per_hour": p});
            }
        }
        Err(e) => steps.push(step(
            "API key",
            false,
            format!("{e} (make a key in RunPod › Settings › API Keys with read and write)"),
        )),
    }
    if c.keys.is_none() {
        steps.push(step(
            "Transfer",
            true,
            format!(
                "no S3 keys set, and none needed: the job goes up and the result comes back through the pod's \
                 HTTPS proxy (set the S3 keys only for jobs over {} GB)",
                proxy::MAX_BYTES / 1_000_000_000
            ),
        ));
    } else if steps.first().is_some_and(|s| s["ok"] == true) {
        steps.extend(check_store(c));
    }
    job::checked(steps, extra)
}

/// The S3 keys against a volume made for the check: write, read back and delete a small file; the volume removed.
fn check_store(c: &Ctx<'_>) -> Vec<Value> {
    let mut steps = Vec::new();
    let r = c.api_call(
        "POST",
        "/network-volumes",
        Some(json!({"name": format!("{}-check", c.run), "size": 10, "dataCenter": c.dc})),
    );
    let Some(volume) = net::body_json(&r)["id"]
        .as_str()
        .map(str::to_string)
        .filter(|_| status(&r) / 100 == 2)
    else {
        steps.push(step(
            "Network volume",
            false,
            format!(
                "{} (the API key needs network volumes: read and write; {} needs the S3 API)",
                why("making a 10 GB volume", &r),
                c.dc
            ),
        ));
        return steps;
    };
    steps.push(step(
        "Network volume",
        true,
        format!("made {volume} (10 GB) in {}", c.dc),
    ));
    let body = "Fusion's check of the RunPod S3 keys. Safe to delete.";
    let put = c.s3_call(
        "PUT",
        &volume,
        "check.txt",
        "",
        json!({"body": body, "headers": {"content-type": "text/plain"}}),
    );
    let got = c.s3_call("GET", &volume, "check.txt", "", json!({}));
    let same = got["body"].as_str() == Some(body);
    steps.push(step(
        "S3 keys",
        status(&put) / 100 == 2 && status(&got) / 100 == 2 && same,
        if status(&put) / 100 != 2 {
            format!(
                "{} (make an S3 API key in RunPod › Settings › S3 API Keys)",
                why("writing a file", &put)
            )
        } else if status(&got) / 100 != 2 {
            why("reading it back", &got)
        } else if !same {
            "the file read back isn't the one written".into()
        } else {
            format!("wrote, read back and deleted a file through {}", c.s3)
        },
    ));
    let _ = c.s3_call("DELETE", &volume, "check.txt", "", json!({}));
    let d = c.api_call("DELETE", &format!("/network-volumes/{volume}"), None);
    if !matches!(status(&d), 200..=299 | 404) {
        steps.push(step(
            "Clean up",
            false,
            format!(
                "{} (remove the network volume {volume} in RunPod's console)",
                why("removing the check's volume", &d)
            ),
        ));
    }
    steps
}

fn start(job: &Value, c: &Ctx<'_>) -> Value {
    let bundle = job["params"]["bundle"].as_str().unwrap_or("job.tar");
    let size = match job::size(c.work, bundle) {
        Ok(s) => s,
        Err(e) => return fail(format!("the job to upload: {e}")),
    };
    // room for the job, its unpacked copy's result and the venv's cache, in whole GB, at least 10
    let gb = (size * 2 / 1_000_000_000 + 20).max(10);
    if gb > MAX_VOLUME_GB {
        return fail(format!(
            "the job is {:.0} GB; a RunPod network volume holds at most {MAX_VOLUME_GB} GB: train on AWS, or with the folder",
            size as f64 / 1e9
        ));
    }
    let r = c.api_call(
        "POST",
        "/network-volumes",
        Some(json!({"name": c.run, "size": gb, "dataCenter": c.dc})),
    );
    let Some(volume) = net::body_json(&r)["id"]
        .as_str()
        .map(str::to_string)
        .filter(|_| status(&r) / 100 == 2)
    else {
        return fail(why("making a network volume", &r));
    };
    // the GPU's price known before the pod is: what the run costs while uploading (the volume) and after
    let gpu = match gpu_of(job, c) {
        Ok(g) => g,
        Err(e) => return c.fail_clean(&json!({"volume": volume}), e),
    };
    let gpu_usd = gpu_price(&gpu, c).unwrap_or(0.0);
    let mut ck = json!({"volume": volume, "run": c.run, "started": job::now(), "max_s": max_seconds(job),
                        "volume_gb": gb, "usd_per_hour": volume_usd_per_hour(gb)});
    let put = |method: &str, query: &str, extra: Value| {
        c.s3_call(method, &volume, "job.tar", query, extra)
    };
    if let Err(e) = upload::put(
        &put,
        &format!("/work/{bundle}"),
        size,
        upload::SINGLE_MAX,
        upload::PART,
    ) {
        return c.fail_clean(&ck, e);
    }
    let bid = if spot(job) {
        match bid(job, c, &gpu) {
            Ok(b) => Some(b),
            Err(e) => return c.fail_clean(&ck, e),
        }
    } else {
        None
    };
    let (pod, cost) = match start_pod(c, job, &gpu, &volume, bid) {
        Ok(p) => p,
        Err(e) => return c.fail_clean(&ck, e),
    };
    if let Some(b) = bid {
        ck["spot"] = json!({"gpu": gpu, "bid": b, "interruptions": 0});
    }
    // the pod's own hourly rate (RunPod's `cost`), else the catalog's
    let pod_usd = cost.unwrap_or(gpu_usd);
    ck["usd_per_hour"] = json!(pod_usd + volume_usd_per_hour(gb));
    ck["pod"] = json!(pod);
    ck["message"] = json!(format!(
        "{}pod {pod} starting on a {} in {}",
        if bid.is_some() { "spot " } else { "" },
        gpu,
        c.dc
    ));
    pending(ck, 60)
}

fn poll(job: &Value, c: &Ctx<'_>, mut ck: Value) -> Value {
    let Some(volume) = ck["volume"].as_str().map(str::to_string) else {
        return fail("the checkpoint names no volume: start again");
    };
    let r = c.s3_call(
        "GET",
        &volume,
        "out.tar",
        "",
        json!({"save_to": "/work/out.tar"}),
    );
    if status(&r) / 100 == 2 && r.get("saved").is_some() {
        let left = c.clean(&ck);
        let hours = (job::now() - ck["started"].as_f64().unwrap_or(0.0)) / 3600.0;
        let rate = ck["usd_per_hour"].as_f64().unwrap_or(0.0);
        let mut facts =
            json!({"bytes": r["saved"], "hours": hours, "usd_per_hour": rate, "usd": hours * rate});
        if !left.is_empty() {
            facts["warning"] = json!(left.join("; "));
        }
        return job::done("out.tar", facts);
    }
    if status(&r) != 404 && status(&r) != 403 {
        // the store didn't answer as it should: try again later
        ck["message"] = json!(why("checking for the result", &r));
        return pending(ck, 120);
    }
    let elapsed = job::now() - ck["started"].as_f64().unwrap_or(0.0);
    let max = ck["max_s"].as_f64().unwrap_or(4.0 * 3600.0) + 1800.0;
    if elapsed > max {
        return c.fail_clean(
            &ck,
            format!(
                "no result after {:.1} hours: the pod was removed",
                elapsed / 3600.0
            ),
        );
    }
    let pod = ck["pod"].as_str().unwrap_or("").to_string();
    if pod.is_empty() && ck["spot"].is_object() {
        return respot(job, c, ck, "", "gone");
    }
    let p = c.api_call("GET", &format!("/pods/{pod}"), None);
    let state = net::body_json(&p)["status"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if let Some(cost) = net::body_json(&p)["cost"].as_f64() {
        let gb = ck["volume_gb"].as_u64().unwrap_or(20);
        ck["usd_per_hour"] = json!(cost + volume_usd_per_hour(gb));
    }
    if status(&p) == 404 || matches!(state.as_str(), "TERMINATED" | "ERROR" | "EXITED") {
        let s = if state.is_empty() {
            "gone".to_string()
        } else {
            state.to_lowercase()
        };
        // a spot pod taken back: another on the same volume, which resumes from the last checkpoint
        if ck["spot"].is_object() {
            return respot(job, c, ck, &pod, &s);
        }
        return c.fail_clean(&ck, format!("the pod {pod} is {s} and wrote no result"));
    }
    if state == "RUNNING" {
        let p = c.s3_call("GET", &volume, "progress.jsonl", "", json!({}));
        job::keep_progress(&mut ck, p["body"].as_str().filter(|_| status(&p) == 200));
    }
    ck["message"] = json!(match state.as_str() {
        "RUNNING" => format!("training on RunPod ({:.0} min so far)", elapsed / 60.0),
        "" => "waiting for RunPod".to_string(),
        s => format!("pod {}", s.to_lowercase()),
    });
    pending(ck, 60)
}

mod proxy;

/// A spot pod ended without a result (taken back, as spot pods are): it's removed and another started on the
/// same volume, up to [`MAX_INTERRUPTIONS`] times; the trainer resumes from its last checkpoint there.
fn respot(job: &Value, c: &Ctx<'_>, mut ck: Value, pod: &str, state: &str) -> Value {
    // no pod: the last try to start one found none free; this isn't another interruption
    let n = ck["spot"]["interruptions"].as_u64().unwrap_or(0) + u64::from(!pod.is_empty());
    if n > MAX_INTERRUPTIONS {
        return c.fail_clean(
            &ck,
            format!(
                "the spot pod was taken back {MAX_INTERRUPTIONS} times; train again without spot, or with a higher bid"
            ),
        );
    }
    if !pod.is_empty() {
        let _ = c.api_call("DELETE", &format!("/pods/{pod}"), None);
    }
    let gpu = ck["spot"]["gpu"].as_str().unwrap_or("").to_string();
    let volume = ck["volume"].as_str().unwrap_or("").to_string();
    let b = ck["spot"]["bid"].as_f64().unwrap_or(0.0);
    match start_pod(c, job, &gpu, &volume, Some(b)) {
        Ok((new, cost)) => {
            let gb = ck["volume_gb"].as_u64().unwrap_or(20);
            ck["pod"] = json!(new);
            ck["spot"]["interruptions"] = json!(n);
            if let Some(cost) = cost {
                ck["usd_per_hour"] = json!(cost + volume_usd_per_hour(gb));
            }
            ck["message"] = json!(format!(
                "the spot pod {pod} was taken back ({state}); started {new} in its place ({n} of {MAX_INTERRUPTIONS}), \
                 which resumes from the last checkpoint"
            ));
            pending(ck, 60)
        }
        // none free at the bid now: the pod is gone, the volume kept; try again at the next look
        Err(e) => {
            ck["pod"] = json!("");
            ck["spot"]["interruptions"] = json!(n);
            ck["message"] = json!(format!(
                "the spot pod {pod} was taken back ({state}) and no other could start yet ({e}); trying again"
            ));
            pending(ck, 300)
        }
    }
}

#[cfg(test)]
mod tests;
