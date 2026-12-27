//! The whole app through a tunnel, behind its sign-in (ADR-140), over HTTP against stand-ins: a password (its
//! page, wrong ones, too many), an OpenID Connect provider whose ID tokens are really signed, GitHub, who is let
//! in, sessions ended, what a tunnel's request may and may not carry, and what no cache may keep. Ports:
//! 18960-18969 (this test's own).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Form, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use fusion_mcp::settings::MemorySecrets;
use fusion_mcp::signin::SignIn;
use fusion_mcp::{app_api::AppApi, server, tools};
use openidconnect::core::{
    CoreEdDsaPrivateSigningKey, CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet,
    CoreJwsSigningAlgorithm,
};
use openidconnect::{JsonWebKeyId, PrivateSigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const HOST: &str = "fusion.example.com";
const QUICK: &str = "a-b-c.trycloudflare.com";
const PASSWORD: &str = "correct horse battery";

fn temp_home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fusion-signin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

async fn serve(port: u16, app: Router) {
    let l = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
}

/// Fusion's MCP port with the sign-in in front of an app that says what it was asked.
struct Fusion {
    port: u16,
    home: std::path::PathBuf,
    signin: Arc<SignIn>,
    logged: Arc<Mutex<Vec<String>>>,
    _running: server::Running,
}

async fn fusion(port: u16, name: &str, github: Option<(String, String)>) -> Fusion {
    let home = temp_home(name);
    let logged: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = logged.clone();
    let signin = SignIn::new(
        home.clone(),
        Arc::new(MemorySecrets::default()),
        Arc::new(move |m: &str| log.lock().unwrap().push(m.to_string())),
        github,
    )
    .unwrap();
    signin.set_app(Arc::new(|req: Request| {
        Box::pin(async move {
            if req.uri().path() == "/api/events" {
                // open for good, as the app's own is
                let said = futures_util::StreamExt::chain(
                    futures_util::stream::iter([Ok::<_, std::io::Error>("data: 1\n\n")]),
                    futures_util::stream::pending(),
                );
                return (
                    [("content-type", "text/event-stream")],
                    axum::body::Body::from_stream(said),
                )
                    .into_response();
            }
            let headers: HashMap<String, String> = req
                .headers()
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string()))
                .collect();
            (
                [
                    ("cache-control", "public, max-age=31536000, immutable"),
                    ("set-cookie", "fusion_token=secret"),
                    ("access-control-allow-origin", "*"),
                ],
                Json(json!({"path": req.uri().to_string(), "method": req.method().as_str(), "headers": headers})),
            )
                .into_response()
        })
    }));
    let gate = Arc::new(server::Gate::default());
    gate.set_token("mcptok");
    gate.allow_host(HOST);
    gate.allow_host(QUICK);
    gate.set_app(Some(signin.clone()));
    let tools = tools::Tools::new(
        AppApi::new("http://127.0.0.1:18969", home.join("web.token")).unwrap(),
        "1",
        None,
    );
    let running = server::start(port, gate, tools).await.unwrap();
    Fusion {
        port,
        home,
        signin,
        logged,
        _running: running,
    }
}

struct Answer {
    status: u16,
    headers: HeaderMap,
    text: String,
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map(|v| v.to_str().unwrap())
            .unwrap_or_default()
    }

    /// A cookie it set: its value.
    fn cookie(&self, name: &str) -> String {
        self.headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().unwrap().strip_prefix(&format!("{name}=")))
            .map(|v| v.split(';').next().unwrap().to_string())
            .next()
            .unwrap_or_default()
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }
}

async fn ended(req: reqwest::RequestBuilder) -> Answer {
    let r = req.send().await.unwrap();
    Answer {
        status: r.status().as_u16(),
        headers: r.headers().clone(),
        text: r.text().await.unwrap(),
    }
}

impl Fusion {
    fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> reqwest::RequestBuilder {
        let mut r = client().request(
            method.parse().unwrap(),
            format!("http://127.0.0.1:{}{path}", self.port),
        );
        if !headers.iter().any(|(k, _)| *k == "host") {
            r = r.header("host", HOST);
        }
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        r
    }

    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Answer {
        ended(self.ask("GET", path, headers)).await
    }

