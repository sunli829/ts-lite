//! Hyper 1.x + `tokio-rustls` HTTP/1.1, HTTPS, and HTTP/2 (`h2c` & `h2`) server
//! and client engine.

use std::{
    collections::HashMap,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    task::{Context, Poll},
};

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, Request, Response, StatusCode, Version};
use http_body_util::{BodyExt, Full};
use hyper::{
    body::{Body, Frame, Incoming},
    service::service_fn,
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder as AutoServerBuilder,
};
use serde::{Deserialize, Serialize};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch, Mutex as AsyncMutex, Notify},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tsl_native::HostError;
use tsl_std_core::tokio_handle;

use crate::{
    tcp_udp::{addr_info, alloc_id},
    tls::{build_client_config, build_server_config, parse_server_name},
};

/// Streaming Hyper response body fed from JS via `httpRespondChunk` /
/// `httpRespondEnd`.
struct ChannelBody {
    rx: mpsc::UnboundedReceiver<Frame<Bytes>>,
}

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(frame)) => Poll::Ready(Some(Ok(frame))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[derive(Serialize)]
struct IncomingReqMeta {
    req_id: i32,
    method: String,
    url: String,
    http_version: String,
    scheme: String,
    authority: String,
    headers: Vec<(String, String)>,
}

struct IncomingReq {
    meta: IncomingReqMeta,
    body: Vec<u8>,
}

struct ResponseHead {
    status: u16,
    headers: Vec<(String, String)>,
}

struct PendingResponse {
    head_tx: Option<oneshot::Sender<ResponseHead>>,
    body_tx: Option<mpsc::UnboundedSender<Frame<Bytes>>>,
}

struct HttpServerEntry {
    local: SocketAddr,
    rx: Arc<AsyncMutex<mpsc::UnboundedReceiver<IncomingReq>>>,
    closed: Arc<AtomicBool>,
    close_notify: Arc<Notify>,
}

struct H2SessionEntry {
    sender: hyper::client::conn::http2::SendRequest<Full<Bytes>>,
    scheme: String,
    authority: String,
    alpn: String,
}

struct HttpEngineState {
    servers: HashMap<i32, HttpServerEntry>,
    pending_resps: HashMap<i32, PendingResponse>,
    h2_sessions: HashMap<i32, H2SessionEntry>,
    aborts: HashMap<i32, watch::Sender<bool>>,
}

fn engine() -> &'static Mutex<HttpEngineState> {
    static ENGINE: OnceLock<Mutex<HttpEngineState>> = OnceLock::new();
    ENGINE.get_or_init(|| {
        Mutex::new(HttpEngineState {
            servers: HashMap::new(),
            pending_resps: HashMap::new(),
            h2_sessions: HashMap::new(),
            aborts: HashMap::new(),
        })
    })
}

fn version_str(v: Version) -> &'static str {
    match v {
        Version::HTTP_09 => "0.9",
        Version::HTTP_10 => "1.0",
        Version::HTTP_11 => "1.1",
        Version::HTTP_2 => "2.0",
        Version::HTTP_3 => "3.0",
        _ => "1.1",
    }
}

fn pack_meta_and_body(meta_json: &str, body: &[u8]) -> Vec<u8> {
    let mb = meta_json.as_bytes();
    let mut out = Vec::with_capacity(4 + mb.len() + body.len());
    out.extend_from_slice(&(mb.len() as u32).to_le_bytes());
    out.extend_from_slice(mb);
    out.extend_from_slice(body);
    out
}

