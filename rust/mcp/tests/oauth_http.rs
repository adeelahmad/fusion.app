//! OAuth for the MCP server end to end (ADR-077): the metadata a client discovers from the 401, dynamic client
//! registration, a client known by its metadata document (as ChatGPT's), the authorization page answered in the
//! app or with the MCP token, PKCE, tokens bound to the address, refresh tokens replaced at each use (an old one
//! used again ends the connection), revoking, disconnecting, and the file that keeps only digests. Ports:
//! 18940-18949 (this test's own).

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine;
use fusion_mcp::oauth::{self, OAuth};
use fusion_mcp::{app_api::AppApi, server, tools};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#;
const CHATGPT: &str = "https://chatgpt.com/oauth/client.json";
const CHATGPT_REDIRECT: &str = "https://chatgpt.com/connector_platform_oauth_redirect";

fn temp_home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pytts-oauth-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("web.token"), "apptok\n").unwrap();
    dir
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

async fn mcp(
    port: u16,
    token: Option<&str>,
    host: Option<&str>,
    msg: &str,
) -> (u16, String, Value) {
    let mut req = client()
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-06-18")
        .body(msg.to_string());
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    if let Some(h) = host {
        req = req.header("Host", h);
    }
    let r = req.send().await.unwrap();
    let status = r.status().as_u16();
    let www = r
        .headers()
        .get("www-authenticate")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    let text = r.text().await.unwrap();
    (
        status,
        www,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn get_json(url: &str) -> (u16, Value) {
    let r = client().get(url).send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

async fn form(url: &str, pairs: &[(&str, &str)]) -> reqwest::Response {
    client().post(url).form(pairs).send().await.unwrap()
}

fn pkce() -> (String, String) {
    let verifier = "v".repeat(20) + "erifier-with-enough-length-for-pkce-0123";
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

fn query(url: &str) -> HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

/// The request id the page carries.
fn request_id(html: &str) -> String {
    let at = html.find("name=\"request\" value=\"").unwrap() + "name=\"request\" value=\"".len();
    html[at..].split('"').next().unwrap().to_string()
}

/// The app's actions, standing in: they say what they were called with.
struct Acts;

#[async_trait::async_trait]
impl fusion_mcp::actions::AppActions for Acts {
    async fn find(&self, what: &str, area: &str) -> String {
        format!("found {what}{area}")
    }
    async fn act(
        &self,
        who: &str,
        name: &str,
        args: &Value,
        reads: bool,
    ) -> Result<String, String> {
        Ok(format!("{who} {name} {args} {reads}"))
    }
    async fn result(&self, _: &str, id: &str) -> Result<String, String> {
        Err(format!("nothing with id {id}"))
    }
    async fn undo(&self, who: &str, step: &str) -> Result<String, String> {
        Ok(format!("{who} {step}"))
    }
}

async fn tool_names(port: u16, token: &str) -> Vec<String> {
    let (_, _, list) = mcp(
        port,
        Some(token),
        None,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
    )
    .await;
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn a_remote_client_connects_with_oauth() {
    let port = 18940;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("flow");
    let gate = Arc::new(server::Gate::default());
    gate.set_token("mcptok");
    let fetched = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = fetched.clone();
    let fetch: oauth::Fetch = Arc::new(move |url: String| {
        seen.lock().unwrap().push(url.clone());
        Box::pin(async move {
            Ok(
                json!({"client_id": url, "client_name": "ChatGPT", "redirect_uris": [CHATGPT_REDIRECT],
                      "token_endpoint_auth_methods_supported": ["none", "private_key_jwt"]}),
            )
        })
    });
    let o = OAuth::new(
        home.clone(),
        "http://127.0.0.1:8765/settings".into(),
        fetch,
        Arc::new(|_: &str| {}),
    );
    gate.set_oauth(Some(o.clone()));
    let tools = tools::Tools::new(
        AppApi::new("http://127.0.0.1:18949", home.join("web.token")).unwrap(),
        "1",
        None,
    )
    .with_actions(Some(Arc::new(Acts)));
    let running = server::start(port, gate.clone(), tools).await.unwrap();

    // 1. the 401 names the resource's metadata, which names the authorization server
    let (status, www, _) = mcp(port, None, None, INIT).await;
    assert_eq!(status, 401);
    let prm_url = format!("{base}/.well-known/oauth-protected-resource/mcp");
    assert!(
        www.contains(&format!("resource_metadata=\"{prm_url}\"")),
        "{www}"
    );
    assert!(www.contains("scope=\"fusion.read\""), "{www}");
    let (s, prm) = get_json(&prm_url).await;
    assert_eq!(s, 200);
    assert_eq!(prm["resource"], format!("{base}/mcp"));
    assert_eq!(prm["authorization_servers"], json!([base]));
    assert_eq!(
        get_json(&format!("{base}/.well-known/oauth-protected-resource"))
            .await
            .1,
        prm
    );
    let (s, asm) = get_json(&format!("{base}/.well-known/oauth-authorization-server")).await;
    assert_eq!(s, 200);
    assert_eq!(asm["issuer"], base);
    assert_eq!(asm["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        asm["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );
    assert_eq!(asm["client_id_metadata_document_supported"], true);
    assert_eq!(asm["authorization_response_iss_parameter_supported"], true);
    // through a tunnel the issuer is the tunnel's https address (an unknown host is still 404)
    let r = client()
        .get(format!("{base}/.well-known/oauth-authorization-server"))
        .header("Host", "mcp.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404);
    gate.allow_host("mcp.example.com");
    let r = client()
        .get(format!("{base}/.well-known/oauth-authorization-server"))
        .header("Host", "mcp.example.com")
        .send()
        .await
        .unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["issuer"], "https://mcp.example.com");
    assert_eq!(v["token_endpoint"], "https://mcp.example.com/oauth/token");

    // 2. dynamic registration: public clients with safe redirect URIs only
    let r = client()
        .post(format!("{base}/oauth/register"))
        .json(&json!({"client_name": "Evil", "redirect_uris": ["http://evil.example/cb"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    let r = client()
        .post(format!("{base}/oauth/register"))
        .json(&json!({"client_name": "Inspector", "redirect_uris": ["http://localhost:6274/oauth/callback"],
                      "token_endpoint_auth_method": "none"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 201);
    let reg: Value = r.json().await.unwrap();
    let cid = reg["client_id"].as_str().unwrap().to_string();
    assert_eq!(reg["token_endpoint_auth_method"], "none");

    // 3. the authorization page: a wrong redirect URI is never followed; no PKCE goes back as an error with iss
    let (verifier, challenge) = pkce();
    let auth = |client_id: &str, redirect: &str, challenge: &str| {
        format!(
            "{base}/oauth/authorize?{}",
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("response_type", "code")
                .append_pair("client_id", client_id)
                .append_pair("redirect_uri", redirect)
                .append_pair("state", "st8")
                .append_pair("code_challenge", challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("scope", "fusion.read")
                .append_pair("resource", &format!("{base}/mcp"))
                .finish()
        )
    };
    let r = client()
        .get(auth(&cid, "http://localhost:6274/other", &challenge))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    let r = client()
        .get(auth(&cid, "http://localhost:6274/oauth/callback", "short"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 303);
    let q = query(r.headers()["location"].to_str().unwrap());
    assert_eq!(q["error"], "invalid_request");
    assert_eq!(q["state"], "st8");
    assert_eq!(q["iss"], base);

    let r = client()
        .get(auth(
            &cid,
            "http://localhost:6274/oauth/callback",
            &challenge,
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert!(
        r.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    let html = r.text().await.unwrap();
    assert!(
        html.contains("Inspector") && html.contains("Allow"),
        "{html}"
    );
    let id = request_id(&html);
    let wait = format!("{base}/oauth/authorize/wait?request={id}");
    assert_eq!(get_json(&wait).await.1["state"], "waiting");

    // 4. the owner allows it in the app; the page gets the redirect with the code, once
    let view = o.view();
    assert_eq!(view["requests"][0]["client"], "Inspector");
    assert_eq!(view["requests"][0]["redirect"], "localhost");
    o.answer(&id, true).unwrap();
    assert!(o.answer(&id, true).is_err(), "answered once");
    let (_, w) = get_json(&wait).await;
    let q = query(w["redirect"].as_str().unwrap());
    assert_eq!(q["state"], "st8");
    assert_eq!(q["iss"], base);
    let code = q["code"].clone();
    assert_eq!(get_json(&wait).await.1["state"], "ended");

    // 5. the token: PKCE checked, the code used once
    let token_url = format!("{base}/oauth/token");
    let bad: Value = form(
        &token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &cid),
            ("redirect_uri", "http://localhost:6274/oauth/callback"),
            ("code_verifier", &"x".repeat(50)),
        ],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(bad["error"], "invalid_grant");
    // (a wrong verifier used the code up: a new one)
    let r = client()
        .get(auth(
            &cid,
            "http://localhost:6274/oauth/callback",
            &challenge,
        ))
        .send()
        .await
        .unwrap();
    let id = request_id(&r.text().await.unwrap());
    o.answer(&id, true).unwrap();
    let code = query(
        get_json(&format!("{base}/oauth/authorize/wait?request={id}"))
            .await
            .1["redirect"]
            .as_str()
            .unwrap(),
    )["code"]
        .clone();
    let r = form(
        &token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &cid),
            ("redirect_uri", "http://localhost:6274/oauth/callback"),
            ("code_verifier", &verifier),
            ("resource", &format!("{base}/mcp")),
        ],
    )
    .await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers()["cache-control"], "no-store");
    let t: Value = r.json().await.unwrap();
    let access = t["access_token"].as_str().unwrap().to_string();
    let refresh = t["refresh_token"].as_str().unwrap().to_string();
    assert!(access.starts_with("fmcp_at_") && refresh.starts_with("fmcp_rt_"));
    assert_eq!(t["token_type"], "Bearer");
    assert_eq!(t["expires_in"], 3600);
    let again: Value = form(
        &token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &cid),
            ("redirect_uri", "http://localhost:6274/oauth/callback"),
            ("code_verifier", &verifier),
        ],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(again["error"], "invalid_grant", "a code works once");

    // 6. the access token opens the endpoint, here only (not through the tunnel's address); tools say they need it
    assert_eq!(mcp(port, Some(&access), None, INIT).await.0, 200);
    assert_eq!(
        mcp(port, Some(&access), Some("mcp.example.com"), INIT)
            .await
            .0,
        401
    );
    assert_eq!(
        mcp(port, Some("mcptok"), None, INIT).await.0,
        200,
        "the MCP token still works"
    );
    let (_, _, list) = mcp(
        port,
        Some(&access),
        None,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
    )
    .await;
    let first = &list["result"]["tools"][0];
    assert_eq!(
        first["_meta"]["securitySchemes"],
        json!([{"type": "oauth2", "scopes": ["fusion.read"]}]),
        "{list}"
    );
    // (fusion.read only: the tools that make datasets are neither listed nor answered, ADR-127)
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"list_datasets"), "{names:?}");
    assert!(!names.contains(&"add_examples"), "{names:?}");
    // (and the tools that start work on the recordings are the owner's own token's only, ADR-133)
    assert!(names.contains(&"partial_recordings"), "{names:?}");
    assert!(!names.contains(&"transcribe_rest"), "{names:?}");
    // (nor may an app that signed in ask which logins there are, ADR-217)
    assert!(!names.contains(&"find_login"), "{names:?}");
    assert!(names.contains(&"person_suggestions"), "{names:?}");
    assert!(!names.contains(&"confirm_person_suggestions"), "{names:?}");
    let (_, _, owner_only) = mcp(
        port,
        Some(&access),
        None,
        r#"{"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"transcribe_rest","arguments":{"all":true}}}"#,
    )
    .await;
    assert_eq!(owner_only["result"]["isError"], true, "{owner_only}");
    let (_, _, refused) = mcp(
        port,
        Some(&access),
        None,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"create_dataset","arguments":{"slug":"x"}}}"#,
    )
    .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(
        refused["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("fusion.datasets"),
        "{refused}"
    );

    // 7. refresh: new tokens; the old refresh token used again ends the connection
    let t2: Value = form(
        &token_url,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", &cid),
        ],
    )
    .await
    .json()
    .await
    .unwrap();
    let access2 = t2["access_token"].as_str().unwrap().to_string();
    assert_ne!(access2, access);
    assert_eq!(
        mcp(port, Some(&access), None, INIT).await.0,
        401,
        "the old access token stopped"
    );
    assert_eq!(mcp(port, Some(&access2), None, INIT).await.0, 200);
    let replay: Value = form(
        &token_url,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", &cid),
        ],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(replay["error"], "invalid_grant");
    assert_eq!(
        mcp(port, Some(&access2), None, INIT).await.0,
        401,
        "the connection ended"
    );

    // 8. ChatGPT: known by its metadata document; allowed with the MCP token typed on the page
    let r = client()
        .get(auth(CHATGPT, CHATGPT_REDIRECT, &challenge))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let id = request_id(&r.text().await.unwrap());
    assert_eq!(fetched.lock().unwrap().as_slice(), [CHATGPT.to_string()]);
    let wrong = form(
        &format!("{base}/oauth/authorize"),
        &[("request", &id), ("token", "nope"), ("action", "allow")],
    )
    .await;
    assert_eq!(wrong.status().as_u16(), 200);
    assert!(
        wrong
            .text()
            .await
            .unwrap()
            .contains("isn&#39;t your MCP token")
    );
    let r = form(
        &format!("{base}/oauth/authorize"),
        &[("request", &id), ("token", "mcptok"), ("action", "allow")],
    )
    .await;
    assert_eq!(r.status().as_u16(), 303);
    let to = r.headers()["location"].to_str().unwrap().to_string();
    assert!(to.starts_with(CHATGPT_REDIRECT), "{to}");
    let q = query(&to);
    assert_eq!(q["iss"], base);
    let t: Value = form(
        &token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &q["code"]),
            ("client_id", CHATGPT),
            ("redirect_uri", CHATGPT_REDIRECT),
            ("code_verifier", &verifier),
        ],
    )
    .await
    .json()
    .await
    .unwrap();
    let chat = t["access_token"].as_str().unwrap().to_string();
    assert_eq!(mcp(port, Some(&chat), None, INIT).await.0, 200);
    // 8a. a proxy stops the page's script (Cloudflare's Rocket Loader did): Continue and a reload do its work
    let html = client()
        .get(auth(CHATGPT, CHATGPT_REDIRECT, &challenge))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        html.contains("<script data-cfasync=\"false\" nonce="),
        "{html}"
    );
    let id = request_id(&html);
    let again = client()
        .get(auth(CHATGPT, CHATGPT_REDIRECT, &challenge))
        .send()
        .await
        .unwrap();
    assert_eq!(request_id(&again.text().await.unwrap()), id);
    assert_eq!(o.view()["requests"].as_array().unwrap().len(), 1);
    let page = format!("{base}/oauth/authorize");
    let go = [("request", id.as_str()), ("action", "continue")];
    let early = form(&page, &go).await;
    assert_eq!(early.status().as_u16(), 200);
    assert!(early.text().await.unwrap().contains("still waiting"));
    o.answer(&id, true).unwrap();
    assert_eq!(o.view()["finishing"][0]["client"], "ChatGPT");
    assert_eq!(o.view()["requests"], json!([]));
    let r = form(&page, &go).await;
    assert_eq!(r.status().as_u16(), 303);
    let to = r.headers()["location"].to_str().unwrap().to_string();
    assert!(query(&to).contains_key("code"), "{to}");
    assert_eq!(o.view()["finishing"], json!([]));
    assert_eq!(form(&page, &go).await.status().as_u16(), 400, "given once");
    for allow in [true, false] {
        let r = client()
            .get(auth(CHATGPT, CHATGPT_REDIRECT, &challenge))
            .send()
            .await
            .unwrap();
        o.answer(&request_id(&r.text().await.unwrap()), allow)
            .unwrap();
        let r = client()
            .get(auth(CHATGPT, CHATGPT_REDIRECT, &challenge))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 303);
        let q = query(r.headers()["location"].to_str().unwrap());
        assert_eq!(q.contains_key("code"), allow);
        assert_eq!(q.contains_key("error"), !allow);
    }
    // 8b. asking for fusion.datasets: the page says so, the tools that make datasets are there, a refresh can't
    // widen what was allowed, and a scope Fusion doesn't give is refused
    let wide = auth(CHATGPT, CHATGPT_REDIRECT, &challenge)
        .replace("scope=fusion.read", "scope=fusion.read+fusion.datasets");
    let html = client()
        .get(&wide)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("make datasets"), "{html}");
    let id = request_id(&html);
    assert_eq!(
        o.view()["requests"][0]["scope"],
        "fusion.read fusion.datasets"
    );
    o.answer(&id, true).unwrap();
    let code = query(
        get_json(&format!("{base}/oauth/authorize/wait?request={id}"))
            .await
            .1["redirect"]
            .as_str()
            .unwrap(),
    )["code"]
        .clone();
    let t: Value = form(
        &token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", CHATGPT),
            ("redirect_uri", CHATGPT_REDIRECT),
            ("code_verifier", &verifier),
        ],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(t["scope"], "fusion.read fusion.datasets");
    let maker = t["access_token"].as_str().unwrap().to_string();
    let (_, _, list) = mcp(
        port,
        Some(&maker),
        None,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
    )
    .await;
    let add = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "add_examples")
        .unwrap_or_else(|| panic!("{list}"));
    assert_eq!(
        add["_meta"]["securitySchemes"],
        json!([{"type": "oauth2", "scopes": ["fusion.read", "fusion.datasets"]}])
    );
    assert_eq!(add["annotations"]["readOnlyHint"], false);
    let narrower: Value = form(
        &token_url,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", t["refresh_token"].as_str().unwrap()),
            ("client_id", CHATGPT),
            ("scope", "fusion.read fusion.admin"),
        ],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(narrower["error"], "invalid_scope");
    let r = client()
        .get(
            auth(CHATGPT, CHATGPT_REDIRECT, &challenge)
                .replace("scope=fusion.read", "scope=fusion.admin"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 303);
    assert_eq!(
        query(r.headers()["location"].to_str().unwrap())["error"],
        "invalid_scope"
    );
    // 8c. doing things (ADR-223): not with what it was allowed so far; once the owner switches it on for this
    // connection, without connecting again; and not any more once it's off. The MCP token always can
    const DO: &str = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"do_action","arguments":{"action":"todo_add","args":{"text":"milk"}}}}"#;
    assert!(
        !tool_names(port, &maker)
            .await
            .iter()
            .any(|n| n == "do_action")
    );
    let (_, _, no) = mcp(port, Some(&maker), None, DO).await;
    assert_eq!(no["result"]["isError"], true, "{no}");
    assert!(
        no["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Can do things in Fusion"),
        "{no}"
    );
    let mine = o.view()["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["scope"] == "fusion.read fusion.datasets")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    o.let_act(&mine, true).unwrap();
    let names = tool_names(port, &maker).await;
    for n in fusion_mcp::actions::TOOLS {
        assert!(names.iter().any(|x| x == n), "{n}: {names:?}");
    }
    let (_, _, yes) = mcp(port, Some(&maker), None, DO).await;
    assert_eq!(
        yes["result"]["content"][0]["text"], r#"ChatGPT todo_add {"text":"milk"} false"#,
        "{yes}"
    );
    o.let_act(&mine, false).unwrap();
    let (_, _, no) = mcp(port, Some(&maker), None, DO).await;
    assert_eq!(no["result"]["isError"], true, "{no}");
    assert!(o.let_act("nobody", true).is_err());
    let (_, _, own) = mcp(port, Some("mcptok"), None, DO).await;
    assert_ne!(own["result"]["isError"], true, "{own}");
    // denied on the page: the error goes back with iss
    let r = client()
        .get(auth(CHATGPT, CHATGPT_REDIRECT, &challenge))
        .send()
        .await
        .unwrap();
    let id = request_id(&r.text().await.unwrap());
    let r = form(
        &format!("{base}/oauth/authorize"),
        &[("request", &id), ("action", "deny")],
    )
    .await;
    let q = query(r.headers()["location"].to_str().unwrap());
    assert_eq!(q["error"], "access_denied");
    assert_eq!(q["iss"], base);

    // 9. the file keeps digests only; disconnecting in the app ends the tokens; it survives a restart
    let saved = std::fs::read_to_string(home.join(oauth::FILE)).unwrap();
    assert!(
        !saved.contains(&chat) && !saved.contains("fmcp_rt_") && saved.contains("ChatGPT"),
        "{saved}"
    );
    let again = OAuth::new(
        home.clone(),
        String::new(),
        oauth::https_fetch(),
        Arc::new(|_: &str| {}),
    );
    assert!(again.access_ok(&chat, &base));
    assert_eq!(
        o.view()["apps"].as_array().unwrap().len(),
        2,
        "two connections of ChatGPT"
    );
    o.disconnect(CHATGPT).unwrap();
    assert_eq!(mcp(port, Some(&chat), None, INIT).await.0, 401);
    assert_eq!(mcp(port, Some(&maker), None, INIT).await.0, 401);
    assert!(o.view()["apps"].as_array().unwrap().is_empty());

    // 10. revoking (RFC 7009) answers 200 for any token
    assert_eq!(
        form(&format!("{base}/oauth/revoke"), &[("token", "whatever")])
            .await
            .status()
            .as_u16(),
        200
    );

    running.stop().await;
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn without_oauth_the_paths_are_not_there() {
    let home = temp_home("off");
    let gate = Arc::new(server::Gate::default());
    gate.set_token("mcptok");
    let tools = tools::Tools::new(
        AppApi::new("http://127.0.0.1:18948", home.join("web.token")).unwrap(),
        "1",
        None,
    );
    let running = server::start(18941, gate, tools).await.unwrap();
    assert_eq!(
        get_json("http://127.0.0.1:18941/.well-known/oauth-authorization-server")
            .await
            .0,
        404
    );
    let (status, www, _) = mcp(18941, None, None, INIT).await;
    assert_eq!((status, www.as_str()), (401, "Bearer realm=\"Fusion\""));
    running.stop().await;
    let _ = std::fs::remove_dir_all(&home);
}
