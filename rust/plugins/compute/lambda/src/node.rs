//! What the node does with a job (see main.rs).
//!
//! Lambda's Cloud API (spec 1.10.0, read 2026-12-07): `{"data": …}` answers, `POST /filesystems` `{name,
//! region}`, `POST /instance-operations/launch` `{region_name, instance_type_name, ssh_key_names, file_system_names,
//! name, image, user_data}` (user_data: cloud-init, plain text), `GET /instances/{id}` (`status`: booting, active,
//! unhealthy, terminated, terminating, preempted), `POST /instance-operations/terminate` `{instance_ids}`, `DELETE
//! /filesystems/{id}` (refused while an instance has it), `GET /instance-types` (`price_cents_per_hour`,
//! `regions_with_capacity_available`). The Filesystem S3 Adapter (us-east-2, us-east-3, us-midwest-2) is reached
//! at `files.<region>.lambda.com` with its own keys; a filesystem's bucket is its id.

use fusion_compute_kit::job::{self, fail, need, pending, setting, step};
use fusion_compute_kit::net::{self, status, why};
use fusion_compute_kit::sigv4::{self, Keys, UNSIGNED};
use fusion_compute_kit::upload;
use serde_json::{Value, json};

/// How long a finished run waits for its filesystem to be free (the instance ending) before it gives up and says
/// what's left.
pub const CLEAN_WAIT_S: f64 = 1200.0;