async fn handle_hyper_request(
    req: Request<Incoming>,
    is_tls: bool,
    tx: mpsc::UnboundedSender<IncomingReq>,
) -> Result<Response<ChannelBody>, std::convert::Infallible> {
    let method = req.method().to_string();
    let uri = req.uri();
    let url = uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let http_version = version_str(req.version()).to_string();
    let scheme = uri
        .scheme_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| if is_tls { "https" } else { "http" }.to_string());
    let authority = uri
        .authority()
        .map(|a| a.as_str().to_string())
        .or_else(|| {
            req.headers()
                .get(http::header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();
    let body = match req.into_body().collect().await {
        Ok(collected) => collected.to_bytes().to_vec(),
        Err(_) => Vec::new(),
    };

    let req_id = alloc_id();
    let (head_tx, head_rx) = oneshot::channel::<ResponseHead>();
    let (body_tx, body_rx) = mpsc::unbounded_channel::<Frame<Bytes>>();
    engine().lock().unwrap().pending_resps.insert(
        req_id,
        PendingResponse {
            head_tx: Some(head_tx),
            body_tx: Some(body_tx),
        },
    );

    let incoming = IncomingReq {
        meta: IncomingReqMeta {
            req_id,
            method,
            url,
            http_version,
            scheme,
            authority,
            headers,
        },
        body,
    };

    if tx.send(incoming).is_err() {
        engine().lock().unwrap().pending_resps.remove(&req_id);
        let (_, empty_rx) = mpsc::unbounded_channel();
        let mut resp = Response::new(ChannelBody { rx: empty_rx });
        *resp.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        return Ok(resp);
    }

    match head_rx.await {
        Ok(head) => {
            let mut builder = Response::builder()
                .status(StatusCode::from_u16(head.status).unwrap_or(StatusCode::OK));
            for (k, v) in head.headers {
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(k.as_bytes()),
                    HeaderValue::from_str(&v),
                ) {
                    builder = builder.header(hn, hv);
                }
            }
            let resp = builder
                .body(ChannelBody { rx: body_rx })
                .unwrap_or_else(|_| {
                    let (_, empty_rx) = mpsc::unbounded_channel();
                    Response::new(ChannelBody { rx: empty_rx })
                });
            Ok(resp)
        }
        Err(_) => {
            let (_, empty_rx) = mpsc::unbounded_channel();
            let mut resp = Response::new(ChannelBody { rx: empty_rx });
            *resp.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            Ok(resp)
        }
    }
}

/// Starts a Hyper HTTP/1.1, HTTPS, or HTTP/2 server.
/// `mode`: `"http1"` | `"https"` | `"h2c"` | `"h2"` | `"auto"`
pub fn http_server_listen(
    host: &str,
    port: i32,
    mode: &str,
    cert_pem: &str,
    key_pem: &str,
) -> Result<i32, HostError> {
    let is_tls = matches!(mode, "https" | "h2");
    let tls_acceptor = if is_tls {
        let alpn = match mode {
            "h2" => vec![b"h2".to_vec(), b"http/1.1".to_vec()],
            _ => vec![b"http/1.1".to_vec(), b"h2".to_vec()],
        };
        Some(TlsAcceptor::from(build_server_config(
            cert_pem, key_pem, alpn,
        )?))
    } else {
        None
    };

    let bind_host = if host.is_empty() { "0.0.0.0" } else { host };
    let addr = format!("{bind_host}:{port}");
    let std_listener = std::net::TcpListener::bind(&addr)
        .map_err(|e| HostError::msg(format!("listen {addr} failed: {e}")))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| HostError::msg(format!("set_nonblocking failed: {e}")))?;
    let local = std_listener
        .local_addr()
        .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;

    let handle = tokio_handle();
    let listener = {
        let _guard = handle.enter();
        TcpListener::from_std(std_listener)
            .map_err(|e| HostError::msg(format!("tokio listener init failed: {e}")))?
    };

    let (tx, rx) = mpsc::unbounded_channel::<IncomingReq>();
    let closed = Arc::new(AtomicBool::new(false));
    let close_notify = Arc::new(Notify::new());
    let mode_owned = mode.to_string();

    let closed_bg = closed.clone();
    let notify_bg = close_notify.clone();
    handle.spawn(async move {
        loop {
            let accept_res = tokio::select! {
                _ = notify_bg.notified() => break,
                res = listener.accept() => res,
            };
            let Ok((tcp, _)) = accept_res else {
                if closed_bg.load(Ordering::Acquire) {
                    break;
                }
                continue;
            };
            let tx_conn = tx.clone();
            let acceptor_conn = tls_acceptor.clone();
            let mode_conn = mode_owned.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let tx_req = tx_conn.clone();
                    handle_hyper_request(req, is_tls, tx_req)
                });
                if let Some(acceptor) = acceptor_conn {
                    let Ok(tls_stream) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let io = TokioIo::new(tls_stream);
                    let builder = AutoServerBuilder::new(TokioExecutor::new());
                    let _ = builder.serve_connection(io, svc).await;
                } else {
                    let io = TokioIo::new(tcp);
                    match mode_conn.as_str() {
                        "http1" => {
                            let _ = hyper::server::conn::http1::Builder::new()
                                .keep_alive(true)
                                .serve_connection(io, svc)
                                .await;
                        }
                        "h2c" => {
                            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                                .serve_connection(io, svc)
                                .await;
                        }
                        _ => {
                            let builder = AutoServerBuilder::new(TokioExecutor::new());
                            let _ = builder.serve_connection(io, svc).await;
                        }
                    }
                }
            });
        }
    });

    let id = alloc_id();
    engine().lock().unwrap().servers.insert(
        id,
        HttpServerEntry {
            local,
            rx: Arc::new(AsyncMutex::new(rx)),
            closed,
            close_notify,
        },
    );
    Ok(id)
}

