//! Async Tokio TCP and UDP socket handles for `node:net` and `node:dgram`.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{
        tcp::{OwnedReadHalf, OwnedWriteHalf},
        TcpListener, TcpStream, UdpSocket,
    },
    sync::{Mutex as AsyncMutex, Notify},
};
use tsl_native::HostError;
use tsl_std_core::tokio_handle;

pub struct TcpConnEntry {
    pub reader: Arc<AsyncMutex<OwnedReadHalf>>,
    pub writer: Arc<AsyncMutex<OwnedWriteHalf>>,
    pub closed: Arc<AtomicBool>,
    pub close_notify: Arc<Notify>,
    pub local: SocketAddr,
    pub peer: SocketAddr,
}

pub struct TcpListenerEntry {
    pub listener: Arc<TcpListener>,
    pub closed: Arc<AtomicBool>,
    pub close_notify: Arc<Notify>,
    pub local: SocketAddr,
}

pub struct UdpEntry {
    pub socket: Arc<UdpSocket>,
    pub closed: Arc<AtomicBool>,
    pub close_notify: Arc<Notify>,
    pub local: SocketAddr,
}

struct NetState {
    conns: HashMap<i32, TcpConnEntry>,
    listeners: HashMap<i32, TcpListenerEntry>,
    udps: HashMap<i32, UdpEntry>,
}

static NEXT_ID: AtomicI32 = AtomicI32::new(1);

pub fn alloc_id() -> i32 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

fn state() -> &'static Mutex<NetState> {
    static STATE: OnceLock<Mutex<NetState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(NetState {
            conns: HashMap::new(),
            listeners: HashMap::new(),
            udps: HashMap::new(),
        })
    })
}

pub fn addr_info(addr: SocketAddr) -> Vec<String> {
    let family = if addr.is_ipv4() { "IPv4" } else { "IPv6" };
    vec![
        addr.ip().to_string(),
        family.to_string(),
        addr.port().to_string(),
    ]
}

pub fn is_ip(input: &str) -> i32 {
    match input.parse::<IpAddr>() {
        Ok(IpAddr::V4(_)) => 4,
        Ok(IpAddr::V6(_)) => 6,
        Err(_) => 0,
    }
}

fn insert_tcp_stream(stream: TcpStream) -> Result<i32, HostError> {
    let local = stream
        .local_addr()
        .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;
    let peer = stream
        .peer_addr()
        .map_err(|e| HostError::msg(format!("peer_addr failed: {e}")))?;
    let (rh, wh) = stream.into_split();
    let id = alloc_id();
    state().lock().unwrap().conns.insert(
        id,
        TcpConnEntry {
            reader: Arc::new(AsyncMutex::new(rh)),
            writer: Arc::new(AsyncMutex::new(wh)),
            closed: Arc::new(AtomicBool::new(false)),
            close_notify: Arc::new(Notify::new()),
            local,
            peer,
        },
    );
    Ok(id)
}

pub fn tcp_listen(host: &str, port: i32) -> Result<i32, HostError> {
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
    let _guard = handle.enter();
    let listener = TcpListener::from_std(std_listener)
        .map_err(|e| HostError::msg(format!("tokio listener init failed: {e}")))?;
    let id = alloc_id();
    state().lock().unwrap().listeners.insert(
        id,
        TcpListenerEntry {
            listener: Arc::new(listener),
            closed: Arc::new(AtomicBool::new(false)),
            close_notify: Arc::new(Notify::new()),
            local,
        },
    );
    Ok(id)
}

pub fn tcp_listener_addr(id: i32) -> Result<Vec<String>, HostError> {
    let st = state().lock().unwrap();
    let entry = st
        .listeners
        .get(&id)
        .ok_or_else(|| HostError::msg("invalid listener id"))?;
    Ok(addr_info(entry.local))
}

pub async fn tcp_accept(id: i32) -> Result<i32, HostError> {
    let (listener, closed, notify) = {
        let st = state().lock().unwrap();
        let Some(e) = st.listeners.get(&id) else {
            return Ok(-1);
        };
        (e.listener.clone(), e.closed.clone(), e.close_notify.clone())
    };
    if closed.load(Ordering::Acquire) {
        return Ok(-1);
    }
    tokio::select! {
        _ = notify.notified() => Ok(-1),
        res = listener.accept() => match res {
            Ok((stream, _)) => insert_tcp_stream(stream),
            Err(e) => {
                if closed.load(Ordering::Acquire) {
                    Ok(-1)
                } else {
                    Err(HostError::msg(format!("accept failed: {e}")))
                }
            }
        }
    }
}

pub fn tcp_listener_close(id: i32) {
    let mut st = state().lock().unwrap();
    if let Some(entry) = st.listeners.remove(&id) {
        entry.closed.store(true, Ordering::Release);
        entry.close_notify.notify_waiters();
    }
}

pub async fn tcp_connect(host: String, port: i32) -> Result<i32, HostError> {
    let h = if host.is_empty() {
        "127.0.0.1".to_string()
    } else {
        host
    };
    let addr = format!("{h}:{port}");
    let stream = TcpStream::connect(&addr)
        .await
        .map_err(|e| HostError::msg(format!("connect ECONNREFUSED {addr}: {e}")))?;
    insert_tcp_stream(stream)
}

