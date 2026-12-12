//! `rustls` + `tokio-rustls` TLS engine backing `node:tls`, `node:https`, and
//! `node:http2`.

use std::{
    collections::HashMap,
    io::Cursor,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, RootCertStore, ServerConfig, SignatureScheme,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf},
    net::{TcpListener, TcpStream},
    sync::{Mutex as AsyncMutex, Notify},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tsl_native::HostError;
use tsl_std_core::tokio_handle;

use crate::tcp_udp::{addr_info, alloc_id};

#[allow(deprecated)]
fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    static PROVIDER: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| Arc::new(rustls::crypto::ring::default_provider()))
        .clone()
}

#[derive(Debug)]
struct NoCertVerifier;

impl ServerCertVerifier for NoCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ring_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn build_server_config(
    cert_pem: &str,
    key_pem: &str,
    alpn_protocols: Vec<Vec<u8>>,
) -> Result<Arc<ServerConfig>, HostError> {
    let mut cert_reader = Cursor::new(cert_pem.as_bytes());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| HostError::msg(format!("invalid TLS certificate PEM: {e}")))?;
    if certs.is_empty() {
        return Err(HostError::msg("no TLS certificate found in PEM"));
    }

    let mut key_reader = Cursor::new(key_pem.as_bytes());
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| HostError::msg(format!("invalid TLS private key PEM: {e}")))?
        .ok_or_else(|| HostError::msg("no TLS private key found in PEM"))?;

    let mut cfg = ServerConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| HostError::msg(format!("TLS protocol version error: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| HostError::msg(format!("TLS server config error: {e}")))?;
    cfg.alpn_protocols = alpn_protocols;
    Ok(Arc::new(cfg))
}

pub fn build_client_config(
    ca_pem: &str,
    reject_unauthorized: bool,
    alpn_protocols: Vec<Vec<u8>>,
) -> Result<Arc<ClientConfig>, HostError> {
    let builder = ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| HostError::msg(format!("TLS protocol version error: {e}")))?;
    let mut cfg = if !reject_unauthorized {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertVerifier))
            .with_no_client_auth()
    } else {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if !ca_pem.is_empty() {
            let mut reader = Cursor::new(ca_pem.as_bytes());
            for cert in rustls_pemfile::certs(&mut reader) {
                let c = cert.map_err(|e| HostError::msg(format!("invalid CA PEM: {e}")))?;
                roots
                    .add(c)
                    .map_err(|e| HostError::msg(format!("invalid CA cert: {e}")))?;
            }
        }
        builder.with_root_certificates(roots).with_no_client_auth()
    };
    cfg.alpn_protocols = alpn_protocols;
    Ok(Arc::new(cfg))
}

pub fn parse_server_name(host: &str) -> Result<ServerName<'static>, HostError> {
    ServerName::try_from(host.to_string())
        .map_err(|e| HostError::msg(format!("invalid TLS servername '{host}': {e}")))
}

// ============================================================================
// Raw TLS socket handles for `node:tls`
// ============================================================================

trait DynAsyncRead: AsyncRead + Unpin + Send {}
impl<T: AsyncRead + Unpin + Send> DynAsyncRead for T {}

trait DynAsyncWrite: AsyncWrite + Unpin + Send {}
impl<T: AsyncWrite + Unpin + Send> DynAsyncWrite for T {}

struct TlsConnEntry {
    reader: Arc<AsyncMutex<Box<dyn DynAsyncRead>>>,
    writer: Arc<AsyncMutex<Box<dyn DynAsyncWrite>>>,
    closed: Arc<AtomicBool>,
    close_notify: Arc<Notify>,
    local: SocketAddr,
    peer: SocketAddr,
    alpn: String,
    authorized: bool,
}

struct TlsListenerEntry {
    listener: Arc<TcpListener>,
    acceptor: TlsAcceptor,
    closed: Arc<AtomicBool>,
    close_notify: Arc<Notify>,
    local: SocketAddr,
}

struct TlsState {
    conns: HashMap<i32, TlsConnEntry>,
    listeners: HashMap<i32, TlsListenerEntry>,
}

fn tls_state() -> &'static Mutex<TlsState> {
    static STATE: OnceLock<Mutex<TlsState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(TlsState {
            conns: HashMap::new(),
            listeners: HashMap::new(),
        })
    })
}