pub fn http_server_addr(id: i32) -> Result<Vec<String>, HostError> {
    let st = engine().lock().unwrap();
    let entry = st
        .servers
        .get(&id)
        .ok_or_else(|| HostError::msg("invalid HTTP server id"))?;
    Ok(addr_info(entry.local))
}

pub async fn http_server_next_request(id: i32) -> Result<Vec<u8>, HostError> {
    let (rx, closed, notify) = {
        let st = engine().lock().unwrap();
        let Some(entry) = st.servers.get(&id) else {
            return Ok(Vec::new());
        };
        (
            entry.rx.clone(),
            entry.closed.clone(),
            entry.close_notify.clone(),
        )
    };
    if closed.load(Ordering::Acquire) {
        return Ok(Vec::new());
    }
    let mut guard = rx.lock().await;
    tokio::select! {
        _ = notify.notified() => Ok(Vec::new()),
        item = guard.recv() => match item {
            Some(req) => {
                let meta_json = serde_json::to_string(&req.meta)
                    .map_err(|e| HostError::msg(format!("JSON serialize failed: {e}")))?;
                Ok(pack_meta_and_body(&meta_json, &req.body))
            }
            None => Ok(Vec::new()),
        }
    }
}

pub fn http_server_close(id: i32) {
    let entry = engine().lock().unwrap().servers.remove(&id);
    if let Some(entry) = entry {
        entry.closed.store(true, Ordering::Release);
        entry.close_notify.notify_waiters();
    }
}

pub fn http_respond_head(req_id: i32, status: i32, headers_json: &str) -> Result<(), HostError> {
    let headers: Vec<(String, String)> = if headers_json.is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(headers_json)
            .map_err(|e| HostError::type_error(format!("invalid headers JSON: {e}")))?
    };
    let mut st = engine().lock().unwrap();
    if let Some(pending) = st.pending_resps.get_mut(&req_id) {
        if let Some(tx) = pending.head_tx.take() {
            let _ = tx.send(ResponseHead {
                status: status as u16,
                headers,
            });
        }
    }
    Ok(())
}

pub fn http_respond_chunk(req_id: i32, chunk: &[u8]) {
    let st = engine().lock().unwrap();
    if let Some(pending) = st.pending_resps.get(&req_id) {
        if let Some(tx) = &pending.body_tx {
            if !chunk.is_empty() {
                let _ = tx.send(Frame::data(Bytes::copy_from_slice(chunk)));
            }
        }
    }
}

