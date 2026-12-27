//! What a tunnel's connection does with each request the edge hands over (ADR-140): asked of the server here over
//! HTTP/1.1, and the answer sent back as it comes. It takes the place of cloudflare-quick-tunnel's own proxy, which
//! passes the local socket's bytes on as they are: fine for the MCP server's short JSON answers, but an answer with no
//! `Content-Length` (live updates, a video being made) arrived with HTTP's chunk marks inside it and never ended, and
//! one with no body at all (304, HEAD) held its socket for good. Here a real HTTP client reads the answer.
//!
//! WebSockets and raw TCP aren't used by Fusion: they're answered 501.

use std::time::Duration;

use cloudflare_quick_tunnel::TunnelError;
use cloudflare_quick_tunnel::stream::{
    self, ConnectRequest, ConnectionType, HTTP_HEADER_KEY, HTTP_HOST_KEY, HTTP_METHOD_KEY,
    HTTP_STATUS_KEY,
};
use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::compat::TokioAsyncWriteCompatExt;
use tokio_util::io::ReaderStream;

/// How long the edge has to say what it asks for.
const HEAD_WAIT: Duration = Duration::from_secs(15);
/// Headers that belong to one connection, not to the request or its answer.
const HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

fn hop(name: &str) -> bool {
    HOP.iter().any(|h| name.eq_ignore_ascii_case(h))
}

fn internal(e: impl std::fmt::Display) -> TunnelError {
    TunnelError::Internal(e.to_string())
}

/// The client that asks the server on this computer.
pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())
}

/// Answer the edge's requests on this connection until it closes.
pub async fn serve(conn: quinn::Connection, port: u16, client: reqwest::Client) {
    while let Ok((send, recv)) = conn.accept_bi().await {
        let client = client.clone();
        tokio::spawn(async move {
            // (a request that fails is the visitor's to see: the edge answers 502 for it)
            let _ = inbound(send, recv, port, client).await;
        });
    }
}

async fn inbound(
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    port: u16,
    client: reqwest::Client,
) -> Result<(), TunnelError> {
    let (mut reader, writer) = stream::split(send, recv);
    let request = tokio::time::timeout(HEAD_WAIT, stream::read_connect_request(&mut reader))
        .await
        .map_err(internal)??;
    let mut writer = writer.into_inner();
    forward(&client, port, request, reader.into_inner(), &mut writer).await?;
    writer.finish().map_err(internal)
}

/// The path and query of what the edge asks for (`https://name/path?q`).
fn path_of(dest: &str) -> &str {
    let rest = dest.find("://").map_or(dest, |i| &dest[i + 3..]);
    rest.find('/').map_or("/", |i| &rest[i..])
}