fn parse_alpn_csv(alpn_csv: &str) -> Vec<Vec<u8>> {
    if alpn_csv.is_empty() {
        Vec::new()
    } else {
        alpn_csv
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.as_bytes().to_vec())
            .collect()
    }
}

pub fn tls_listen(
    host: &str,
    port: i32,
    cert_pem: &str,
    key_pem: &str,
    alpn_csv: &str,
) -> Result<i32, HostError> {
    let cfg = build_server_config(cert_pem, key_pem, parse_alpn_csv(alpn_csv))?;
    let bind_host = if host.is_empty() { "0.0.0.0" } else { host };
    let addr = format!("{bind_host}:{port}");
    let std_listener = std::net::TcpListener::bind(&addr)
        .map_err(|e| HostError::msg(format!("TLS listen {addr} failed: {e}")))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| HostError::msg(format!("set_nonblocking failed: {e}")))?;
    let local = std_listener
        .local_addr()
        .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;
    let handle = tokio_handle();
    let _guard = handle.enter();
    let listener = TcpListener::from_std(std_listener)
        .map_err(|e| HostError::msg(format!("tokio TLS listener failed: {e}")))?;
    let id = alloc_id();
    tls_state().lock().unwrap().listeners.insert(
        id,
        TlsListenerEntry {
            listener: Arc::new(listener),
            acceptor: TlsAcceptor::from(cfg),
            closed: Arc::new(AtomicBool::new(false)),
            close_notify: Arc::new(Notify::new()),
            local,
        },
    );
    Ok(id)
}

pub fn tls_listener_addr(id: i32) -> Result<Vec<String>, HostError> {
    let st = tls_state().lock().unwrap();
    let entry = st
        .listeners
        .get(&id)
        .ok_or_else(|| HostError::msg("invalid TLS listener id"))?;
    Ok(addr_info(entry.local))
}

pub async fn tls_accept(id: i32) -> Result<i32, HostError> {
    let (listener, acceptor, closed, notify) = {
        let st = tls_state().lock().unwrap();
        let Some(e) = st.listeners.get(&id) else {
            return Ok(-1);
        };
        (
            e.listener.clone(),
            e.acceptor.clone(),
            e.closed.clone(),
            e.close_notify.clone(),
        )
    };
    if closed.load(Ordering::Acquire) {
        return Ok(-1);
    }
    let (tcp, _) = tokio::select! {
        _ = notify.notified() => return Ok(-1),
        res = listener.accept() => match res {
            Ok(pair) => pair,
            Err(e) => {
                if closed.load(Ordering::Acquire) {
                    return Ok(-1);
                }
                return Err(HostError::msg(format!("TLS accept failed: {e}")));
            }
        }
    };
    let local = tcp
        .local_addr()
        .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;
    let peer = tcp
        .peer_addr()
        .map_err(|e| HostError::msg(format!("peer_addr failed: {e}")))?;
    let tls_stream = acceptor
        .accept(tcp)
        .await
        .map_err(|e| HostError::msg(format!("TLS handshake failed: {e}")))?;
    let alpn = tls_stream
        .get_ref()
        .1
        .alpn_protocol()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let (rh, wh): (ReadHalf<_>, WriteHalf<_>) = tokio::io::split(tls_stream);
    let cid = alloc_id();
    tls_state().lock().unwrap().conns.insert(
        cid,
        TlsConnEntry {
            reader: Arc::new(AsyncMutex::new(Box::new(rh))),
            writer: Arc::new(AsyncMutex::new(Box::new(wh))),
            closed: Arc::new(AtomicBool::new(false)),
            close_notify: Arc::new(Notify::new()),
            local,
            peer,
            alpn,
            authorized: true,
        },
    );
    Ok(cid)
}

pub fn tls_listener_close(id: i32) {
    let entry = tls_state().lock().unwrap().listeners.remove(&id);
    if let Some(entry) = entry {
        entry.closed.store(true, Ordering::Release);
        entry.close_notify.notify_waiters();
    }
}