pub fn tcp_conn_info(id: i32) -> Result<Vec<String>, HostError> {
    let st = state().lock().unwrap();
    let entry = st
        .conns
        .get(&id)
        .ok_or_else(|| HostError::msg("invalid socket id"))?;
    let mut out = addr_info(entry.local);
    out.extend(addr_info(entry.peer));
    Ok(out)
}

pub async fn tcp_read(id: i32) -> Result<Vec<u8>, HostError> {
    let (reader, closed, notify) = {
        let st = state().lock().unwrap();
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
                    Err(HostError::msg(format!("read failed: {e}")))
                }
            }
        }
    }
}

pub async fn tcp_write(id: i32, data: Vec<u8>) -> Result<i32, HostError> {
    let writer = {
        let st = state().lock().unwrap();
        let entry = st
            .conns
            .get(&id)
            .ok_or_else(|| HostError::msg("socket is closed"))?;
        entry.writer.clone()
    };
    let mut guard = writer.lock().await;
    guard
        .write_all(&data)
        .await
        .map_err(|e| HostError::msg(format!("write failed: {e}")))?;
    let _ = guard.flush().await;
    Ok(data.len() as i32)
}

pub fn tcp_shutdown_write(id: i32) {
    let writer = {
        let st = state().lock().unwrap();
        st.conns.get(&id).map(|e| e.writer.clone())
    };
    if let Some(w) = writer {
        tokio_handle().spawn(async move {
            let mut g = w.lock().await;
            let _ = g.shutdown().await;
        });
    }
}

pub fn tcp_close(id: i32) {
    let entry = state().lock().unwrap().conns.remove(&id);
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

// ======================== UDP (dgram) ========================

pub fn udp_bind(host: &str, port: i32) -> Result<i32, HostError> {
    let addr = format!("{host}:{port}");
    let std_sock = std::net::UdpSocket::bind(&addr)
        .map_err(|e| HostError::msg(format!("bind {addr} failed: {e}")))?;
    std_sock
        .set_nonblocking(true)
        .map_err(|e| HostError::msg(format!("set_nonblocking failed: {e}")))?;
    let local = std_sock
        .local_addr()
        .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;
    let handle = tokio_handle();
    let _guard = handle.enter();
    let sock = UdpSocket::from_std(std_sock)
        .map_err(|e| HostError::msg(format!("tokio udp init failed: {e}")))?;
    let id = alloc_id();
    state().lock().unwrap().udps.insert(
        id,
        UdpEntry {
            socket: Arc::new(sock),
            closed: Arc::new(AtomicBool::new(false)),
            close_notify: Arc::new(Notify::new()),
            local,
        },
    );
    Ok(id)
}

pub fn udp_addr(id: i32) -> Result<Vec<String>, HostError> {
    let st = state().lock().unwrap();
    let entry = st
        .udps
        .get(&id)
        .ok_or_else(|| HostError::msg("invalid udp socket id"))?;
    Ok(addr_info(entry.local))
}

pub async fn udp_recv(id: i32) -> Result<Vec<u8>, HostError> {
    let (sock, closed, notify) = {
        let st = state().lock().unwrap();
        let Some(e) = st.udps.get(&id) else {
            return Ok(Vec::new());
        };
        (e.socket.clone(), e.closed.clone(), e.close_notify.clone())
    };
    if closed.load(Ordering::Acquire) {
        return Ok(Vec::new());
    }
    let mut buf = vec![0u8; 65535];
    tokio::select! {
        _ = notify.notified() => Ok(Vec::new()),
        res = sock.recv_from(&mut buf) => match res {
            Ok((n, peer)) => {
                let family = if peer.is_ipv4() { "IPv4" } else { "IPv6" };
                let hdr = format!("{}|{}|{}\n", peer.ip(), family, peer.port());
                let mut out = Vec::with_capacity(hdr.len() + n);
                out.extend_from_slice(hdr.as_bytes());
                out.extend_from_slice(&buf[..n]);
                Ok(out)
            }
            Err(e) => {
                if closed.load(Ordering::Acquire) {
                    Ok(Vec::new())
                } else {
                    Err(HostError::msg(format!("recv_from failed: {e}")))
                }
            }
        }
    }
}

pub async fn udp_send(id: i32, data: Vec<u8>, port: i32, host: String) -> Result<i32, HostError> {
    let sock = {
        let st = state().lock().unwrap();
        let entry = st
            .udps
            .get(&id)
            .ok_or_else(|| HostError::msg("udp socket not bound"))?;
        entry.socket.clone()
    };
    let target = format!("{host}:{port}");
    let n = sock
        .send_to(&data, &target)
        .await
        .map_err(|e| HostError::msg(format!("send_to {target} failed: {e}")))?;
    Ok(n as i32)
}

pub fn udp_close(id: i32) {
    let entry = state().lock().unwrap().udps.remove(&id);
    if let Some(entry) = entry {
        entry.closed.store(true, Ordering::Release);
        entry.close_notify.notify_waiters();
    }
}