struct Ctx<'a> {
    api: String,
    key: &'a str,
    s3: String,
    region: &'a str,
    keys: Keys,
    run: String,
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

    fn s3_call(&self, method: &str, bucket: &str, key: &str, query: &str, extra: Value) -> Value {
        let mut url = format!(
            "{}/{bucket}/{}",
            self.s3,
            sigv4::encode(&format!("{}/{key}", self.run), true)
        );
        if !query.is_empty() {
            url = format!("{url}?{query}");
        }
        let headers = sigv4::sign(
            &self.keys,
            &sigv4::Request {
                method,
                url: &url,
                region: self.region,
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

    /// The instance ended (once): what couldn't be, in words.
    fn end_instance(&self, ck: &mut Value) -> Option<String> {
        let id = ck["instance"].as_str()?.to_string();
        if ck["ended"] == true {
            return None;
        }
        let r = self.api_call(
            "POST",
            "/instance-operations/terminate",
            Some(json!({"instance_ids": [id]})),
        );
        if matches!(status(&r), 200..=299 | 404) {
            ck["ended"] = json!(true);
            None
        } else {
            Some(format!(
                "{} (end the instance {id} in Lambda's console: it bills until it's ended)",
                why("ending the instance", &r)
            ))
        }
    }

    /// The filesystem's files and then the filesystem deleted: Ok(true) when it's gone, Ok(false) while an instance
    /// still has it, Err with what to do.
    fn delete_filesystem(&self, ck: &Value) -> Result<bool, String> {
        let Some(fs) = ck["fs_id"].as_str() else {
            return Ok(true);
        };
        for key in ["job.tar", "out.tar", "progress.jsonl"] {
            let _ = self.s3_call("DELETE", fs, key, "", json!({}));
        }
        let r = self.api_call("DELETE", &format!("/filesystems/{fs}"), None);
        match status(&r) {
            200..=299 | 404 => Ok(true),
            _ if in_use(&r) => Ok(false),
            _ => Err(format!(
                "{} (delete the filesystem {} in Lambda's console: it holds your clips)",
                why("deleting the filesystem", &r),
                ck["fs_name"].as_str().unwrap_or(fs)
            )),
        }
    }

    /// The instance ended and the filesystem deleted, then `outcome` given: pending while the filesystem is still
    /// held, at most [`CLEAN_WAIT_S`].
    fn wind_up(&self, mut ck: Value, outcome: Value) -> Value {
        let mut left: Vec<String> = ck["left"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(e) = self.end_instance(&mut ck) {
            left.push(e);
        }
        if ck["clean_since"].is_null() {
            ck["clean_since"] = json!(job::now());
        }
        let waited = job::now() - ck["clean_since"].as_f64().unwrap_or(0.0);
        match self.delete_filesystem(&ck) {
            Ok(true) => {}
            Ok(false) if waited < CLEAN_WAIT_S && ck["ended"] == true => {
                ck["phase"] = json!("clean");
                ck["outcome"] = outcome;
                ck["left"] = json!(left);
                ck["message"] = json!("ending the instance, then deleting its filesystem");
                return pending(ck, 30);
            }
            Ok(false) => left.push(format!(
                "the filesystem {} is still attached: delete it in Lambda's console once the instance has ended (it \
                 holds your clips)",
                ck["fs_name"].as_str().unwrap_or("")
            )),
            Err(e) => left.push(e),
        }
        finish(outcome, &left)
    }
}

/// Whether Lambda refused a delete because an instance still has the filesystem.
fn in_use(r: &Value) -> bool {
    let b = net::body_json(r);
    let code = b["error"]["code"].as_str().unwrap_or("");
    code.contains("in-use") || r["body"].as_str().unwrap_or("").contains("in-use")
}

/// The outcome kept in the checkpoint as a reply, with what's left said.
fn finish(outcome: Value, left: &[String]) -> Value {
    if let Some(e) = outcome["error"].as_str() {
        let mut r = job::fail_with(
            if left.is_empty() {
                e.to_string()
            } else {
                format!("{e}; {}", left.join("; "))
            },
            outcome["facts"].clone(),
        );
        if r["facts"].is_null()
            && let Some(o) = r.as_object_mut()
        {
            o.remove("facts");
        }
        return r;
    }
    if outcome["stopped"] == true {
        return if left.is_empty() {
            job::stopped()
        } else {
            fail(left.join("; "))
        };
    }
    let mut facts = outcome["facts"].clone();
    if !left.is_empty() {
        facts["warning"] = json!(left.join("; "));
    }
    job::done("out.tar", facts)
}

fn ctx(job: &Value) -> Result<Ctx<'_>, String> {
    let region = need(job, "region", "The Lambda region")?;
    let s3 = match setting(job, "s3") {
        "" => format!("https://files.{region}.lambda.com"),
        s => s.trim_end_matches('/').to_string(),
    };
    let run = job["params"]["name"].as_str().unwrap_or("job");
    Ok(Ctx {
        api: match setting(job, "api") {
            "" => "https://cloud.lambda.com/api/v1".into(),
            a => a.trim_end_matches('/').to_string(),
        },
        key: need(job, "api_key", "The Lambda API key")?,
        s3,
        region,
        keys: Keys {
            access: need(job, "s3_access_key", "The Filesystem S3 Adapter access key")?.to_string(),
            secret: need(job, "s3_secret_key", "The Filesystem S3 Adapter secret")?.to_string(),
            token: String::new(),
        },
        run: format!("fusion-{}", job::slug(run, 40)),
    })
}

fn max_seconds(job: &Value) -> u64 {
    let h = job["settings"]["max_hours"]
        .as_f64()
        .unwrap_or(4.0)
        .clamp(0.25, 72.0);
    (h * 3600.0) as u64
}

fn instance_type(job: &Value) -> &str {
    match setting(job, "instance_type") {
        "" => "gpu_1x_a10",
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
        "quote" => quote(job, &c),
        "check" => check(job, &c),
        "start" if ck.is_null() => start(job, &c),
        "start" | "poll" if ck["phase"] == "clean" => {
            let outcome = ck["outcome"].clone();
            c.wind_up(ck, outcome)
        }
        "start" | "poll" => poll(&c, ck),
        "stop" => c.wind_up(ck, json!({"stopped": true})),
        other => fail(format!("unknown action `{other}`")),
    }
}

/// The instance type's hourly price (USD) and whether the region has one free now, from Lambda's list.
fn price(job: &Value, c: &Ctx<'_>) -> Result<(f64, bool), String> {
    let t = instance_type(job);
    let r = c.api_call("GET", "/instance-types", None);
    if status(&r) / 100 != 2 {
        return Err(why("asking Lambda its prices", &r));
    }
    let item = &net::body_json(&r)["data"][t];
    let cents = item["instance_type"]["price_cents_per_hour"]
        .as_f64()
        .filter(|p| *p > 0.0)
        .ok_or_else(|| {
            format!("Lambda has no instance type `{t}` (set one in Settings › Plugins › Lambda)")
        })?;
    let free = item["regions_with_capacity_available"]
        .as_array()
        .is_some_and(|a| a.iter().any(|r| r["name"] == c.region));
    Ok((cents / 100.0, free))
}

/// What a run costs an hour, before it starts.
fn quote(job: &Value, c: &Ctx<'_>) -> Value {
    match price(job, c) {
        Ok((usd, free)) => json!({"outputs": {
            "usd_per_hour": usd,
            "max_hours": max_seconds(job) as f64 / 3600.0,
            "estimated": false,
            "what": format!("1 × {} in {}{}", instance_type(job), c.region,
                            if free { "" } else { " (none free there right now: it may not start)" }),
        }}),
        Err(e) => fail(e),
    }
}

/// Whether the settings work, spending (almost) nothing (2026-12-08): the API key reads the instance types, the
/// instance type is there with its price (and free in the region now or not), the SSH key is one Lambda knows, and
/// the Filesystem S3 Adapter keys write, read and delete a small file on a filesystem made for the check and deleted
/// after it (an empty filesystem for a few seconds). No instance is launched.
fn check(job: &Value, c: &Ctx<'_>) -> Value {
    let mut steps = Vec::new();
    let mut extra = json!({});
    let r = c.api_call("GET", "/instance-types", None);
    if status(&r) / 100 != 2 {
        steps.push(step(
            "API key",
            false,
            format!(
                "{} (make a key in Lambda's console › API keys)",
                why("reading Lambda's instance types", &r)
            ),
        ));
        return job::checked(steps, extra);
    }
    let types = net::body_json(&r)["data"].clone();
    steps.push(step(
        "API key",
        true,
        format!(
            "Lambda lists {} instance types",
            types.as_object().map_or(0, |m| m.len())
        ),
    ));
    match price(job, c) {
        Ok((usd, free)) => {
            steps.push(step(
                "Instance type",
                true,
                format!(
                    "{} at ${usd:.2} an hour; {}",
                    instance_type(job),
                    if free {
                        format!("free in {} now", c.region)
                    } else {
                        format!("none free in {} right now (a run may not start)", c.region)
                    }
                ),
            ));
            extra["usd_per_hour"] = json!(usd);
        }
        Err(e) => steps.push(step("Instance type", false, e)),
    }
    let ssh = setting(job, "ssh_key");
    let keys = c.api_call("GET", "/ssh-keys", None);
    let known: Vec<String> = net::body_json(&keys)["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|k| k["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    steps.push(step(
        "SSH key",
        !ssh.is_empty() && known.iter().any(|k| k == ssh),
        if ssh.is_empty() {
            "set the name of one of your SSH keys in Lambda (Lambda needs one on every instance; Fusion doesn't use it)"
                .to_string()
        } else if status(&keys) / 100 != 2 {
            why("listing your SSH keys", &keys)
        } else if known.iter().any(|k| k == ssh) {
            format!("`{ssh}` is one of your keys")
        } else {
            format!(
                "Lambda has no SSH key `{ssh}` (yours: {})",
                if known.is_empty() {
                    "none: add one in Lambda's console".to_string()
                } else {
                    known.join(", ")
                }
            )
        },
    ));
    steps.extend(check_store(c));
    job::checked(steps, extra)
}

/// The S3 Adapter keys against a filesystem made for the check: write, read back and delete a small file; the
/// filesystem deleted.
fn check_store(c: &Ctx<'_>) -> Vec<Value> {
    let mut steps = Vec::new();
    let name = format!("{}-check-{}", c.run, job::now() as u64 % 1_000_000);
    let r = c.api_call(
        "POST",
        "/filesystems",
        Some(json!({"name": name, "region": c.region})),
    );
    let Some(fs) = net::body_json(&r)["data"]["id"]
        .as_str()
        .map(str::to_string)
        .filter(|_| status(&r) / 100 == 2)
    else {
        steps.push(step(
            "Filesystem",
            false,
            format!(
                "{} (the region needs the Filesystem S3 Adapter: us-east-2, us-east-3 or us-midwest-2)",
                why("making a filesystem", &r)
            ),
        ));
        return steps;
    };
    steps.push(step(
        "Filesystem",
        true,
        format!("made {name} in {}", c.region),
    ));
    let body = "Fusion's check of the Lambda Filesystem S3 Adapter keys. Safe to delete.";
    let put = c.s3_call(
        "PUT",
        &fs,
        "check.txt",
        "",
        json!({"body": body, "headers": {"content-type": "text/plain"}}),
    );
    let got = c.s3_call("GET", &fs, "check.txt", "", json!({}));
    let same = got["body"].as_str() == Some(body);
    steps.push(step(
        "S3 keys",
        status(&put) / 100 == 2 && status(&got) / 100 == 2 && same,
        if status(&put) / 100 != 2 {
            format!(
                "{} (make a Filesystem S3 Adapter key for {} in Lambda's console)",
                why("writing a file", &put),
                c.region
            )
        } else if status(&got) / 100 != 2 {
            why("reading it back", &got)
        } else if !same {
            "the file read back isn't the one written".into()
        } else {
            format!("wrote, read back and deleted a file through {}", c.s3)
        },
    ));
    let _ = c.s3_call("DELETE", &fs, "check.txt", "", json!({}));
    let d = c.api_call("DELETE", &format!("/filesystems/{fs}"), None);
    if !matches!(status(&d), 200..=299 | 404) {
        steps.push(step(
            "Clean up",
            false,
            format!(
                "{} (delete the filesystem {name} in Lambda's console)",
                why("deleting the check's filesystem", &d)
            ),
        ));
    }
    steps
}

/// The script cloud-init runs on the instance: wait for the filesystem, unpack the job, train, write the result
/// back (as a part file renamed into place, so Fusion never downloads half of it), then end itself when allowed.
pub fn script(
    mount: &str,
    run: &str,
    command: &str,
    max_s: u64,
    end_with: Option<(&str, &str)>,
) -> String {
    let dir = format!("{mount}/{run}");
    let mut s = format!(
        "#!/bin/bash\nset -u\nfor i in $(seq 1 120); do [ -f {dir}/job.tar ] && break; sleep 5; done\n\
         if [ ! -f {dir}/out.tar ]; then\n  mkdir -p /w && tar -xf {dir}/job.tar -C /w && cd /w && \
         FUSION_RESULT=/w/out.tar FUSION_PROGRESS={dir}/progress.jsonl FUSION_MAX_SECONDS={max_s} timeout {max_s} {command}\n  \
         [ -f /w/out.tar ] && cp /w/out.tar {dir}/out.tar.part && mv {dir}/out.tar.part {dir}/out.tar && sync\nfi\n"
    );
    if let Some((api, key)) = end_with {
        // the instance's id found by its name, then ended: Lambda Stack has python3
        s.push_str(&format!(
            "python3 - <<'PY'\nimport json, urllib.request\napi, key, name = {api:?}, {key:?}, {run:?}\n\
             h = {{'Authorization': 'Bearer ' + key, 'Content-Type': 'application/json'}}\n\
             d = json.load(urllib.request.urlopen(urllib.request.Request(api + '/instances', headers=h)))\n\
             ids = [i['id'] for i in d.get('data', []) if i.get('name') == name]\n\
             if ids: urllib.request.urlopen(urllib.request.Request(api + '/instance-operations/terminate', \
             data=json.dumps({{'instance_ids': ids}}).encode(), headers=h, method='POST'))\nPY\n"
        ));
    }
    s
}

fn start(job: &Value, c: &Ctx<'_>) -> Value {
    let ssh = match need(job, "ssh_key", "The SSH key name (Lambda needs one)") {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let bundle = job["params"]["bundle"].as_str().unwrap_or("job.tar");
    let command = job["params"]["command"].as_str().unwrap_or("sh remote.sh");
    let work = job["work"].as_str().unwrap_or("/work");
    let size = match job::size(work, bundle) {
        Ok(s) => s,
        Err(e) => return fail(format!("the job to upload: {e}")),
    };
    let rate = price(job, c).map(|p| p.0).unwrap_or(0.0);
    // a filesystem's name: a letter first, then letters, digits and `-`, at most 60
    let fs_name = format!("{}-{}", c.run, job::now() as u64 % 1_000_000);
    let r = c.api_call(
        "POST",
        "/filesystems",
        Some(json!({"name": fs_name, "region": c.region})),
    );
    let made = net::body_json(&r)["data"].clone();
    let Some(fs_id) = made["id"]
        .as_str()
        .map(str::to_string)
        .filter(|_| status(&r) / 100 == 2)
    else {
        return fail(why("making a filesystem", &r));
    };
    let mount = made["mount_point"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| format!("/lambda/nfs/{fs_name}"));
    let mut ck = json!({"fs_id": fs_id, "fs_name": fs_name, "run": c.run, "started": job::now(),
                        "max_s": max_seconds(job), "usd_per_hour": 0.0});
    let put = |method: &str, query: &str, extra: Value| {
        c.s3_call(method, &fs_id, "job.tar", query, extra)
    };
    if let Err(e) = upload::put(
        &put,
        &format!("/work/{bundle}"),
        size,
        upload::SINGLE_MAX,
        upload::PART,
    ) {
        return c.wind_up(ck, json!({"error": e}));
    }
    let end_with = (job["settings"]["end_itself"] == true).then_some((c.api.as_str(), c.key));
    let user_data = script(&mount, &c.run, command, max_seconds(job), end_with);
    let mut body = json!({
        "region_name": c.region,
        "instance_type_name": instance_type(job),
        "ssh_key_names": [ssh],
        "file_system_names": [fs_name],
        "name": fs_name,
        "user_data": user_data,
    });
    if !setting(job, "image_family").is_empty() {
        body["image"] = json!({"family": setting(job, "image_family")});
    }
    let r = c.api_call("POST", "/instance-operations/launch", Some(body));
    let Some(instance) = net::body_json(&r)["data"]["instance_ids"][0]
        .as_str()
        .map(str::to_string)
        .filter(|_| status(&r) / 100 == 2)
    else {
        let code = net::body_json(&r)["error"]["code"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let hint = if code.contains("capacity") {
            format!(
                ": no {} is free in {} now (pick another instance type or region)",
                instance_type(job),
                c.region
            )
        } else {
            String::new()
        };
        return c.wind_up(
            ck,
            json!({"error": format!("{}{hint}", why("launching an instance", &r))}),
        );
    };
    ck["instance"] = json!(instance);
    ck["usd_per_hour"] = json!(rate);
    ck["started"] = json!(job::now());
    ck["message"] = json!(format!(
        "instance {instance} starting: a {} in {}",
        instance_type(job),
        c.region
    ));
    pending(ck, 60)
}

fn billed(ck: &Value) -> Value {
    let hours = (job::now() - ck["started"].as_f64().unwrap_or(0.0)) / 3600.0;
    let rate = ck["usd_per_hour"].as_f64().unwrap_or(0.0);
    json!({"hours": hours, "usd_per_hour": rate, "usd": hours * rate})
}

fn poll(c: &Ctx<'_>, mut ck: Value) -> Value {
    let Some(fs) = ck["fs_id"].as_str().map(str::to_string) else {
        return fail("the checkpoint names no filesystem: start again");
    };
    let r = c.s3_call(
        "GET",
        &fs,
        "out.tar",
        "",
        json!({"save_to": "/work/out.tar"}),
    );
    if status(&r) / 100 == 2 && r.get("saved").is_some() {
        let mut facts = billed(&ck);
        facts["bytes"] = r["saved"].clone();
        return c.wind_up(ck, json!({"facts": facts}));
    }
    if status(&r) != 404 && status(&r) != 403 {
        ck["message"] = json!(why("checking for the result", &r));
        return pending(ck, 120);
    }
    let elapsed = job::now() - ck["started"].as_f64().unwrap_or(0.0);
    let max = ck["max_s"].as_f64().unwrap_or(4.0 * 3600.0) + 1800.0;
    if elapsed > max {
        let e = format!(
            "no result after {:.1} hours: the instance was ended",
            elapsed / 3600.0
        );
        return c.wind_up(ck.clone(), json!({"error": e, "facts": billed(&ck)}));
    }
    let id = ck["instance"].as_str().unwrap_or("").to_string();
    let p = c.api_call("GET", &format!("/instances/{id}"), None);
    let state = net::body_json(&p)["data"]["status"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if status(&p) == 404 || matches!(state.as_str(), "terminated" | "terminating" | "preempted") {
        let s = if state.is_empty() { "gone" } else { &state };
        let e = format!("the instance {id} is {s} and wrote no result");
        return c.wind_up(ck.clone(), json!({"error": e, "facts": billed(&ck)}));
    }
    if state == "active" {
        let p = c.s3_call("GET", &fs, "progress.jsonl", "", json!({}));
        job::keep_progress(&mut ck, p["body"].as_str().filter(|_| status(&p) == 200));
    }
    ck["message"] = json!(match state.as_str() {
        "active" => format!("training on Lambda ({:.0} min so far)", elapsed / 60.0),
        "booting" => "the instance is booting".to_string(),
        "unhealthy" => "Lambda says the instance is unhealthy; waiting".to_string(),
        _ => "waiting for Lambda".to_string(),
    });
    pending(ck, 60)
}

#[cfg(test)]
mod tests;
