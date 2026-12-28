//! Proxy mode: a run with only the RunPod API key (no S3 keys). The pod runs Fusion's small job server
//! (`serve.py`) on port 8000; the job goes up and the result comes back through RunPod's HTTPS proxy
//! (`https://<pod>-8000.proxy.runpod.net`), in parts small enough for the proxy's time limit (about 100 s a
//! request). No network volume is made.
//!
//! The checkpoint's `phase`: `booting` (waiting for the server), `uploading` (`uploaded` bytes so far),
//! `training`, `downloading` (`parts` of `out_size` saved as `out.tar.<n>`).

use std::hash::{BuildHasher, Hasher};
use std::io::Write;

use fusion_compute_kit::job::{self, fail, max_seconds, pending, setting};
use fusion_compute_kit::net::{self, status, why};
use serde_json::{Value, json};

use super::{Ctx, MIN_CUDA, gpu_of, gpu_price};

/// The job server, put into the pod by its start command.
const SERVE: &str = include_str!("../serve.py");
/// The port the server listens on, exposed through RunPod's HTTPS proxy.
pub const PORT: u16 = 8000;
/// Bigger jobs need the S3 keys (a network volume): through the proxy they'd take too long.
pub const MAX_BYTES: u64 = 20_000_000_000;
/// One request's part of the job or the result: well inside the proxy's ~100 s per request.
pub const PART: u64 = 32 << 20;
/// Parts moved in one call of the node (the host allows 1000 calls a job; the rest go on the next poll).
const PARTS_PER_CALL: u64 = 200;
/// Failed parts or starts in a row before the run is given up.
const MAX_ERRORS: u64 = 5;
const TOKEN_HEADER: &str = "x-fusion-token";

/// A random token for the run (the host's randomness, through std's hasher keys): the pod's server answers
/// only requests that carry it.
fn token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (0..4u64)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(nanos);
            format!("{:016x}", h.finish())
        })
        .collect()
}

/// The pod's own address through RunPod's HTTPS proxy.
pub fn base(pod: &str) -> String {
    format!("https://{pod}-{PORT}.proxy.runpod.net")
}