pub fn http_respond_end(req_id: i32, final_chunk: &[u8]) {
    let pending = engine().lock().unwrap().pending_resps.remove(&req_id);
    if let Some(mut pending) = pending {
        if let Some(head_tx) = pending.head_tx.take() {
            let _ = head_tx.send(ResponseHead {
                status: 200,
                headers: Vec::new(),
            });
        }
        if let Some(body_tx) = pending.body_tx.take() {
            if !final_chunk.is_empty() {
                let _ = body_tx.send(Frame::data(Bytes::copy_from_slice(final_chunk)));
            }
            drop(body_tx);
        }
    }
}

// ============================================================================
// Hyper HTTP/1.1, HTTPS, and HTTP/2 Client
// ============================================================================

#[derive(Deserialize)]
struct HeaderPair(String, String);

#[derive(Serialize)]
struct ClientRespMeta {
    status: u16,
    status_message: String,
    http_version: String,
    headers: Vec<(String, String)>,
}

fn parse_url_parts(raw_url: &str) -> Result<(String, String, u16, String), HostError> {
    let uri: http::Uri = raw_url
        .parse()
        .map_err(|e| HostError::type_error(format!("Invalid URL '{raw_url}': {e}")))?;
    let scheme = uri.scheme_str().unwrap_or("http").to_ascii_lowercase();
    let host = uri
        .host()
        .ok_or_else(|| HostError::type_error(format!("Missing host in URL '{raw_url}'")))?
        .to_string();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = uri.port_u16().unwrap_or(default_port);
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    Ok((scheme, host, port, path_and_query))
}

#[allow(clippy::too_many_arguments)]
fn build_client_request(
    method: &str,
    scheme: &str,
    host: &str,
    port: u16,
    path_and_query: &str,
    headers_json: &str,
    body: Vec<u8>,
    is_h2: bool,
) -> Result<Request<Full<Bytes>>, HostError> {
    let m = Method::from_bytes(method.as_bytes())
        .map_err(|e| HostError::type_error(format!("Invalid HTTP method '{method}': {e}")))?;
    let authority = if (scheme == "http" && port == 80) || (scheme == "https" && port == 443) {
        host.to_string()
    } else {
        format!("{host}:{port}")
    };
    let uri_str = if is_h2 {
        format!("{scheme}://{authority}{path_and_query}")
    } else {
        path_and_query.to_string()
    };
    let mut builder = Request::builder().method(m).uri(uri_str);
    let mut has_host = false;
    if !headers_json.is_empty() {
        let pairs: Vec<HeaderPair> = serde_json::from_str(headers_json)
            .map_err(|e| HostError::type_error(format!("Invalid headers JSON: {e}")))?;
        for HeaderPair(k, v) in pairs {
            if k.starts_with(':') {
                continue;
            }
            if k.eq_ignore_ascii_case("host") {
                has_host = true;
                if is_h2 {
                    continue;
                }
            }
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(&v),
            ) {
                builder = builder.header(hn, hv);
            }
        }
    }
    if !is_h2 && !has_host {
        builder = builder.header(http::header::HOST, authority);
    }
    builder
        .body(Full::new(Bytes::from(body)))
        .map_err(|e| HostError::msg(format!("Failed to build HTTP request: {e}")))
}

async fn collect_client_response(resp: Response<Incoming>) -> Result<Vec<u8>, HostError> {
    let status = resp.status();
    let version = version_str(resp.version()).to_string();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();
    let body = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| HostError::msg(format!("Failed to read HTTP response body: {e}")))?
        .to_bytes();
    let meta = ClientRespMeta {
        status: status.as_u16(),
        status_message: status.canonical_reason().unwrap_or("").to_string(),
        http_version: version,
        headers,
    };
    let meta_json = serde_json::to_string(&meta)
        .map_err(|e| HostError::msg(format!("JSON serialize failed: {e}")))?;
    Ok(pack_meta_and_body(&meta_json, &body))
}