pub async fn tls_connect(
    host: String,
    port: i32,
    servername: String,
    ca_pem: String,
    reject_unauthorized: bool,
    alpn_csv: String,
) -> Result<i32, HostError> {
    let h = if host.is_empty() {
        "127.0.0.1".to_string()
    } else {
        host
    };
    let sni_host = if servername.is_empty() {
        h.clone()
    } else {
        servername
    };
    let cfg = build_client_config(&ca_pem, reject_unauthorized, parse_alpn_csv(&alpn_csv))?;
    let connector = TlsConnector::from(cfg);
    let addr = format!("{h}:{port}");
    let tcp = TcpStream::connect(&addr)
        .await
        .map_err(|e| HostError::msg(format!("TLS connect {addr} failed: {e}")))?;
    let local = tcp
        .local_addr()
        .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;
    let peer = tcp
        .peer_addr()
        .map_err(|e| HostError::msg(format!("peer_addr failed: {e}")))?;
    let server_name = parse_server_name(&sni_host)?;
    let tls_stream = connector
        .connect(server_name, tcp)
        .await
        .map_err(|e| HostError::msg(format!("TLS handshake failed: {e}")))?;
    let alpn = tls_stream
        .get_ref()
        .1
        .alpn_protocol()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let (rh, wh): (ReadHalf<_>, WriteHalf<_>) = tokio::io::split(tls_stream);
    let cid = alloc_id();
    tls_state().lock().unwrap().conns.insert(
        cid,
        TlsConnEntry {
            reader: Arc::new(AsyncMutex::new(Box::new(rh))),
            writer: Arc::new(AsyncMutex::new(Box::new(wh))),
            closed: Arc::new(AtomicBool::new(false)),
            close_notify: Arc::new(Notify::new()),
            local,
            peer,
            alpn,
            authorized: reject_unauthorized,
        },
    );
    Ok(cid)
}

pub fn tls_conn_info(id: i32) -> Result<Vec<String>, HostError> {
    let st = tls_state().lock().unwrap();
    let entry = st
        .conns
        .get(&id)
        .ok_or_else(|| HostError::msg("invalid TLS socket id"))?;
    let mut out = addr_info(entry.local);
    out.extend(addr_info(entry.peer));
    out.push(entry.alpn.clone());
    out.push(if entry.authorized { "1" } else { "0" }.to_string());
    Ok(out)
}

pub async fn tls_read(id: i32) -> Result<Vec<u8>, HostError> {
    let (reader, closed, notify) = {
        let st = tls_state().lock().unwrap();
        let Some(e) = st.conns.get(&id) else {
            return Ok(Vec::new());
        };
        (e.reader.clone(), e.closed.clone(), e.close_notify.clone())
    };
    if closed.load(Ordering::Acquire) {
        return Ok(Vec::new());
    }
    let mut buf = vec![0u8; 16384];
    let mut guard = reader.lock().await;
    tokio::select! {
        _ = notify.notified() => Ok(Vec::new()),
        res = guard.read(&mut buf) => match res {
            Ok(0) => Ok(Vec::new()),
            Ok(n) => {
                buf.truncate(n);
                Ok(buf)
            }
            Err(e) => {
                if closed.load(Ordering::Acquire) {
                    Ok(Vec::new())
                } else {
                    Err(HostError::msg(format!("TLS read failed: {e}")))
                }
            }
        }
    }
}

pub async fn tls_write(id: i32, data: Vec<u8>) -> Result<i32, HostError> {
    let writer = {
        let st = tls_state().lock().unwrap();
        let entry = st
            .conns
            .get(&id)
            .ok_or_else(|| HostError::msg("TLS socket is closed"))?;
        entry.writer.clone()
    };
    let mut guard = writer.lock().await;
    guard
        .write_all(&data)
        .await
        .map_err(|e| HostError::msg(format!("TLS write failed: {e}")))?;
    let _ = guard.flush().await;
    Ok(data.len() as i32)
}

pub fn tls_shutdown_write(id: i32) {
    let writer = {
        let st = tls_state().lock().unwrap();
        st.conns.get(&id).map(|e| e.writer.clone())
    };
    if let Some(w) = writer {
        tokio_handle().spawn(async move {
            let mut g = w.lock().await;
            let _ = g.shutdown().await;
        });
    }
}

pub fn tls_close(id: i32) {
    let entry = tls_state().lock().unwrap().conns.remove(&id);
    if let Some(entry) = entry {
        entry.closed.store(true, Ordering::Release);
        entry.close_notify.notify_waiters();
        let w = entry.writer;
        tokio_handle().spawn(async move {
            let mut g = w.lock().await;
            let _ = g.shutdown().await;
        });
    }
}