/// One call to the pod's server, with the run's token.
fn pod_call(ck: &Value, method: &str, path: &str, extra: Value) -> Value {
    let mut req = json!({
        "method": method,
        "url": format!("{}{path}", base(ck["pod"].as_str().unwrap_or(""))),
        "headers": {TOKEN_HEADER: ck["token"].as_str().unwrap_or("")},
    });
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

/// The pod's start command: writes the server and runs it.
fn script() -> String {
    format!(
        "cat > /serve.py <<'FUSION_SERVE_PY'\n{SERVE}\nFUSION_SERVE_PY\nexec python3 /serve.py\n"
    )
}

pub fn start(job: &Value, c: &Ctx<'_>) -> Value {
    let bundle = job["params"]["bundle"].as_str().unwrap_or("job.tar");
    let command = job["params"]["command"].as_str().unwrap_or("sh remote.sh");
    let size = match job::size(c.work, bundle) {
        Ok(s) => s,
        Err(e) => return fail(format!("the job to upload: {e}")),
    };
    if size > MAX_BYTES {
        return fail(format!(
            "the job is {:.0} GB; without RunPod S3 keys a job may be at most {} GB (it goes through the pod's \
             HTTPS proxy): set the S3 keys in Settings › Plugins › RunPod, then train again",
            size as f64 / 1e9,
            MAX_BYTES / 1_000_000_000
        ));
    }
    let gpu = match gpu_of(job, c) {
        Ok(g) => g,
        Err(e) => return fail(e),
    };
    let gpu_usd = gpu_price(&gpu, c).unwrap_or(0.0);
    // the job, its unpacked copy, the result and the trainer's packages, in whole GB, at least 60
    let disk = (size * 3 / 1_000_000_000 + 40).max(60);
    let token = token();
    let max_s = max_seconds(job);
    let r = c.api_call(
        "POST",
        "/pods",
        Some(json!({
            "name": c.run,
            "image": setting(job, "image"),
            "gpu": {"id": gpu, "count": 1, "minCudaVersion": MIN_CUDA},
            "cloud": c.cloud,
            "dataCenterIds": [c.dc],
            "disk": disk,
            "ports": [format!("{PORT}/http")],
            "env": {"FUSION_TOKEN": token, "FUSION_COMMAND": command,
                    "FUSION_MAX_SECONDS": max_s.to_string()},
            "entrypoint": ["bash", "-c"],
            "cmd": [script()],
        })),
    );
    let Some(pod) = net::body_json(&r)["id"]
        .as_str()
        .map(str::to_string)
        .filter(|_| status(&r) == 201)
    else {
        let hint = if status(&r) == 400 {
            format!(
                ": maybe no {gpu} is free in {} now (pick another GPU type or data center)",
                c.dc
            )
        } else {
            String::new()
        };
        return fail(format!("{}{hint}", why("starting a pod", &r)));
    };
    let pod_usd = net::body_json(&r)["cost"].as_f64().unwrap_or(gpu_usd);
    let ck = json!({
        "mode": "proxy", "phase": "booting", "pod": pod, "token": token, "run": c.run,
        "bundle": bundle, "size": size, "uploaded": 0, "errors": 0,
        "started": job::now(), "max_s": max_s, "usd_per_hour": pod_usd,
        "message": format!("pod {pod} starting on a {gpu} in {}", c.dc),
    });
    pending(ck, 60)
}

/// What the pod's server says of the run (`Err`: it doesn't answer yet, with why).
fn server_status(ck: &Value) -> Result<Value, String> {
    let r = pod_call(ck, "GET", "/status", json!({}));
    let b = net::body_json(&r);
    if status(&r) == 200 && b["state"].is_string() {
        Ok(b)
    } else {
        Err(why("asking the pod how it's doing", &r))
    }
}

/// The pod as RunPod's API sees it: `Err` (the run's end, in words) when it's gone or ended.
fn pod_alive(c: &Ctx<'_>, ck: &mut Value) -> Result<String, String> {
    let pod = ck["pod"].as_str().unwrap_or("").to_string();
    let p = c.api_call("GET", &format!("/pods/{pod}"), None);
    let b = net::body_json(&p);
    if let Some(cost) = b["cost"].as_f64() {
        ck["usd_per_hour"] = json!(cost);
    }
    let state = b["status"].as_str().unwrap_or("").to_string();
    if status(&p) == 404 || matches!(state.as_str(), "TERMINATED" | "ERROR" | "EXITED") {
        let s = if state.is_empty() {
            "gone".to_string()
        } else {
            state.to_lowercase()
        };
        return Err(format!("the pod {pod} is {s} and wrote no result"));
    }
    Ok(state)
}

/// A failed part or start counted: given up after [`MAX_ERRORS`] in a row, else tried again soon.
fn retry(c: &Ctx<'_>, mut ck: Value, what: String) -> Value {
    let n = ck["errors"].as_u64().unwrap_or(0) + 1;
    if n >= MAX_ERRORS {
        return c.fail_clean(
            &ck,
            format!("{what} (tried {n} times): the pod was removed"),
        );
    }
    ck["errors"] = json!(n);
    ck["message"] = json!(format!("{what}; trying again"));
    pending(ck, 30)
}

pub fn poll(c: &Ctx<'_>, mut ck: Value) -> Value {
    if ck["pod"].as_str().is_none_or(str::is_empty) {
        return fail("the checkpoint names no pod: start again");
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
    match ck["phase"].as_str().unwrap_or("booting") {
        "booting" => match server_status(&ck) {
            Ok(_) => {
                ck["phase"] = json!("uploading");
                upload(c, ck)
            }
            Err(e) => match pod_alive(c, &mut ck) {
                Err(gone) => c.fail_clean(&ck, gone),
                Ok(state) => {
                    ck["message"] = json!(match state.as_str() {
                        "RUNNING" => "the pod is starting its job server".to_string(),
                        "" => "waiting for RunPod".to_string(),
                        s => format!("pod {}", s.to_lowercase()),
                    });
                    ck["last_error"] = json!(e);
                    pending(ck, 30)
                }
            },
        },
        "uploading" => upload(c, ck),
        "training" => training(c, ck, elapsed),
        "downloading" => download(c, ck),
        other => fail(format!(
            "the checkpoint's phase `{other}` is unknown: start again"
        )),
    }
}

/// The job sent up in parts (from `uploaded`), then started.
fn upload(c: &Ctx<'_>, mut ck: Value) -> Value {
    let size = ck["size"].as_u64().unwrap_or(0);
    let file = format!("/work/{}", ck["bundle"].as_str().unwrap_or("job.tar"));
    let mut offset = ck["uploaded"].as_u64().unwrap_or(0);
    let mut sent = 0;
    while offset < size {
        if sent == PARTS_PER_CALL {
            ck["uploaded"] = json!(offset);
            ck["message"] = json!(progress("uploading the job", offset, size));
            return pending(ck, 1);
        }
        let len = PART.min(size - offset);
        let r = pod_call(
            &ck,
            "PUT",
            &format!("/job?offset={offset}"),
            json!({"body_file": file, "body_range": [offset, len],
                   "headers": {"content-type": "application/octet-stream"}}),
        );
        if status(&r) / 100 != 2 {
            ck["uploaded"] = json!(offset);
            return retry(c, ck, why("uploading the job to the pod", &r));
        }
        offset += len;
        sent += 1;
        ck["errors"] = json!(0);
    }
    ck["uploaded"] = json!(offset);
    let r = pod_call(&ck, "POST", &format!("/start?size={size}"), json!({}));
    // 409: it started already (an earlier answer was lost on the way)
    if status(&r) / 100 != 2 && status(&r) != 409 {
        return retry(c, ck, why("starting the job on the pod", &r));
    }
    ck["phase"] = json!("training");
    ck["errors"] = json!(0);
    ck["message"] = json!("training on RunPod");
    pending(ck, 60)
}

fn progress(what: &str, done: u64, of: u64) -> String {
    format!(
        "{what}: {:.0} of {:.0} MB",
        done as f64 / 1e6,
        of as f64 / 1e6
    )
}

fn training(c: &Ctx<'_>, mut ck: Value, elapsed: f64) -> Value {
    let s = match server_status(&ck) {
        Ok(s) => s,
        Err(e) => {
            return match pod_alive(c, &mut ck) {
                Err(gone) => c.fail_clean(&ck, gone),
                Ok(_) => {
                    ck["message"] = json!(format!(
                        "training on RunPod ({:.0} min so far); {e}",
                        elapsed / 60.0
                    ));
                    pending(ck, 60)
                }
            };
        }
    };
    match s["state"].as_str().unwrap_or("") {
        "done" => {
            ck["phase"] = json!("downloading");
            ck["out_size"] = s["out_size"].clone();
            ck["parts"] = json!(0);
            download(c, ck)
        }
        "failed" => {
            let log = s["log"].as_str().unwrap_or("").trim();
            c.fail_clean(
                &ck,
                if log.is_empty() {
                    "the training failed on the pod and wrote no result".to_string()
                } else {
                    format!("the training failed on the pod; its log ends:\n{log}")
                },
            )
        }
        _ => {
            job::keep_progress(&mut ck, s["progress"].as_str());
            if let Some(cost) = net::body_json(&c.api_call(
                "GET",
                &format!("/pods/{}", ck["pod"].as_str().unwrap_or("")),
                None,
            ))["cost"]
                .as_f64()
            {
                ck["usd_per_hour"] = json!(cost);
            }
            ck["message"] = json!(format!(
                "training on RunPod ({:.0} min so far)",
                elapsed / 60.0
            ));
            pending(ck, 60)
        }
    }
}

/// The result brought back in parts (`out.tar.<n>`), joined into `out.tar`; then the pod removed.
fn download(c: &Ctx<'_>, mut ck: Value) -> Value {
    let total = ck["out_size"].as_u64().unwrap_or(0);
    if total == 0 {
        return c.fail_clean(&ck, "the pod's result is empty".into());
    }
    let count = total.div_ceil(PART);
    let mut n = ck["parts"].as_u64().unwrap_or(0);
    let mut got = 0;
    while n < count {
        if got == PARTS_PER_CALL {
            ck["parts"] = json!(n);
            ck["message"] = json!(progress("downloading the result", n * PART, total));
            return pending(ck, 1);
        }
        let from = n * PART;
        let to = (from + PART).min(total) - 1;
        let r = pod_call(
            &ck,
            "GET",
            "/out",
            json!({"headers": {"range": format!("bytes={from}-{to}")},
                   "save_to": format!("/work/out.tar.{n}")}),
        );
        let want = to - from + 1;
        if status(&r) / 100 != 2 || r["saved"].as_u64() != Some(want) {
            ck["parts"] = json!(n);
            let what = if status(&r) / 100 == 2 {
                format!(
                    "downloading the result: part {n} came back with {} bytes, not {want}",
                    r["saved"]
                )
            } else {
                why("downloading the result", &r)
            };
            return retry(c, ck, what);
        }
        n += 1;
        got += 1;
        ck["errors"] = json!(0);
    }
    if let Err(e) = join(c.work, count, total) {
        return c.fail_clean(&ck, format!("putting the result together: {e}"));
    }
    let left = c.clean(&ck);
    let hours = (job::now() - ck["started"].as_f64().unwrap_or(0.0)) / 3600.0;
    let rate = ck["usd_per_hour"].as_f64().unwrap_or(0.0);
    let mut facts =
        json!({"bytes": total, "hours": hours, "usd_per_hour": rate, "usd": hours * rate});
    if !left.is_empty() {
        facts["warning"] = json!(left.join("; "));
    }
    job::done("out.tar", facts)
}

/// `out.tar.0` … `out.tar.<count-1>` of the work folder joined into `out.tar` (checked to be `total` bytes),
/// the parts removed.
fn join(work: &str, count: u64, total: u64) -> Result<(), String> {
    let out = format!("{work}/out.tar");
    let mut f = std::fs::File::create(&out).map_err(|e| format!("out.tar: {e}"))?;
    for n in 0..count {
        let part = format!("{work}/out.tar.{n}");
        let mut p = std::fs::File::open(&part).map_err(|e| format!("out.tar.{n}: {e}"))?;
        std::io::copy(&mut p, &mut f).map_err(|e| format!("out.tar.{n}: {e}"))?;
    }
    f.flush().map_err(|e| format!("out.tar: {e}"))?;
    drop(f);
    let size = job::size(work, "out.tar")?;
    for n in 0..count {
        let _ = std::fs::remove_file(format!("{work}/out.tar.{n}"));
    }
    if size != total {
        let _ = std::fs::remove_file(&out);
        return Err(format!("it is {size} bytes, not {total}"));
    }
    Ok(())
}