    async fn sign_in(&self, user: &str, password: &str, headers: &[(&str, &str)]) -> Answer {
        ended(self.ask("POST", "/signin/password", headers).form(&[
            ("username", user),
            ("password", password),
            ("next", "/file/12?t=3"),
        ]))
        .await
    }
}

fn with_password() -> Value {
    json!({"settings": {"enabled": true, "password": {"enabled": true, "username": "ali"}}, "password": PASSWORD})
}

#[tokio::test]
async fn a_username_and_password_open_the_app_and_nothing_else_does() {
    let f = fusion(18960, "password", None).await;
    let page = [("accept", "text/html")];
    // closed until the owner opens it, and it can't be opened without a way to sign in
    assert_eq!(f.get("/", &page).await.status, 404);
    assert_eq!(f.get("/signin", &page).await.status, 404);
    let no = f
        .signin
        .put(&json!({"settings": {"enabled": true}}))
        .await
        .unwrap_err();
    assert!(no.contains("without a sign-in"), "{no}");
    let mut short = with_password();
    short["password"] = json!("short");
    assert!(f.signin.put(&short).await.unwrap_err().contains("12"));
    assert!(!f.signin.on());
    f.signin.put(&with_password()).await.unwrap();
    assert!(f.signin.on() && f.signin.open_at(QUICK));
    let kept = std::fs::read_to_string(f.home.join("remote-app.json")).unwrap();
    assert!(!kept.contains("argon2") && !f.signin.view().to_string().contains("argon2"));

    // a page goes to the sign-in, anything else is told; nothing is answered, the app's own files neither
    let r = f.get("/file/12?t=3", &page).await;
    assert_eq!(r.status, 303);
    assert_eq!(r.header("location"), "/signin?next=%2Ffile%2F12%3Ft%3D3");
    for p in [
        "/api/files",
        "/iiif/1/manifest",
        "/public/1",
        "/assets/a.js",
        "/media/1",
        "/",
    ] {
        let r = f.get(p, &[]).await;
        assert_eq!(
            (r.status, r.json()["signin"].as_str()),
            (401, Some("/signin")),
            "{p}"
        );
    }
    // (the app's own token, or the MCP one, isn't a way in)
    let r = f
        .get("/api/files", &[("authorization", "Bearer mcptok")])
        .await;
    assert_eq!(r.status, 401);
    // http goes to https first
    let r = f.get("/signin", &[("x-forwarded-proto", "http")]).await;
    assert_eq!(
        (r.status, r.header("location")),
        (303, "https://fusion.example.com/signin")
    );
    let r = f
        .sign_in("ali", PASSWORD, &[("x-forwarded-proto", "http")])
        .await;
    assert_eq!(r.status, 403);

    let r = f.get("/signin?next=/file/12%3Ft%3D3", &[]).await;
    assert_eq!(r.status, 200);
    assert!(r.text.contains("name=\"password\"") && r.text.contains("value=\"/file/12?t=3\""));
    assert!(!r.text.contains("Continue with"));
    assert!(
        r.header("content-security-policy")
            .contains("frame-ancestors 'none'")
    );
    let r = f.get("/signin?next=%22%3E%3Cscript%3E", &[]).await;
    assert!(!r.text.contains("<script>"));

    let wrong = f.sign_in("ali", "not the password", &[]).await;
    let nobody = f.sign_in("someone", PASSWORD, &[]).await;
    assert_eq!((wrong.status, nobody.status), (401, 401));
    assert_eq!(
        wrong.text, nobody.text,
        "the answer doesn't say which was wrong"
    );
    // another site's form
    let r = f
        .sign_in("ali", PASSWORD, &[("origin", "https://evil.example")])
        .await;
    assert_eq!(r.status, 403);

    let r = f
        .sign_in(
            "ali",
            PASSWORD,
            &[
                ("origin", "https://fusion.example.com"),
                ("cf-connecting-ip", "203.0.113.9"),
            ],
        )
        .await;
    assert_eq!((r.status, r.header("location")), (303, "/file/12?t=3"));
    let set = r.header("set-cookie");
    for part in [
        "__Host-fusion_session=",
        "Secure",
        "HttpOnly",
        "SameSite=Lax",
        "Path=/",
    ] {
        assert!(set.contains(part), "{set}");
    }
    let token = r.cookie("__Host-fusion_session");
    let cookie = format!("theme=dark; __Host-fusion_session={token}");
    let kept = std::fs::read_to_string(f.home.join("remote-app-sessions.json")).unwrap();
    assert!(!kept.contains(&token) && kept.contains("203.0.113.9"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(f.home.join("remote-app-sessions.json")).unwrap();
        assert_eq!(m.permissions().mode() & 0o077, 0);
    }

    // the app gets the request without the caller's credentials or claims, and the answer is no cache's to keep
    let r = f
        .get(
            "/api/files?q=a%20b",
            &[
                ("cookie", &cookie),
                ("authorization", "Bearer guess"),
                ("x-forwarded-host", "evil.example"),
                ("x-forwarded-for", "10.0.0.1"),
                ("cf-connecting-ip", "203.0.113.9"),
                ("range", "bytes=0-9"),
            ],
        )
        .await;
    assert_eq!(r.status, 200);
    let v = r.json();
    assert_eq!(v["path"], "/api/files?q=a%20b");
    let h = &v["headers"];
    for gone in [
        "authorization",
        "cookie",
        "cf-connecting-ip",
        "x-forwarded-for",
    ] {
        assert!(h[gone].is_null(), "{gone}: {h}");
    }
    assert_eq!(h["x-forwarded-host"], HOST);
    assert_eq!(h["x-forwarded-proto"], "https");
    assert_eq!(h["x-fusion-via"], "tunnel");
    assert_eq!(h["range"], "bytes=0-9");
    assert_eq!(
        r.header("cache-control"),
        "private, max-age=31536000, immutable"
    );
    assert_eq!(r.header("cdn-cache-control"), "no-store");
    assert_eq!(r.header("cloudflare-cdn-cache-control"), "no-store");
    assert_eq!(r.header("set-cookie"), "");
    assert_eq!(r.header("access-control-allow-origin"), "");

    // who may come in, and the tunnel, are changed on this computer only
    for (m, p) in [
        ("PUT", "/api/remote-app"),
        ("POST", "/api/remote-app/signout"),
        ("PUT", "/api/mcp/settings"),
        ("POST", "/api/mcp/quick/stop"),
        ("GET", "/api/mcp/token"),
    ] {
        let r = ended(f.ask(m, p, &[("cookie", &cookie), ("x-fusion", "1")])).await;
        assert_eq!(r.status, 403, "{m} {p}");
    }
    assert_eq!(f.get("/api/mcp", &[("cookie", &cookie)]).await.status, 200);
    let r = ended(f.ask("POST", "/api/login", &[("cookie", &cookie)])).await;
    assert_eq!(r.status, 404);
    // the MCP endpoint still asks for its own token
    let r = ended(f.ask("POST", "/mcp", &[("cookie", &cookie)])).await;
    assert_eq!(r.status, 401);
    // at a name that isn't a tunnel's, there's no app
    let r = f
        .get(
            "/api/files",
            &[("cookie", &cookie), ("host", "127.0.0.1:18960")],
        )
        .await;
    assert_eq!(r.status, 404);

    // an open event stream goes on while others sign out, and ends with its own session
    let open = f
        .ask("GET", "/api/events", &[("cookie", &cookie)])
        .send()
        .await
        .unwrap();
    assert_eq!(open.status(), 200);
    let stream = tokio::spawn(open.text());
    f.signin.sign_out(Some("another")).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!stream.is_finished());

    // signing out ends it on this side too; another site can't do it for you
    let r = ended(f.ask("POST", "/api/logout", &[("cookie", &cookie)])).await;
    assert_eq!(r.status, 403);
    let r = ended(f.ask(
        "POST",
        "/api/logout",
        &[("cookie", &cookie), ("x-fusion", "1")],
    ))
    .await;
    assert_eq!(r.status, 200);
    let told = tokio::time::timeout(std::time::Duration::from_secs(5), stream).await;
    assert_eq!(told.unwrap().unwrap().unwrap(), "data: 1\n\n");
    assert_eq!(
        f.get("/api/files", &[("cookie", &cookie)]).await.status,
        401
    );

    // any change to who may come in signs everyone out, and so does closing it
    let r = f.sign_in("ali", PASSWORD, &[]).await;
    let cookie = format!(
        "__Host-fusion_session={}",
        r.cookie("__Host-fusion_session")
    );
    assert_eq!(f.get("/api/x", &[("cookie", &cookie)]).await.status, 200);
    let mut same = with_password();
    same.as_object_mut().unwrap().remove("password");
    f.signin.put(&same).await.unwrap();
    assert_eq!(f.get("/api/x", &[("cookie", &cookie)]).await.status, 200);
    let mut other = with_password();
    other["password"] = json!("another password");
    f.signin.put(&other).await.unwrap();
    assert_eq!(f.get("/api/x", &[("cookie", &cookie)]).await.status, 401);
    f.signin
        .put(&json!({"settings": {"enabled": false, "password": {"enabled": true, "username": "ali"}}}))
        .await
        .unwrap();
    let r = f.sign_in("ali", "another password", &[]).await;
    assert_eq!(r.status, 404);
    std::fs::remove_dir_all(&f.home).unwrap();
}

