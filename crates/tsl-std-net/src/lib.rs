//! Node.js-compatible networking modules for `ts-lite`:
//! - `node:net` (Tokio async TCP)
//! - `node:dgram` (Tokio async UDP)
//! - `node:tls` (`rustls` + `tokio-rustls`)
//! - `node:http` (`hyper` 1.x HTTP/1.1 keep-alive & streaming)
//! - `node:https` (`hyper` 1.x + `rustls`)
//! - `node:http2` (`hyper` 1.x + `h2` + `rustls` h2c & h2-over-TLS ALPN)
//! - `node:dns` & `node:dns/promises` (`tokio` + `hickory-resolver`)

mod dns;
mod http_engine;
mod tcp_udp;
mod tls;

use std::sync::OnceLock;

use tsl_native::{ts_module, Extension, HostError, HostModule};

pub(crate) fn tokio_handle() -> tokio::runtime::Handle {
    static FALLBACK_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    tokio::runtime::Handle::try_current().unwrap_or_else(|_| {
        FALLBACK_RT
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("failed to initialize net tokio runtime")
            })
            .handle()
            .clone()
    })
}

pub const NET_TS: &str = include_str!("../ts/net.ts");
pub const DGRAM_TS: &str = include_str!("../ts/dgram.ts");
pub const TLS_TS: &str = include_str!("../ts/tls.ts");
pub const DNS_TS: &str = include_str!("../ts/dns.ts");
pub const DNS_PROMISES_TS: &str = include_str!("../ts/dns_promises.ts");
pub const HTTP_TS: &str = include_str!("../ts/http.ts");
pub const HTTPS_TS: &str = include_str!("../ts/https.ts");
pub const HTTP2_TS: &str = include_str!("../ts/http2.ts");
pub const FETCH_TS: &str = include_str!("../ts/fetch.ts");

/// Builds the `tsl-std-net` extension (`node:net`, `node:dgram`, `node:tls`,
/// `node:dns`, `node:dns/promises`, `node:http`, `node:https`, `node:http2`,
/// `node:fetch`).
pub fn extension() -> Extension {
    Extension::new("tsl-std-net")
        .requires_all(["node:buffer", "node:events", "node:stream", "node:url"])
        .host_module(host_module())
        .ts_modules([
            ("node:net", NET_TS),
            ("node:dgram", DGRAM_TS),
            ("node:tls", TLS_TS),
            ("node:dns", DNS_TS),
            ("node:dns/promises", DNS_PROMISES_TS),
            ("node:http", HTTP_TS),
            ("node:https", HTTPS_TS),
            ("node:http2", HTTP2_TS),
            ("node:fetch", FETCH_TS),
        ])
}

tsl_native::define_extension!(extension());

pub fn host_module() -> HostModule {
    host_net::module()
}

#[ts_module(name = "host:tsl_std_net")]
mod host_net {
    use super::*;

    // ======================== IP & TCP ========================

    #[ts_fn(name = "isIP")]
    pub fn is_ip(input: &str) -> i32 {
        tcp_udp::is_ip(input)
    }

    #[ts_fn]
    pub fn tcp_listen(host: &str, port: i32) -> std::result::Result<i32, HostError> {
        tcp_udp::tcp_listen(host, port)
    }

    #[ts_fn]
    pub fn tcp_listener_addr(id: i32) -> std::result::Result<Vec<String>, HostError> {
        tcp_udp::tcp_listener_addr(id)
    }

    #[ts_fn]
    pub async fn tcp_accept(id: i32) -> std::result::Result<i32, HostError> {
        tcp_udp::tcp_accept(id).await
    }

    #[ts_fn]
    pub fn tcp_listener_close(id: i32) {
        tcp_udp::tcp_listener_close(id);
    }

    #[ts_fn]
    pub async fn tcp_connect(host: String, port: i32) -> std::result::Result<i32, HostError> {
        tcp_udp::tcp_connect(host, port).await
    }

