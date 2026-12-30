//! A notice from the notifier to a device, through a stand-in carrier on this computer: what the carrier sees, what
//! only the device can read, and what happens when the carrier is busy or no longer knows the device.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use fusion_push::devices;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::notify::{More, Notifier, add_forward};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::sec1::ToSec1Point;
use pycompat::{Dict, Py};
use serde_json::{Value, json};

struct Got {
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// A carrier that answers each request with the next status it was given (201 when none is left).
fn carrier(answers: Arc<Mutex<Vec<u16>>>) -> (String, Receiver<Got>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or_default().to_string();
            let mut headers = HashMap::new();
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                let Some((k, v)) = h.trim().split_once(':') else {
                    break;
                };
                headers.insert(k.to_ascii_lowercase(), v.trim().to_string());
            }
            let n: usize = headers
                .get("content-length")
                .map_or(0, |v| v.parse().unwrap());
            let mut body = vec![0; n];
            r.read_exact(&mut body).unwrap();
            let status = answers.lock().unwrap().pop().unwrap_or(201);
            write!(
                s,
                "HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            tx.send(Got {
                path,
                headers,
                body,
            })
            .unwrap();
        }
    });
    (at, rx)
}

/// A browser: its key, its secret, and what it reads.
struct Browser {
    key: p256::SecretKey,
    auth: [u8; 16],
}

impl Browser {
    fn subscription(&self, endpoint: &str) -> Value {
        let public = self.key.public_key().as_affine().to_sec1_point(false);
        json!({"endpoint": endpoint, "keys": {"p256dh": B64.encode(public.as_bytes()), "auth": B64.encode(self.auth)}})
    }

    fn read(&self, body: &[u8]) -> Value {
        let clear = web_push_native::decrypt(body.to_vec(), &self.key, &self.auth).unwrap();
        serde_json::from_slice(&clear).unwrap()
    }
}

fn call(api: &Arc<Api>, route: &str, id: &str, body: Value) -> (u16, Value) {
    let req = Request {
        method: route.split(' ').next().unwrap().into(),
        params: HashMap::from([("id".to_string(), id.to_string())]),
        query: Vec::new(),
        headers: Vec::new(),
        body: body.to_string().into_bytes(),
        scheme: "http".into(),
    };
    match fusion_push::api::route(api, route, &req).unwrap().unwrap() {
        Reply::Json { status, body } => (status, pycompat::to_json(&body)),
        _ => panic!("not JSON"),
    }
}

fn add(n: &Notifier, kind: &str, key: &str, who: &str) {
    let s = |t: &str| Py::Str(t.into());
    let mut d = Dict::new();
    d.insert(s("names"), Py::List(vec![s(who)]));
    let who = who.to_string();
    n.add(
        kind,
        key,
        &|count, _| {
            (
                format!("{who} {count}"),
                "Lunch?\nFrom someone you know".into(),
                Some("/inbox?id=7".into()),
            )
        },
        d,
        More::default(),
    )
    .unwrap();
}