#[tokio::test]
async fn guessing_is_stopped() {
    let f = fusion(18961, "guess", None).await;
    f.signin.put(&with_password()).await.unwrap();
    let at = |ip: &'static str| [("cf-connecting-ip", ip)];
    for _ in 0..10 {
        assert_eq!(
            f.sign_in("ali", "guess", &at("2001:db8:1:2::1"))
                .await
                .status,
            401
        );
    }
    // the right one neither, from anywhere in that network; other people still can
    let r = f
        .sign_in("ali", PASSWORD, &at("2001:db8:1:2:ffff::9"))
        .await;
    assert_eq!(r.status, 429);
    assert!(r.text.contains("Too many tries"));
    for _ in 0..12 {
        let r = f.sign_in("ali", PASSWORD, &at("203.0.113.7")).await;
        assert_eq!(r.status, 303, "a right password doesn't count as a try");
    }
    let log = f.logged.lock().unwrap().join("\n");
    assert!(
        log.contains("a wrong password from 2001:db8:1:2::"),
        "{log}"
    );
    assert!(!log.contains("guess") && !log.contains(PASSWORD));
    std::fs::remove_dir_all(&f.home).unwrap();
}

#[tokio::test]
async fn a_settings_file_that_cant_be_read_keeps_the_app_closed() {
    let home = temp_home("broken");
    std::fs::write(home.join("remote-app.json"), "{not json").unwrap();
    let s = SignIn::new(
        home.clone(),
        Arc::new(MemorySecrets::default()),
        Arc::new(|_: &str| {}),
        None,
    )
    .unwrap();
    assert!(!s.on() && !s.open_at(HOST));
    assert!(
        s.view()["problem"]
            .as_str()
            .unwrap()
            .contains("isn't valid")
    );
    std::fs::remove_dir_all(&home).unwrap();
}

