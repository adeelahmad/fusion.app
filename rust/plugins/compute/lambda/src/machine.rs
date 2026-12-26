//! `machine` (group `compute/machine`, ADR-109, ADR-134): Lambda GPU instances for a pool of rented machines, on the
//! contract `fusion_scale::cloud` reads (`params.action`: quote, check, launch, list, terminate).
//!
//! - **quote**: Lambda's own price for the instance type.
//! - **launch**: one on-demand instance (Lambda has no spot), tagged `fusion:pool=<pool>`, running the start-up
//!   script Fusion wrote. Turning a Lambda instance off isn't documented to end its billing; only ending it through
//!   the API is. So a machine must be able to end itself through the API after the pool's hours, even if Fusion is
//!   off by then, which takes the API key on it: without that setting (`end_itself`) nothing starts.
//! - **list**: the instances with the pool's tag. **terminate**: one already gone is not an error.
//!
//! It needs the API key, an SSH key's name and open ports only; not the filesystem keys that training needs.

use fusion_compute_kit::job::{self, fail, need, setting, step};
use fusion_compute_kit::net::{self, status, why};
use serde_json::{Value, json};

/// The tag a pool's instances carry.
pub const TAG: &str = "fusion:pool";
/// Fusion's link and its mesh.
const PORTS: [(&str, u64); 2] = [("tcp", 8790), ("udp", 4242)];

struct Lambda<'a> {
    api: String,
    key: &'a str,
    region: &'a str,
    kind: &'a str,
}

fn param<'a>(job: &'a Value, key: &str) -> &'a str {
    job["params"][key].as_str().unwrap_or("").trim()
}

fn first(all: [&str; 3]) -> &str {
    all.into_iter().find(|s| !s.is_empty()).unwrap_or("")
}

impl Lambda<'_> {
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let mut req = json!({"method": method, "url": format!("{}{path}", self.api),
            "headers": {"authorization": format!("Bearer {}", self.key), "accept": "application/json"}});
        if let Some(b) = body {
            req["headers"]["content-type"] = json!("application/json");
            req["body"] = json!(b.to_string());
        }
        net::call(&req)
    }

    fn get(&self, path: &str, doing: &str) -> Result<Value, String> {
        let r = self.call("GET", path, None);
        if status(&r) / 100 == 2 {
            Ok(net::body_json(&r)["data"].clone())
        } else {
            Err(why(doing, &r))
        }
    }

    /// The type's price an hour (USD), and whether the region has one free now.
    fn price(&self) -> Result<(f64, bool), String> {
        let item = self.get("/instance-types", "asking Lambda its prices")?[self.kind].clone();
        let cents = item["instance_type"]["price_cents_per_hour"]
            .as_f64()
            .filter(|p| *p > 0.0)
            .ok_or_else(|| {
                format!(
                    "Lambda has no instance type `{}` (set the pool's machine type, such as gpu_1x_a10)",
                    self.kind
                )
            })?;
        let free = item["regions_with_capacity_available"]
            .as_array()
            .is_some_and(|a| a.iter().any(|r| r["name"] == self.region));
        Ok((cents / 100.0, free))
    }

    /// Whether Fusion's ports are open: by the ruleset set (which must be the region's), or the account's global
    /// rules. An instance nobody can reach would be paid for until it's given up on.
    fn open(&self, ruleset: &str) -> Result<String, String> {
        let mut rules =
            self.get("/firewall-rulesets/global", "reading your firewall rules")?["rules"]
                .as_array()
                .cloned()
                .unwrap_or_default();
        if !ruleset.is_empty() {
            let set = self.get(
                &format!("/firewall-rulesets/{ruleset}"),
                "reading the firewall ruleset",
            )?;
            let at = set["region"]["name"].as_str().unwrap_or("");
            if at != self.region {
                return Err(format!(
                    "the firewall ruleset {ruleset} is in {at}, but the machines are in {}",
                    self.region
                ));
            }
            rules.extend(set["rules"].as_array().cloned().unwrap_or_default());
        }
        let open = |proto: &str, port: u64| {
            rules.iter().any(|r| {
                let covers = r["port_range"][0].as_u64().is_some_and(|a| a <= port)
                    && r["port_range"][1].as_u64().is_some_and(|b| b >= port);
                r["protocol"] == "all" || (r["protocol"] == proto && covers)
            })
        };
        let shut: Vec<String> = PORTS
            .iter()
            .filter(|(p, n)| !open(p, *n))
            .map(|(p, n)| format!("{} {n}", p.to_uppercase()))
            .collect();
        if shut.is_empty() {
            Ok("Fusion's link (TCP 8790) and its mesh (UDP 4242) are let in".into())
        } else {
            Err(format!(
                "your Lambda firewall doesn't let in {}: make a ruleset in {} that does (Lambda's console › \
                 Firewall) and put its id in Settings › Plugins › Lambda",
                shut.join(" or "),
                self.region
            ))
        }
    }
}