async fn head<W: AsyncWrite + Unpin>(
    out: &mut W,
    status: u16,
    headers: &[(String, String)],
) -> Result<(), TunnelError> {
    let status = status.to_string();
    let mut meta = vec![(HTTP_STATUS_KEY, status.as_str())];
    meta.extend(headers.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    stream::write_connect_response(&mut out.compat_write(), "", &meta).await
}

/// One request: asked of `127.0.0.1:port`, its answer written to `out` as it comes.
async fn forward<R, W>(
    client: &reqwest::Client,
    port: u16,
    request: ConnectRequest,
    body: R,
    out: &mut W,
) -> Result<(), TunnelError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin,
{
    if request.conn_type != ConnectionType::Http {
        return head(out, 501, &[]).await;
    }
    let method =
        reqwest::Method::from_bytes(request.meta(HTTP_METHOD_KEY).unwrap_or("GET").as_bytes())
            .map_err(internal)?;
    let mut ask = client.request(
        method,
        format!("http://127.0.0.1:{port}{}", path_of(&request.dest)),
    );
    if let Some(host) = request.meta(HTTP_HOST_KEY) {
        ask = ask.header(reqwest::header::HOST, host);
    }
    let mut length = None;
    let mut chunked = false;
    for (key, value) in &request.metadata {
        let Some(name) = key
            .strip_prefix(HTTP_HEADER_KEY)
            .and_then(|k| k.strip_prefix(':'))
        else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse::<u64>().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = true;
        } else if !hop(name) && !name.eq_ignore_ascii_case("host") {
            ask = ask.header(name, value);
        }
    }
    ask = match length {
        Some(0) => ask.header(reqwest::header::CONTENT_LENGTH, 0),
        Some(n) => ask
            .header(reqwest::header::CONTENT_LENGTH, n)
            .body(reqwest::Body::wrap_stream(ReaderStream::new(body.take(n)))),
        None if chunked => ask.body(reqwest::Body::wrap_stream(ReaderStream::new(body))),
        None => ask,
    };
    let answer = match ask.send().await {
        Ok(a) => a,
        Err(_) => return head(out, 502, &[]).await,
    };
    let headers: Vec<(String, String)> = answer
        .headers()
        .iter()
        .filter(|(k, _)| !hop(k.as_str()))
        .map(|(k, v)| {
            (
                format!("{HTTP_HEADER_KEY}:{k}"),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    head(out, answer.status().as_u16(), &headers).await?;
    let mut parts = answer.bytes_stream();
    while let Some(part) = parts.next().await {
        out.write_all(&part.map_err(internal)?)
            .await
            .map_err(internal)?;
        out.flush().await.map_err(internal)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, Bytes};
    use axum::extract::Request;
    use axum::response::{IntoResponse, Response};
    use axum::routing::{any, get};

    async fn origin() -> Result<u16, String> {
        let app = axum::Router::new()
            .route(
                "/live",
                get(|| async {
                    let parts = ["data: one\n\n", "data: two\n\n"]
                        .map(|s| Ok::<_, std::io::Error>(Bytes::from_static(s.as_bytes())));
                    Response::new(Body::from_stream(futures_util::stream::iter(parts)))
                }),
            )
            .route(
                "/same",
                get(|| async { axum::http::StatusCode::NOT_MODIFIED }),
            )
            .route(
                "/echo",
                any(|req: Request| async move {
                    let host = req
                        .headers()
                        .get("host")
                        .and_then(|h| h.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    let query = req.uri().query().unwrap_or_default().to_string();
                    let method = req.method().clone();
                    let body = axum::body::to_bytes(req.into_body(), 1 << 20)
                        .await
                        .unwrap_or_default();
                    format!("{method} {host} {query} {}", String::from_utf8_lossy(&body))
                        .into_response()
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(port)
    }

    async fn ask(
        port: u16,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &'static [u8],
    ) -> Result<String, String> {
        let mut metadata = vec![
            (HTTP_METHOD_KEY.to_string(), method.to_string()),
            (HTTP_HOST_KEY.to_string(), "f.example.com".to_string()),
        ];
        for (k, v) in headers {
            metadata.push((format!("{HTTP_HEADER_KEY}:{k}"), (*v).to_string()));
        }
        let request = ConnectRequest {
            dest: format!("https://f.example.com{path}"),
            conn_type: ConnectionType::Http,
            metadata,
        };
        let mut out = Vec::new();
        // (an answer that never ended is what this file is for)
        tokio::time::timeout(
            Duration::from_secs(10),
            forward(&client()?, port, request, body, &mut out),
        )
        .await
        .map_err(|_| format!("{method} {path} never ended"))?
        .map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    #[tokio::test]
    async fn answers_without_a_length_arrive_whole_and_end() -> Result<(), String> {
        let port = origin().await?;
        let live = ask(port, "GET", "/live", &[], b"").await?;
        assert!(live.ends_with("data: one\n\ndata: two\n\n"), "{live:?}");
        assert!(!live.contains("transfer-encoding"), "{live:?}");
        assert!(ask(port, "GET", "/same", &[], b"").await?.contains("304"));
        assert!(ask(port, "HEAD", "/echo", &[], b"").await?.contains("200"));
        Ok(())
    }

    #[tokio::test]
    async fn the_request_arrives_as_it_was_sent() -> Result<(), String> {
        let port = origin().await?;
        let got = ask(
            port,
            "POST",
            "/echo?a=1&b=%2F",
            &[("Content-Length", "5"), ("Connection", "keep-alive")],
            b"hello and more",
        )
        .await?;
        assert!(
            got.ends_with("POST f.example.com a=1&b=%2F hello"),
            "{got:?}"
        );
        let got = ask(
            port,
            "PUT",
            "/echo",
            &[("Transfer-Encoding", "chunked")],
            b"streamed",
        )
        .await?;
        assert!(got.ends_with("PUT f.example.com  streamed"), "{got:?}");
        Ok(())
    }

    #[tokio::test]
    async fn no_server_is_a_502_and_a_websocket_a_501() -> Result<(), String> {
        assert!(ask(1, "GET", "/", &[], b"").await?.contains("502"));
        let mut out = Vec::new();
        let ws = ConnectRequest {
            dest: "https://f.example.com/".into(),
            conn_type: ConnectionType::Websocket,
            metadata: Vec::new(),
        };
        forward(&client()?, 1, ws, &b""[..], &mut out)
            .await
            .map_err(|e| e.to_string())?;
        assert!(String::from_utf8_lossy(&out).contains("501"));
        Ok(())
    }

    #[test]
    fn paths_out_of_addresses() {
        assert_eq!(path_of("https://a.b/c/d?e=1"), "/c/d?e=1");
        assert_eq!(path_of("https://a.b"), "/");
        assert_eq!(path_of("/x"), "/x");
    }
}