/// A provider: it signs in whoever `who` says.
#[derive(Clone)]
struct Provider {
    base: String,
    who: Arc<Mutex<Value>>,
    /// code -> nonce, challenge, redirect
    codes: Arc<Mutex<HashMap<String, HashMap<String, String>>>>,
}

fn key() -> CoreEdDsaPrivateSigningKey {
    // PKCS#8 around a made-up Ed25519 seed (nothing uses it but this test)
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend([7u8; 32]);
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let what = "PRIVATE KEY";
    CoreEdDsaPrivateSigningKey::from_ed25519_pem(
        &format!("-----BEGIN {what}-----\n{b64}\n-----END {what}-----\n"),
        Some(JsonWebKeyId::new("k1".into())),
    )
    .unwrap()
}

async fn provider(port: u16) -> Provider {
    let p = Provider {
        base: format!("http://127.0.0.1:{port}"),
        who: Arc::default(),
        codes: Arc::default(),
    };
    let b = p.base.clone();
    let app = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || async move {
                Json(json!({
                    "issuer": b, "authorization_endpoint": format!("{b}/auth"),
                    "token_endpoint": format!("{b}/token"), "jwks_uri": format!("{b}/keys"),
                    "userinfo_endpoint": format!("{b}/me"),
                    "response_types_supported": ["code"], "subject_types_supported": ["public"],
                    "id_token_signing_alg_values_supported": ["EdDSA"],
                }))
            }),
        )
        .route(
            "/keys",
            get(|| async { Json(CoreJsonWebKeySet::new(vec![key().as_verification_key()])) }),
        )
        .route(
            "/token",
            post(
                |State(p): State<Provider>, Form(f): Form<HashMap<String, String>>| async move {
                    let Some(asked) = p.codes.lock().unwrap().remove(&f["code"]) else {
                        return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant"})));
                    };
                    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .encode(Sha256::digest(f["code_verifier"].as_bytes()));
                    assert_eq!(challenge, asked["code_challenge"]);
                    assert_eq!(f["redirect_uri"], asked["redirect_uri"]);
                    let who = p.who.lock().unwrap().clone();
                    let mut claims = json!({"iss": p.base, "aud": ["client-1"], "exp": 4_000_000_000_i64,
                        "iat": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
                        "nonce": asked["nonce"], "sub": "u-1"});
                    for (k, v) in who["token"].as_object().unwrap() {
                        claims[k] = v.clone();
                    }
                    let claims: CoreIdTokenClaims = serde_json::from_value(claims).unwrap();
                    let id = CoreIdToken::new(claims, &key(), CoreJwsSigningAlgorithm::EdDsa, None, None)
                        .unwrap();
                    (
                        StatusCode::OK,
                        Json(json!({"access_token": "at", "token_type": "Bearer", "id_token": id.to_string()})),
                    )
                },
            ),
        )
        .route(
            "/me",
            get(|State(p): State<Provider>| async move {
                Json(p.who.lock().unwrap()["userinfo"].clone())
            }),
        )
        .with_state(p.clone());
    serve(port, app).await;
    p
}