fn outputs(v: Value) -> Value {
    json!({ "outputs": v })
}

pub fn answer(job: &Value) -> Value {
    let l = match need(job, "api_key", "The Lambda API key")
        .map_err(|e| e.replace("train again", "try again"))
    {
        Ok(key) => Lambda {
            api: match setting(job, "api") {
                "" => "https://cloud.lambda.com/api/v1".into(),
                a => a.trim_end_matches('/').to_string(),
            },
            key,
            region: first([
                setting(job, "machine_region"),
                setting(job, "region"),
                "us-east-3",
            ]),
            kind: first([
                param(job, "machine_type"),
                setting(job, "instance_type"),
                "gpu_1x_a10",
            ]),
        },
        Err(e) => return fail(e),
    };
    let done = match param(job, "action") {
        "quote" => quote(job, &l),
        "check" => Ok(check(job, &l)),
        "launch" => launch(job, &l),
        "list" => list(job, &l),
        "terminate" => terminate(job, &l),
        other => Err(format!(
            "the machine node has no action `{other}` (quote, check, launch, list, terminate)"
        )),
    };
    done.unwrap_or_else(fail)
}

fn no_spot(job: &Value) -> Result<(), String> {
    if job["params"]["spot"] == true {
        return Err("Lambda has no spot machines: turn Spot machines off for this pool".into());
    }
    Ok(())
}

fn quote(job: &Value, l: &Lambda<'_>) -> Result<Value, String> {
    no_spot(job)?;
    let (usd, free) = l.price()?;
    Ok(outputs(json!({
        "usd_per_hour": usd,
        "estimated": false,
        "what": format!("{} in {}{}", l.kind, l.region,
                        if free { "" } else { " (none free there right now: it may not start)" }),
    })))
}

const END_ITSELF: &str = "turn on \"Let the instance end itself\" (Settings › Plugins › Lambda): a Lambda instance \
     bills until it's ended through the API, so without its own way to do that it could bill on while this computer \
     is off. It puts the API key on the machine";

/// Whether the settings work, spending nothing: reads only.
fn check(job: &Value, l: &Lambda<'_>) -> Value {
    let mut steps = Vec::new();
    let mut extra = json!({"machine_type": l.kind});
    if let Err(e) = no_spot(job) {
        steps.push(step("Spot", false, e));
    }
    match l.price() {
        Ok((usd, free)) => {
            extra["usd_per_hour"] = json!(usd);
            steps.push(step(
                "Machine",
                true,
                format!(
                    "{} at ${usd:.2} an hour; {} in {}",
                    l.kind,
                    if free {
                        "free now"
                    } else {
                        "none free right now"
                    },
                    l.region
                ),
            ));
        }
        Err(e) => steps.push(step("Machine", false, e)),
    }
    let ssh = setting(job, "ssh_key");
    steps.push(match l.get("/ssh-keys", "listing your SSH keys") {
        Err(e) => step("SSH key", false, e),
        Ok(keys) => {
            let known = !ssh.is_empty()
                && keys
                    .as_array()
                    .is_some_and(|a| a.iter().any(|k| k["name"] == ssh));
            step(
                "SSH key",
                known,
                if known {
                    format!("`{ssh}` is one of your keys")
                } else {
                    "set the name of one of your SSH keys in Lambda (Lambda needs one on every instance; Fusion \
                     doesn't use it)"
                        .into()
                },
            )
        }
    });
    steps.push(match l.open(setting(job, "machine_firewall")) {
        Ok(s) => step("Firewall", true, s),
        Err(e) => step("Firewall", false, e),
    });
    let ends = job["settings"]["end_itself"] == true;
    steps.push(step(
        "Ends itself",
        ends,
        if ends {
            "a machine ends itself after the pool's hours, even if this computer is off"
        } else {
            END_ITSELF
        },
    ));
    job::checked(steps, extra)
}