    #[ts_fn]
    pub fn tcp_conn_info(id: i32) -> std::result::Result<Vec<String>, HostError> {
        tcp_udp::tcp_conn_info(id)
    }

    #[ts_fn]
    pub async fn tcp_read(id: i32) -> std::result::Result<Vec<u8>, HostError> {
        tcp_udp::tcp_read(id).await
    }

    #[ts_fn]
    pub async fn tcp_write(id: i32, data: Vec<u8>) -> std::result::Result<i32, HostError> {
        tcp_udp::tcp_write(id, data).await
    }

    #[ts_fn]
    pub fn tcp_shutdown_write(id: i32) {
        tcp_udp::tcp_shutdown_write(id);
    }

    #[ts_fn]
    pub fn tcp_close(id: i32) {
        tcp_udp::tcp_close(id);
    }

    // ======================== UDP (dgram) ========================

    #[ts_fn]
    pub fn udp_bind(host: &str, port: i32) -> std::result::Result<i32, HostError> {
        tcp_udp::udp_bind(host, port)
    }

    #[ts_fn]
    pub fn udp_addr(id: i32) -> std::result::Result<Vec<String>, HostError> {
        tcp_udp::udp_addr(id)
    }

    #[ts_fn]
    pub async fn udp_recv(id: i32) -> std::result::Result<Vec<u8>, HostError> {
        tcp_udp::udp_recv(id).await
    }

    #[ts_fn]
    pub async fn udp_send(
        id: i32,
        data: Vec<u8>,
        port: i32,
        host: String,
    ) -> std::result::Result<i32, HostError> {
        tcp_udp::udp_send(id, data, port, host).await
    }

    #[ts_fn]
    pub fn udp_close(id: i32) {
        tcp_udp::udp_close(id);
    }

    // ======================== TLS ========================

    #[ts_fn]
    pub fn tls_listen(
        host: &str,
        port: i32,
        cert_pem: &str,
        key_pem: &str,
        alpn_csv: &str,
    ) -> std::result::Result<i32, HostError> {
        tls::tls_listen(host, port, cert_pem, key_pem, alpn_csv)
    }

    #[ts_fn]
    pub fn tls_listener_addr(id: i32) -> std::result::Result<Vec<String>, HostError> {
        tls::tls_listener_addr(id)
    }

    #[ts_fn]
    pub async fn tls_accept(id: i32) -> std::result::Result<i32, HostError> {
        tls::tls_accept(id).await
    }

    #[ts_fn]
    pub fn tls_listener_close(id: i32) {
        tls::tls_listener_close(id);
    }

    #[ts_fn]
    pub async fn tls_connect(
        host: String,
        port: i32,
        servername: String,
        ca_pem: String,
        reject_unauthorized: bool,
        alpn_csv: String,
    ) -> std::result::Result<i32, HostError> {
        tls::tls_connect(
            host,
            port,
            servername,
            ca_pem,
            reject_unauthorized,
            alpn_csv,
        )
        .await
    }

    #[ts_fn]
    pub fn tls_conn_info(id: i32) -> std::result::Result<Vec<String>, HostError> {
        tls::tls_conn_info(id)
    }

    #[ts_fn]
    pub async fn tls_read(id: i32) -> std::result::Result<Vec<u8>, HostError> {
        tls::tls_read(id).await
    }

    #[ts_fn]
    pub async fn tls_write(id: i32, data: Vec<u8>) -> std::result::Result<i32, HostError> {
        tls::tls_write(id, data).await
    }

    #[ts_fn]
    pub fn tls_shutdown_write(id: i32) {
        tls::tls_shutdown_write(id);
    }

    #[ts_fn]
    pub fn tls_close(id: i32) {
        tls::tls_close(id);
    }

    // ======================== Hyper HTTP/1.1, HTTPS, HTTP/2
    // ========================