#[allow(clippy::too_many_arguments)]
pub async fn http_client_request(
    method: String,
    url: String,
    headers_json: String,
    body: Vec<u8>,
    protocol: String,
    ca_pem: String,
    reject_unauthorized: bool,
) -> Result<Vec<u8>, HostError> {
    let (scheme, host, port, path_and_query) = parse_url_parts(&url)?;
    let tcp = TcpStream::connect(format!("{host}:{port}"))
        .await
        .map_err(|e| HostError::msg(format!("connect {host}:{port} failed: {e}")))?;

    if scheme == "https" {
        let alpn = match protocol.as_str() {
            "http1" => vec![b"http/1.1".to_vec()],
            "h2" => vec![b"h2".to_vec()],
            _ => vec![b"h2".to_vec(), b"http/1.1".to_vec()],
        };
        let cfg = build_client_config(&ca_pem, reject_unauthorized, alpn)?;
        let connector = TlsConnector::from(cfg);
        let sni = parse_server_name(&host)?;
        let tls_stream = connector
            .connect(sni, tcp)
            .await
            .map_err(|e| HostError::msg(format!("TLS handshake failed: {e}")))?;
        let negotiated_h2 = tls_stream
            .get_ref()
            .1
            .alpn_protocol()
            .is_some_and(|p| p == b"h2");
        let io = TokioIo::new(tls_stream);
        if negotiated_h2 {
            let (mut sender, conn) =
                hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
                    .await
                    .map_err(|e| HostError::msg(format!("HTTP/2 handshake failed: {e}")))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let req = build_client_request(
                &method,
                &scheme,
                &host,
                port,
                &path_and_query,
                &headers_json,
                body,
                true,
            )?;
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| HostError::msg(format!("HTTP/2 request failed: {e}")))?;
            collect_client_response(resp).await
        } else {
            let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
                .await
                .map_err(|e| HostError::msg(format!("HTTP/1.1 handshake failed: {e}")))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let req = build_client_request(
                &method,
                &scheme,
                &host,
                port,
                &path_and_query,
                &headers_json,
                body,
                false,
            )?;
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| HostError::msg(format!("HTTP/1.1 request failed: {e}")))?;
            collect_client_response(resp).await
        }
    } else {
        let io = TokioIo::new(tcp);
        if protocol == "h2c" || protocol == "h2" {
            let (mut sender, conn) =
                hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
                    .await
                    .map_err(|e| HostError::msg(format!("HTTP/2 h2c handshake failed: {e}")))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let req = build_client_request(
                &method,
                &scheme,
                &host,
                port,
                &path_and_query,
                &headers_json,
                body,
                true,
            )?;
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| HostError::msg(format!("HTTP/2 request failed: {e}")))?;
            collect_client_response(resp).await
        } else {
            let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
                .await
                .map_err(|e| HostError::msg(format!("HTTP/1.1 handshake failed: {e}")))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let req = build_client_request(
                &method,
                &scheme,
                &host,
                port,
                &path_and_query,
                &headers_json,
                body,
                false,
            )?;
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| HostError::msg(format!("HTTP/1.1 request failed: {e}")))?;
            collect_client_response(resp).await
        }
    }
}

// ============================================================================
// Persistent HTTP/2 Client Session (`node:http2.connect`)
// ============================================================================