/// The start-up script with the machine's own end put first: a timer that ends the instance through the API, and
/// keeps trying. (The script's own `shutdown` timer is called off then: an instance that's only off may bill on.)
pub fn with_end(user_data: &str, api: &str, key: &str, name: &str, seconds: u64) -> String {
    let body = user_data.strip_prefix("#!/bin/sh\n").unwrap_or(user_data);
    let q = |v: &str| Value::from(v).to_string();
    format!(
        "#!/bin/sh\n\
         # Made by Fusion: this Lambda instance ends itself after {seconds} seconds, whatever happens.\n\
         install -d -m 700 /var/lib/fusion-end\n\
         (umask 077; cat > /var/lib/fusion-end/end.py) <<'FUSION_END'\n\
         import json, subprocess, time, urllib.request\n\
         api, key, name = {api}, {key}, {name}\n\
         h = {{'Authorization': 'Bearer ' + key, 'Content-Type': 'application/json'}}\n\
         subprocess.run(['shutdown', '-c'])\n\
         while True:\n    \
             try:\n        \
                 r = urllib.request.Request(api + '/instances', headers=h)\n        \
                 d = json.load(urllib.request.urlopen(r, timeout=60))\n        \
                 ids = [i['id'] for i in d.get('data', []) if i.get('name') == name]\n        \
                 if ids:\n            \
                     b = json.dumps({{'instance_ids': ids}}).encode()\n            \
                     r = urllib.request.Request(api + '/instance-operations/terminate', data=b, headers=h, method='POST')\n            \
                     urllib.request.urlopen(r, timeout=60)\n    \
             except Exception as e:\n        \
                 print('fusion: ending the instance failed, trying again:', type(e).__name__)\n    \
             time.sleep(60)\n\
         FUSION_END\n\
         systemd-run --unit=fusion-end --on-active={seconds}s python3 /var/lib/fusion-end/end.py\n\
         {body}",
        api = q(api),
        key = q(key),
        name = q(name),
    )
}

fn launch(job: &Value, l: &Lambda<'_>) -> Result<Value, String> {
    no_spot(job)?;
    let ssh = need(job, "ssh_key", "The SSH key name (Lambda needs one)")
        .map_err(|e| e.replace("train again", "try again"))?;
    if job["settings"]["end_itself"] != true {
        return Err(END_ITSELF.into());
    }
    let (pool, name) = (param(job, "pool"), param(job, "name"));
    if pool.is_empty() || name.is_empty() {
        return Err("the call names no pool or machine".into());
    }
    let hours = job["params"]["max_hours"]
        .as_f64()
        .filter(|h| *h > 0.0)
        .ok_or("the call says no limit of hours")?
        .min(72.0);
    let firewall = setting(job, "machine_firewall");
    l.open(firewall)?;
    // a minute before the script's own shutdown, which would leave it off and billing
    let seconds = ((hours * 3600.0) as u64).saturating_sub(60).max(60);
    // the name is how the machine finds itself in the list, so it must be the only one
    let name = format!("{}-{}", job::slug(name, 45), job::now() as u64);
    let mut body = json!({
        "region_name": l.region,
        "instance_type_name": l.kind,
        "ssh_key_names": [ssh],
        "name": name,
        "tags": [{"key": TAG, "value": pool}],
        "user_data": with_end(
            job["params"]["user_data"].as_str().unwrap_or(""), &l.api, l.key, &name, seconds),
    });
    if !setting(job, "image_family").is_empty() {
        body["image"] = json!({"family": setting(job, "image_family")});
    }
    if !firewall.is_empty() {
        body["firewall_rulesets"] = json!([{"id": firewall}]);
    }
    let r = l.call("POST", "/instance-operations/launch", Some(body));
    let got = net::body_json(&r);
    match got["data"]["instance_ids"][0].as_str() {
        Some(id) if status(&r) / 100 == 2 => Ok(outputs(json!({ "id": id }))),
        _ => {
            let full = got["error"]["code"]
                .as_str()
                .is_some_and(|c| c.contains("capacity"));
            Err(format!(
                "{}{}",
                why("starting an instance", &r),
                if full {
                    format!(
                        ": no {} is free in {} now (pick another machine type or region)",
                        l.kind, l.region
                    )
                } else {
                    String::new()
                }
            ))
        }
    }
}