struct Gone(PathBuf);
impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_notice_reaches_the_device_and_only_it_can_read_it() {
    let home = std::env::temp_dir().join(format!("fusion-push-{}", std::process::id()));
    let _gone = Gone(home.clone());
    std::fs::create_dir_all(&home).unwrap();
    let answers = Arc::new(Mutex::new(Vec::new()));
    let (at, got) = carrier(answers.clone());
    // SAFETY: the only test of this process, before it starts any thread that reads the environment
    unsafe { std::env::set_var("FUSION_PUSH_STAND_IN", &at) };
    let mut env = fusion_config::Env::default();
    env.set("HOME", &home.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    let api = Arc::new(Api::new(env, None, None));
    let n = Notifier::open(&home, Box::new(|_| {})).unwrap();
    add_forward(fusion_push::listen(home.clone()));
    let next = |secs: u64| got.recv_timeout(Duration::from_secs(secs));

    // nothing is sent before a device asks for it
    add(&n, "email", "a", "Clara");
    assert!(next(1).is_err());

    let phone = Browser {
        key: p256::SecretKey::generate(),
        auth: *b"sixteen bytes ok",
    };
    let (_, v) = call(&api, "GET /api/push", "", Value::Null);
    let public = B64.decode(v["key"].as_str().unwrap()).unwrap();
    assert_eq!(public.len(), 65);
    let on = |i: usize| {
        (
            v["kinds"][i]["kind"].as_str(),
            v["kinds"][i]["on"].as_bool(),
        )
    };
    assert_eq!(
        [on(0), on(1), on(2), on(3), on(4)],
        [
            (Some("email"), Some(true)),
            (Some("approval"), Some(true)),
            (Some("event"), Some(true)),
            (Some("briefing"), Some(true)),
            (Some("agent"), Some(true))
        ]
    );
    assert_eq!(on(5).1, Some(false));
    // only the makers' own services are sent to
    let here = json!({"subscription": phone.subscription("https://evil.example/x"), "origin": "https://fusion.example.org"});
    let (status, no) = call(&api, "POST /api/push/devices", "", here);
    assert_eq!(status, 400, "{no}");
    let given = json!({"subscription": phone.subscription(&format!("{at}/device-1")), "name": "iPhone",
                       "origin": "https://fusion.example.org/settings/notifications"});
    let (status, v) = call(&api, "POST /api/push/devices", "", given.clone());
    assert_eq!(status, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["devices"][0]["name"], "iPhone");
    assert!(!v.to_string().contains("device-1") && !v.to_string().contains("p256dh"));
    // the same device again is the same device
    let (_, v) = call(&api, "POST /api/push/devices", "", given);
    assert_eq!(
        (
            v["devices"].as_array().unwrap().len(),
            v["id"].as_str().unwrap()
        ),
        (1, id.as_str())
    );

    add(&n, "email", "b", "Clara Moss");
    let g = next(5).unwrap();
    assert_eq!(g.path, "/device-1");
    let h = |k: &str| g.headers.get(k).map(String::as_str).unwrap_or_default();
    assert_eq!(
        (h("urgency"), h("ttl"), h("content-encoding")),
        ("high", "43200", "aes128gcm")
    );
    assert!(!String::from_utf8_lossy(&g.body).contains("Clara"));
    let said = phone.read(&g.body);
    assert_eq!(said["web_push"], 8030);
    let note = &said["notification"];
    assert_eq!(note["title"], "Clara Moss 1");
    assert_eq!(note["navigate"], "https://fusion.example.org/inbox?id=7");
    assert_eq!(
        (&note["data"]["link"], &note["silent"]),
        (&json!("/inbox?id=7"), &json!(false))
    );
    // signed by this Fusion, for this carrier, without the owner's address
    let auth = h("authorization").strip_prefix("vapid t=").unwrap();
    let (token, k) = auth.split_once(", k=").unwrap();
    assert_eq!(B64.decode(k).unwrap(), public);
    let (signed, sig) = token.rsplit_once('.').unwrap();
    VerifyingKey::from_sec1_bytes(&public)
        .unwrap()
        .verify(
            signed.as_bytes(),
            &Signature::from_slice(&B64.decode(sig).unwrap()).unwrap(),
        )
        .unwrap();
    let claims: Value =
        serde_json::from_slice(&B64.decode(signed.split_once('.').unwrap().1).unwrap()).unwrap();
    assert_eq!(claims["aud"], json!(at));
    assert!(claims["sub"].as_str().unwrap().starts_with("https://"));

    // a kind the phone isn't told of, until it is
    add(&n, "transcribed", "c", "A walk");
    assert!(next(1).is_err());
    let (status, v) = call(
        &api,
        "PUT /api/push",
        "",
        json!({"kinds": {"transcribed": true, "email": false}}),
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        call(&api, "PUT /api/push", "", json!({"kinds": {"nope": true}})).0,
        400
    );
    add(&n, "transcribed", "d", "A talk");
    assert_eq!(
        phone.read(&next(5).unwrap().body)["notification"]["title"],
        "A talk 1"
    );
    add(&n, "email", "e", "Clara");
    assert!(next(1).is_err());

    // quiet hours are quiet
    let quiet =
        pycompat::json_loads(r#"{"quiet": {"on": true, "from": "00:00", "to": "00:00"}}"#).unwrap();
    n.save(&quiet).unwrap();
    add(&n, "transcribed", "f", "A song");
    assert!(next(1).is_err());
    n.save(&Py::Dict(Dict::new())).unwrap();

    // a busy carrier is tried again; a wrong key is said on the page; a device that's gone isn't sent to again
    *answers.lock().unwrap() = vec![201, 503];
    add(&n, "transcribed", "g", "A lecture");
    let (first, second) = (next(5).unwrap(), next(9).unwrap());
    assert_eq!(phone.read(&first.body), phone.read(&second.body));
    *answers.lock().unwrap() = vec![410, 403];
    let test = "POST /api/push/devices/{id}/test";
    let (_, v) = call(&api, test, &id, Value::Null);
    assert_eq!(v["sent"], json!(false));
    assert!(
        v["devices"][0]["problem"].as_str().unwrap().contains("403"),
        "{v}"
    );
    let (_, v) = call(&api, test, &id, Value::Null);
    assert_eq!(v["devices"][0]["gone"], json!(true));
    while next(1).is_ok() {}
    add(&n, "transcribed", "h", "A poem");
    assert!(next(1).is_err());

    // for the owner's eyes only
    private(&home.join(devices::FILE));
    private(&home.join(fusion_push::key::FILE));
    assert_eq!(
        call(&api, "DELETE /api/push/devices/{id}", &id, Value::Null).0,
        200
    );
    assert_eq!(
        call(&api, "DELETE /api/push/devices/{id}", &id, Value::Null).0,
        404
    );
}

#[cfg(unix)]
fn private(p: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[cfg(not(unix))]
fn private(p: &Path) {
    assert!(p.is_file());
}

#[test]
fn only_the_makers_services_carry_notices() {
    for (url, who) in [
        ("https://web.push.apple.com/QABC", Some("Apple")),
        ("https://fcm.googleapis.com/fcm/send/x", Some("Google")),
        (
            "https://updates.push.services.mozilla.com/wpush/v2/x",
            Some("Mozilla"),
        ),
        (
            "https://wns2-am3p.notify.windows.com/w/?token=x",
            Some("Microsoft"),
        ),
        ("http://web.push.apple.com/x", None),
        ("https://web.push.apple.com:8443/x", None),
        ("https://web.push.apple.com.evil.example/x", None),
        ("https://evilpush.apple.com/x", None),
        ("https://web.push.apple.com@evil.example/x", None),
        ("https://169.254.169.254/latest", None),
        ("file:///etc/passwd", None),
    ] {
        assert_eq!(devices::carrier(url).ok().map(|c| c.0), who, "{url}");
    }
}