fn query(url: &str) -> HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

/// Off to the provider and back: the callback's answer.
async fn round(f: &Fusion, p: &Provider, who: Value) -> Answer {
    let r = f.get("/signin/start?next=/people/Ali", &[]).await;
    assert_eq!(r.status, 303, "{}", r.text);
    let to = r.header("location").to_string();
    assert!(to.starts_with(&format!("{}/auth?", p.base)), "{to}");
    let q = query(&to);
    assert_eq!(
        q["redirect_uri"],
        "https://fusion.example.com/signin/callback"
    );
    assert_eq!(q["code_challenge_method"], "S256");
    let trip = format!("__Host-fusion_signin={}", r.cookie("__Host-fusion_signin"));
    *p.who.lock().unwrap() = who;
    p.codes.lock().unwrap().insert("c1".into(), q.clone());
    let back = format!("/signin/callback?code=c1&state={}", q["state"]);
    // another browser (someone sent a link of their own sign-in): no
    assert_eq!(f.get(&back, &[]).await.status, 400);
    let other = f.get(&back, &[("cookie", "__Host-fusion_signin=x")]).await;
    assert_eq!(other.status, 400);
    let r = f.get(&back, &[("cookie", &trip)]).await;
    // and it works once
    assert_eq!(f.get(&back, &[("cookie", &trip)]).await.status, 400);
    r
}