fn list(job: &Value, l: &Lambda<'_>) -> Result<Value, String> {
    let pool = param(job, "pool");
    let all = l.get("/instances", "listing your instances")?;
    let machines: Vec<Value> = all
        .as_array()
        .ok_or("Lambda's list of instances can't be read")?
        .iter()
        .filter(|i| {
            i["tags"]
                .as_array()
                .is_some_and(|t| t.iter().any(|t| t["key"] == TAG && t["value"] == pool))
        })
        .map(|i| {
            json!({
                "id": i["id"],
                "name": i["name"].as_str().unwrap_or(""),
                "address": i["ip"].as_str().unwrap_or(""),
                "state": match i["status"].as_str().unwrap_or("") {
                    "booting" => "pending",
                    "terminating" => "stopping",
                    "terminated" => "gone",
                    "preempted" => "interrupted",
                    // `unhealthy` still bills
                    _ => "running",
                },
            })
        })
        .collect();
    Ok(outputs(json!({ "machines": machines })))
}

fn terminate(job: &Value, l: &Lambda<'_>) -> Result<Value, String> {
    let id = param(job, "id");
    if id.is_empty() {
        return Err("the call names no instance".into());
    }
    let r = l.call(
        "POST",
        "/instance-operations/terminate",
        Some(json!({"instance_ids": [id]})),
    );
    let gone = net::body_json(&r)["error"]["code"] == "global/object-does-not-exist";
    if status(&r) / 100 == 2 || gone {
        Ok(outputs(json!({"ok": true})))
    } else {
        Err(format!(
            "{} (it bills until it's ended: Lambda's console ends it too)",
            why(&format!("ending the instance {id}"), &r)
        ))
    }
}

#[cfg(test)]
mod tests {
    //! Against a stand-in for Lambda's API, on this computer: nothing is rented.

    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    const API: &str = "https://cloud.lambda.com/api/v1";

    fn job(action: &str, more: Value) -> Value {
        let mut params = json!({"action": action, "pool": "gpu", "max_hours": 2, "spot": false});
        if let (Some(p), Some(m)) = (params.as_object_mut(), more.as_object()) {
            p.extend(m.clone());
        }
        // no filesystem keys: a pool doesn't need them
        json!({"params": params, "settings": {
            "api_key": "lk-secret", "region": "us-east-3", "machine_region": "us-west-1", "ssh_key": "mine",
            "instance_type": "gpu_1x_a10", "machine_firewall": "fw1", "end_itself": true}})
    }

    fn standin(open: bool) -> Rc<RefCell<Vec<Value>>> {
        let log: Rc<RefCell<Vec<Value>>> = Rc::default();
        let l = log.clone();
        net::fake(move |req| {
            l.borrow_mut().push(req.clone());
            let ok = |v: Value| json!({"status": 200, "headers": {}, "body": json!({"data": v}).to_string()});
            let path = req["url"].as_str().unwrap_or("").replace(API, "");
            match (req["method"].as_str().unwrap_or(""), path.as_str()) {
                ("GET", "/instance-types") => ok(json!({"gpu_1x_a10": {
                    "instance_type": {"price_cents_per_hour": 86},
                    "regions_with_capacity_available": [{"name": "us-west-1"}]}})),
                ("GET", "/ssh-keys") => ok(json!([{"name": "mine"}])),
                ("GET", "/firewall-rulesets/global") => ok(json!({"rules": [
                    {"protocol": "tcp", "port_range": [22, 22]}]})),
                ("GET", "/firewall-rulesets/fw1") => {
                    ok(json!({"region": {"name": "us-west-1"}, "rules":
                    if open { json!([{"protocol": "tcp", "port_range": [8790, 8790]},
                                     {"protocol": "udp", "port_range": [4000, 5000]}]) } else { json!([]) }}))
                }
                ("POST", "/instance-operations/launch") => ok(json!({"instance_ids": ["i-9"]})),
                ("GET", "/instances") => ok(json!([
                    {"id": "i-9", "name": "fusion-gpu-1", "ip": "203.0.113.9", "status": "active",
                     "tags": [{"key": "fusion:pool", "value": "gpu"}]},
                    {"id": "i-8", "name": "b", "status": "preempted",
                     "tags": [{"key": "fusion:pool", "value": "gpu"}]},
                    {"id": "i-7", "name": "someone else's", "ip": "203.0.113.7", "status": "active"}])),
                ("POST", "/instance-operations/terminate") => {
                    json!({"status": 404, "headers": {}, "body":
                    json!({"error": {"code": "global/object-does-not-exist", "message": "no"}}).to_string()})
                }
                (m, p) => {
                    json!({"status": 500, "headers": {}, "body": format!("unexpected {m} {p}")})
                }
            }
        });
        log
    }