    #[ts_fn]
    pub fn http_server_listen(
        host: &str,
        port: i32,
        mode: &str,
        cert_pem: &str,
        key_pem: &str,
    ) -> std::result::Result<i32, HostError> {
        http_engine::http_server_listen(host, port, mode, cert_pem, key_pem)
    }

    #[ts_fn]
    pub fn http_server_addr(id: i32) -> std::result::Result<Vec<String>, HostError> {
        http_engine::http_server_addr(id)
    }

    #[ts_fn]
    pub async fn http_server_next_request(id: i32) -> std::result::Result<Vec<u8>, HostError> {
        http_engine::http_server_next_request(id).await
    }

    #[ts_fn]
    pub fn http_server_close(id: i32) {
        http_engine::http_server_close(id);
    }

    #[ts_fn]
    pub fn http_respond_head(
        req_id: i32,
        status: i32,
        headers_json: &str,
    ) -> std::result::Result<(), HostError> {
        http_engine::http_respond_head(req_id, status, headers_json)
    }

    #[ts_fn]
    pub fn http_respond_chunk(req_id: i32, chunk: &[u8]) {
        http_engine::http_respond_chunk(req_id, chunk);
    }

    #[ts_fn]
    pub fn http_respond_end(req_id: i32, final_chunk: &[u8]) {
        http_engine::http_respond_end(req_id, final_chunk);
    }

    #[ts_fn]
    #[allow(clippy::too_many_arguments)]
    pub async fn http_client_request(
        method: String,
        url: String,
        headers_json: String,
        body: Vec<u8>,
        protocol: String,
        ca_pem: String,
        reject_unauthorized: bool,
    ) -> std::result::Result<Vec<u8>, HostError> {
        http_engine::http_client_request(
            method,
            url,
            headers_json,
            body,
            protocol,
            ca_pem,
            reject_unauthorized,
        )
        .await
    }

    #[ts_fn]
    pub async fn h2_connect(
        url: String,
        ca_pem: String,
        reject_unauthorized: bool,
    ) -> std::result::Result<i32, HostError> {
        http_engine::h2_connect(url, ca_pem, reject_unauthorized).await
    }

    #[ts_fn]
    pub fn h2_session_alpn(session_id: i32) -> String {
        http_engine::h2_session_alpn(session_id)
    }

    #[ts_fn]
    pub async fn h2_request(
        session_id: i32,
        method: String,
        path: String,
        headers_json: String,
        body: Vec<u8>,
    ) -> std::result::Result<Vec<u8>, HostError> {
        http_engine::h2_request(session_id, method, path, headers_json, body).await
    }

    #[ts_fn]
    pub fn h2_close(session_id: i32) {
        http_engine::h2_close(session_id);
    }

    // ======================== Fetch + AbortController ========================

    #[ts_fn]
    pub fn fetch_abort_create() -> i32 {
        http_engine::fetch_abort_create()
    }

    #[ts_fn]
    pub fn fetch_abort_trigger(id: i32) {
        http_engine::fetch_abort_trigger(id);
    }

    #[ts_fn]
    pub fn fetch_abort_close(id: i32) {
        http_engine::fetch_abort_close(id);
    }

    #[ts_fn]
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
    ) -> std::result::Result<Vec<u8>, HostError> {
        http_engine::http_fetch(
            method,
            url,
            headers_json,
            body,
            abort_id,
            redirect_mode,
            ca_pem,
            reject_unauthorized,
        )
        .await
    }

    // ======================== DNS ========================

    #[ts_fn]
    pub async fn dns_lookup(
        hostname: String,
        family: i32,
    ) -> std::result::Result<Vec<String>, HostError> {
        dns::dns_lookup(hostname, family).await
    }

    #[ts_fn]
    pub async fn dns_resolve(
        hostname: String,
        rrtype: String,
    ) -> std::result::Result<String, HostError> {
        dns::dns_resolve(hostname, rrtype).await
    }

    #[ts_fn]
    pub async fn dns_reverse(ip: String) -> std::result::Result<Vec<String>, HostError> {
        dns::dns_reverse(ip).await
    }
}