#[tokio::test]
async fn an_openid_provider_lets_in_who_the_owner_listed() {
    let f = fusion(18962, "oidc", None).await;
    let p = provider(18963).await;
    let settings = |allowed: Value| {
        json!({"settings": {"enabled": true, "account": {"enabled": true, "provider": "oidc", "issuer": p.base,
               "client_id": "client-1", "allowed": allowed}}, "client_secret": "s"})
    };
    assert!(
        f.signin.put(&settings(json!([]))).await.is_err(),
        "nobody listed"
    );
    assert!(f.signin.put(&settings(json!(["everyone"]))).await.is_err());
    f.signin
        .put(&settings(json!(["Ali@Example.com", "oidc:u-7"])))
        .await
        .unwrap();
    assert!(f.signin.open_at(HOST));
    assert!(
        !f.signin.open_at(QUICK),
        "a provider can't return to a name that changes"
    );
    let page = f.get("/signin", &[]).await.text;
    assert!(page.contains("Continue with 127.0.0.1") && !page.contains("name=\"password\""));

    let r = round(
        &f,
        &p,
        json!({"token": {"email": "ali@example.com", "email_verified": true}}),
    )
    .await;
    assert_eq!((r.status, r.header("location")), (303, "/people/Ali"));
    let cookie = format!(
        "__Host-fusion_session={}",
        r.cookie("__Host-fusion_session")
    );
    assert_eq!(f.get("/api/x", &[("cookie", &cookie)]).await.status, 200);
    assert_eq!(f.signin.view()["sessions"][0]["who"], "ali@example.com");

    // an address the provider hasn't verified is anyone's claim
    let r = round(
        &f,
        &p,
        json!({"token": {"email": "ali@example.com", "email_verified": false}}),
    )
    .await;
    assert_eq!(r.status, 403);
    assert!(r.text.contains("oidc:u-1") && r.cookie("__Host-fusion_session").is_empty());
    let r = round(
        &f,
        &p,
        json!({"token": {"email": "eve@example.com", "email_verified": true}}),
    )
    .await;
    assert_eq!(r.status, 403);
    assert!(r.text.contains("eve@example.com"));
    // by its id, and by the address from userinfo when the token has none
    let r = round(
        &f,
        &p,
        json!({"token": {"sub": "u-7"}, "userinfo": {"sub": "u-7"}}),
    )
    .await;
    assert_eq!(r.status, 303);
    let r = round(
        &f,
        &p,
        json!({"token": {},
        "userinfo": {"sub": "u-1", "email": "ali@example.com", "email_verified": true}}),
    )
    .await;
    assert_eq!(r.status, 303);
    // userinfo about someone else isn't taken
    let r = round(
        &f,
        &p,
        json!({"token": {},
        "userinfo": {"sub": "u-2", "email": "ali@example.com", "email_verified": true}}),
    )
    .await;
    assert_eq!(r.status, 403);
    // tokens for another app, from another provider, for another sign-in, or out of date
    for bad in [
        json!({"aud": ["client-2"]}),
        json!({"iss": "http://127.0.0.1:1"}),
        json!({"nonce": "old"}),
        json!({"exp": 1_000_000_000}),
    ] {
        let mut token = json!({"email": "ali@example.com", "email_verified": true});
        for (k, v) in bad.as_object().unwrap() {
            token[k] = v.clone();
        }
        let r = round(&f, &p, json!({"token": token})).await;
        assert_eq!(r.status, 502, "{bad}: {}", r.text);
        assert!(r.cookie("__Host-fusion_session").is_empty());
    }
    std::fs::remove_dir_all(&f.home).unwrap();
}

#[tokio::test]
async fn github_lets_in_by_a_verified_address() {
    let codes: Arc<Mutex<HashMap<String, String>>> = Arc::default();
    let seen = codes.clone();
    serve(
        18965,
        Router::new()
            .route(
                "/login/oauth/access_token",
                post(move |Form(f): Form<HashMap<String, String>>| async move {
                    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .encode(Sha256::digest(f["code_verifier"].as_bytes()));
                    assert_eq!(challenge, seen.lock().unwrap()["code_challenge"]);
                    assert_eq!((f["client_id"].as_str(), f["client_secret"].as_str()), ("gh-1", "s"));
                    Json(json!({"access_token": "at", "token_type": "bearer", "scope": "user:email"}))
                }),
            )
            .route("/user", get(|| async { Json(json!({"id": 42, "login": "ali", "email": "eve@example.com"})) }))
            .route(
                "/user/emails",
                get(|h: HeaderMap| async move {
                    assert_eq!(h["authorization"], "Bearer at");
                    Json(json!([{"email": "eve@example.com", "verified": false, "primary": false},
                                {"email": "ali@example.com", "verified": true, "primary": true}]))
                }),
            ),
    )
    .await;
    let at = "http://127.0.0.1:18965".to_string();
    let f = fusion(18964, "github", Some((at.clone(), at))).await;
    for (allowed, status) in [
        ("ali@example.com", 303),
        ("github:42", 303),
        ("eve@example.com", 403),
    ] {
        f.signin
            .put(&json!({"settings": {"enabled": true, "account": {"enabled": true, "provider": "github",
                "client_id": "gh-1", "allowed": [allowed]}}, "client_secret": "s"}))
            .await
            .unwrap();
        assert!(
            f.get("/signin", &[])
                .await
                .text
                .contains("Continue with GitHub")
        );
        let r = f.get("/signin/start", &[]).await;
        let q = query(r.header("location"));
        let trip = format!("__Host-fusion_signin={}", r.cookie("__Host-fusion_signin"));
        *codes.lock().unwrap() = q.clone();
        let back = format!("/signin/callback?code=c&state={}", q["state"]);
        let r = f.get(&back, &[("cookie", &trip)]).await;
        assert_eq!(r.status, status, "{allowed}: {}", r.text);
    }
    std::fs::remove_dir_all(&f.home).unwrap();
}