    fn launches(log: &Rc<RefCell<Vec<Value>>>) -> Vec<Value> {
        log.borrow()
            .iter()
            .filter(|r| r["url"].as_str().is_some_and(|u| u.ends_with("/launch")))
            .map(|r| serde_json::from_str(r["body"].as_str().unwrap()).unwrap())
            .collect()
    }

    #[test]
    fn a_machine_is_priced_started_listed_and_ended() {
        let log = standin(true);
        let q = answer(&job("quote", json!({})));
        assert_eq!(q["outputs"]["usd_per_hour"], 0.86, "{q}");
        assert_eq!(q["outputs"]["what"], "gpu_1x_a10 in us-west-1");
        let c = answer(&job("check", json!({})));
        assert_eq!(c["outputs"]["ok"], true, "{c}");
        assert!(launches(&log).is_empty(), "a check starts nothing");

        let r = answer(&job(
            "launch",
            json!({"name": "fusion-gpu-1", "user_data": "#!/bin/sh\necho hello\n"}),
        ));
        assert_eq!(r["outputs"]["id"], "i-9", "{r}");
        let sent = launches(&log).remove(0);
        assert_eq!(
            sent["tags"],
            json!([{"key": "fusion:pool", "value": "gpu"}])
        );
        assert_eq!(sent["firewall_rulesets"], json!([{"id": "fw1"}]));
        assert_eq!(sent["region_name"], "us-west-1");
        let name = sent["name"].as_str().unwrap();
        assert!(name.starts_with("fusion-gpu-1-") && name.len() <= 64);
        // it ends itself before the script's own shutdown at two hours, and the timer is set first
        let script = sent["user_data"].as_str().unwrap();
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains("--on-active=7140s"));
        assert!(script.contains(&format!("\"{name}\"")));
        assert!(script.find("systemd-run") < script.find("echo hello"));

        let m = answer(&job("list", json!({})));
        let m = m["outputs"]["machines"].as_array().unwrap().clone();
        assert_eq!(m.len(), 2, "only the pool's own");
        assert_eq!(
            (&m[0]["state"], &m[0]["address"]),
            (&json!("running"), &json!("203.0.113.9"))
        );
        assert_eq!(m[1]["state"], "interrupted");
        let t = answer(&job("terminate", json!({"id": "i-9"})));
        assert_eq!(t["outputs"]["ok"], true, "one already gone is fine: {t}");
    }

    #[test]
    fn nothing_starts_that_could_bill_on_or_never_be_reached() {
        let log = standin(true);
        let start = json!({"name": "fusion-gpu-1", "user_data": "#!/bin/sh\n"});
        let mut j = job("launch", start.clone());
        j["settings"]["end_itself"] = json!(false);
        assert!(answer(&j)["error"].as_str().unwrap().contains("end itself"));
        let mut j = job("launch", start.clone());
        j["params"]["spot"] = json!(true);
        assert!(answer(&j)["error"].as_str().unwrap().contains("no spot"));
        let mut j = job("launch", start.clone());
        j["settings"]["machine_firewall"] = json!("");
        let e = answer(&j)["error"].as_str().unwrap().to_string();
        assert!(e.contains("TCP 8790 or UDP 4242"), "{e}");
        assert!(launches(&log).is_empty());
        let log = standin(false);
        assert!(answer(&job("launch", start))["error"].is_string());
        let c = answer(&job("check", json!({})));
        assert_eq!(c["outputs"]["ok"], false, "{c}");
        assert!(launches(&log).is_empty());
        assert!(!c.to_string().contains("lk-secret"));
    }

    /// The script is read by a real shell, and its Python by a real Python, when they're here; nothing in it runs.
    #[test]
    fn the_end_script_is_well_formed() {
        let s = with_end("#!/bin/sh\necho hi\n", API, "k'\"$x", "n", 60);
        let py = s
            .split("<<'FUSION_END'\n")
            .nth(1)
            .and_then(|r| r.split("FUSION_END\n").next())
            .unwrap();
        let check = |cmd: &str, args: &[&str], text: &str| {
            use std::io::Write;
            let Ok(mut c) = std::process::Command::new(cmd)
                .args(args)
                .stdin(std::process::Stdio::piped())
                .spawn()
            else {
                return;
            };
            c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
            assert!(c.wait().unwrap().success(), "{cmd}: {text}");
        };
        check("sh", &["-n"], &s);
        check(
            "python3",
            &["-I", "-c", "import ast, sys; ast.parse(sys.stdin.read())"],
            py,
        );
    }
}