pub async fn h2_connect(
    url: String,
    ca_pem: String,
    reject_unauthorized: bool,
) -> Result<i32, HostError> {
    let (scheme, host, port, _) = parse_url_parts(&url)?;
    let authority = if (scheme == "http" && port == 80) || (scheme == "https" && port == 443) {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    let tcp = TcpStream::connect(format!("{host}:{port}"))
        .await
        .map_err(|e| HostError::msg(format!("HTTP/2 connect {host}:{port} failed: {e}")))?;

    let (sender, alpn) = if scheme == "https" {
        let cfg = build_client_config(&ca_pem, reject_unauthorized, vec![b"h2".to_vec()])?;
        let connector = TlsConnector::from(cfg);
        let sni = parse_server_name(&host)?;
        let tls_stream = connector
            .connect(sni, tcp)
            .await
            .map_err(|e| HostError::msg(format!("HTTP/2 TLS handshake failed: {e}")))?;
        let negotiated = tls_stream
            .get_ref()
            .1
            .alpn_protocol()
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .unwrap_or_else(|| "h2".to_string());
        let io = TokioIo::new(tls_stream);
        let (sender, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
            .await
            .map_err(|e| HostError::msg(format!("HTTP/2 handshake failed: {e}")))?;
        tokio_handle().spawn(async move {
            let _ = conn.await;
        });
        (sender, negotiated)
    } else {
        let io = TokioIo::new(tcp);
        let (sender, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
            .await
            .map_err(|e| HostError::msg(format!("HTTP/2 h2c handshake failed: {e}")))?;
        tokio_handle().spawn(async move {
            let _ = conn.await;
        });
        (sender, "h2c".to_string())
    };

    let id = alloc_id();
    engine().lock().unwrap().h2_sessions.insert(
        id,
        H2SessionEntry {
            sender,
            scheme,
            authority,
            alpn,
        },
    );
    Ok(id)
}

pub fn h2_session_alpn(session_id: i32) -> String {
    engine()
        .lock()
        .unwrap()
        .h2_sessions
        .get(&session_id)
        .map(|s| s.alpn.clone())
        .unwrap_or_default()
}

pub async fn h2_request(
    session_id: i32,
    method: String,
    path: String,
    headers_json: String,
    body: Vec<u8>,
) -> Result<Vec<u8>, HostError> {
    let (mut sender, scheme, authority) = {
        let st = engine().lock().unwrap();
        let entry = st
            .h2_sessions
            .get(&session_id)
            .ok_or_else(|| HostError::msg("HTTP/2 session is closed"))?;
        (
            entry.sender.clone(),
            entry.scheme.clone(),
            entry.authority.clone(),
        )
    };
    sender
        .ready()
        .await
        .map_err(|e| HostError::msg(format!("HTTP/2 session not ready: {e}")))?;
    let m = Method::from_bytes(method.as_bytes())
        .map_err(|e| HostError::type_error(format!("Invalid HTTP/2 method '{method}': {e}")))?;
    let p = if path.is_empty() {
        "/".to_string()
    } else {
        path
    };
    let uri = format!("{scheme}://{authority}{p}");
    let mut builder = Request::builder().method(m).uri(uri);
    if !headers_json.is_empty() {
        let pairs: Vec<HeaderPair> = serde_json::from_str(&headers_json)
            .map_err(|e| HostError::type_error(format!("Invalid headers JSON: {e}")))?;
        for HeaderPair(k, v) in pairs {
            if k.starts_with(':') || k.eq_ignore_ascii_case("host") {
                continue;
            }
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(&v),
            ) {
                builder = builder.header(hn, hv);
            }
        }
    }
    let req = builder
        .body(Full::new(Bytes::from(body)))
        .map_err(|e| HostError::msg(format!("Failed to build HTTP/2 request: {e}")))?;
    let resp = sender
        .send_request(req)
        .await
        .map_err(|e| HostError::msg(format!("HTTP/2 stream failed: {e}")))?;
    collect_client_response(resp).await
}

pub fn h2_close(session_id: i32) {
    engine().lock().unwrap().h2_sessions.remove(&session_id);
}

// ======================== Fetch + AbortController ========================

#[derive(Serialize)]
struct FetchRespMeta {
    status: u16,
    status_text: String,
    url: String,
    redirected: bool,
    headers: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct UnpackedClientMeta {
    status: u16,
    status_message: String,
    headers: Vec<(String, String)>,
}

pub fn fetch_abort_create() -> i32 {
    let id = alloc_id();
    let (tx, _rx) = watch::channel(false);
    engine().lock().unwrap().aborts.insert(id, tx);
    id
}

pub fn fetch_abort_trigger(id: i32) {
    if let Some(tx) = engine().lock().unwrap().aborts.get(&id) {
        let _ = tx.send(true);
    }
}

pub fn fetch_abort_close(id: i32) {
    engine().lock().unwrap().aborts.remove(&id);
}

fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String, HostError> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(location.to_string());
    }
    let (scheme, host, port, cur_path) = parse_url_parts(current_url)?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let authority = if port == default_port {
        host
    } else {
        format!("{host}:{port}")
    };
    if location.starts_with("//") {
        Ok(format!("{scheme}:{location}"))
    } else if location.starts_with('/') {
        Ok(format!("{scheme}://{authority}{location}"))
    } else {
        let base_dir = match cur_path.rfind('/') {
            Some(i) => &cur_path[..=i],
            None => "/",
        };
        Ok(format!("{scheme}://{authority}{base_dir}{location}"))
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_inner(
    mut method: String,
    mut url: String,
    headers_json: String,
    mut body: Vec<u8>,
    redirect_mode: String,
    ca_pem: String,
    reject_unauthorized: bool,
) -> Result<Vec<u8>, HostError> {
    let mut redirected = false;
    let max_redirects = 20usize;
    for hop in 0..=max_redirects {
        let packed = http_client_request(
            method.clone(),
            url.clone(),
            headers_json.clone(),
            body.clone(),
            "auto".into(),
            ca_pem.clone(),
            reject_unauthorized,
        )
        .await?;
        if packed.len() < 4 {
            return Err(HostError::msg("Malformed HTTP response payload"));
        }
        let mlen = u32::from_le_bytes([packed[0], packed[1], packed[2], packed[3]]) as usize;
        let meta: UnpackedClientMeta = serde_json::from_slice(&packed[4..4 + mlen])
            .map_err(|e| HostError::msg(format!("Invalid response metadata: {e}")))?;
        let resp_body = &packed[4 + mlen..];

        let is_redirect = matches!(meta.status, 301 | 302 | 303 | 307 | 308);
        let location = meta
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("location"))
            .map(|(_, v)| v.clone());

        if is_redirect {
            if let Some(loc) = location {
                match redirect_mode.as_str() {
                    "error" => {
                        return Err(HostError::type_error(
                            "fetch failed: redirect mode is set to 'error'",
                        ));
                    }
                    "manual" => {}
                    _ => {
                        if hop == max_redirects {
                            return Err(HostError::type_error(
                                "fetch failed: maximum redirect count exceeded",
                            ));
                        }
                        url = resolve_redirect_url(&url, &loc)?;
                        redirected = true;
                        if meta.status == 303
                            || ((meta.status == 301 || meta.status == 302)
                                && method.eq_ignore_ascii_case("POST"))
                        {
                            method = "GET".into();
                            body.clear();
                        }
                        continue;
                    }
                }
            }
        }

        let out_meta = FetchRespMeta {
            status: meta.status,
            status_text: meta.status_message,
            url,
            redirected,
            headers: meta.headers,
        };
        let out_json = serde_json::to_string(&out_meta)
            .map_err(|e| HostError::msg(format!("JSON serialize failed: {e}")))?;
        return Ok(pack_meta_and_body(&out_json, resp_body));
    }
    Err(HostError::type_error(
        "fetch failed: maximum redirect count exceeded",
    ))
}

#[allow(clippy::too_many_arguments)]
pub async fn http_fetch(
    method: String,
    url: String,
    headers_json: String,
    body: Vec<u8>,
    abort_id: i32,
    redirect_mode: String,
    ca_pem: String,
    reject_unauthorized: bool,
) -> Result<Vec<u8>, HostError> {
    let abort_rx = if abort_id > 0 {
        engine()
            .lock()
            .unwrap()
            .aborts
            .get(&abort_id)
            .map(|tx| tx.subscribe())
    } else {
        None
    };

    if let Some(mut rx) = abort_rx {
        if *rx.borrow() {
            return Err(HostError::msg("AbortError: The operation was aborted"));
        }
        let fut = fetch_inner(
            method,
            url,
            headers_json,
            body,
            redirect_mode,
            ca_pem,
            reject_unauthorized,
        );
        tokio::select! {
            res = fut => res,
            _ = async {
                while !*rx.borrow() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            } => Err(HostError::msg("AbortError: The operation was aborted")),
        }
    } else {
        fetch_inner(
            method,
            url,
            headers_json,
            body,
            redirect_mode,
            ca_pem,
            reject_unauthorized,
        )
        .await
    }
}
