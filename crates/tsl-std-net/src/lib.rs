//! Node.js-compatible `node:net`, `node:dgram`, `node:dns`,
//! `node:dns/promises`, and `node:http` modules for `ts-lite`.

use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use ts_lite::{HostError, HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

pub const NET_TS: &str = include_str!("../ts/net.ts");
pub const DGRAM_TS: &str = include_str!("../ts/dgram.ts");
pub const DNS_TS: &str = include_str!("../ts/dns.ts");
pub const DNS_PROMISES_TS: &str = include_str!("../ts/dns_promises.ts");
pub const HTTP_TS: &str = include_str!("../ts/http.ts");

/// Registers `node:net`, `node:dgram`, `node:dns`, `node:dns/promises`, and
/// `node:http` (and their bare aliases) on `vm`. Safe to call multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    tsl_std_stream::register(vm)?;
    if !vm.has_module("host:tsl_std_net") {
        vm.register_module(host_module())?;
    }
    for (name, src) in [
        ("node:net", NET_TS),
        ("node:dgram", DGRAM_TS),
        ("node:dns", DNS_TS),
        ("node:dns/promises", DNS_PROMISES_TS),
        ("node:http", HTTP_TS),
    ] {
        if !vm.has_ts_module(name) {
            vm.register_ts_module(name, src)?;
        }
    }
    Ok(())
}

struct TcpConnEntry {
    reader: Arc<Mutex<TcpStream>>,
    writer: Arc<Mutex<TcpStream>>,
    closed: Arc<AtomicBool>,
    local: SocketAddr,
    peer: SocketAddr,
}

struct TcpListenerEntry {
    listener: Arc<TcpListener>,
    closed: Arc<AtomicBool>,
    local: SocketAddr,
}

struct UdpEntry {
    socket: Arc<UdpSocket>,
    closed: Arc<AtomicBool>,
    local: SocketAddr,
}

struct NetState {
    next_id: i32,
    conns: HashMap<i32, TcpConnEntry>,
    listeners: HashMap<i32, TcpListenerEntry>,
    udps: HashMap<i32, UdpEntry>,
}

impl NetState {
    fn new() -> Self {
        Self {
            next_id: 1,
            conns: HashMap::new(),
            listeners: HashMap::new(),
            udps: HashMap::new(),
        }
    }

    fn alloc_id(&mut self) -> i32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn insert_stream(&mut self, stream: TcpStream) -> std::io::Result<i32> {
        let local = stream.local_addr()?;
        let peer = stream.peer_addr()?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(25)));
        let writer = stream.try_clone()?;
        let id = self.alloc_id();
        self.conns.insert(
            id,
            TcpConnEntry {
                reader: Arc::new(Mutex::new(stream)),
                writer: Arc::new(Mutex::new(writer)),
                closed: Arc::new(AtomicBool::new(false)),
                local,
                peer,
            },
        );
        Ok(id)
    }
}

fn addr_info(addr: SocketAddr) -> Vec<String> {
    let family = if addr.is_ipv4() { "IPv4" } else { "IPv6" };
    vec![
        addr.ip().to_string(),
        family.to_string(),
        addr.port().to_string(),
    ]
}

pub fn host_module() -> HostModule {
    let state = Arc::new(Mutex::new(NetState::new()));

    let s_listen = state.clone();
    let s_accept = state.clone();
    let s_laddr = state.clone();
    let s_lclose = state.clone();
    let s_connect = state.clone();
    let s_read = state.clone();
    let s_write = state.clone();
    let s_end = state.clone();
    let s_close = state.clone();
    let s_caddr = state.clone();
    let s_ubind = state.clone();
    let s_urecv = state.clone();
    let s_usend = state.clone();
    let s_uaddr = state.clone();
    let s_uclose = state;

    HostModule::new("host:tsl_std_net")
        .func("isIP", |input: String| -> i32 {
            match input.parse::<IpAddr>() {
                Ok(IpAddr::V4(_)) => 4,
                Ok(IpAddr::V6(_)) => 6,
                Err(_) => 0,
            }
        })
        // ======================== TCP Server ========================
        .func(
            "tcpListen",
            move |host: String, port: i32| -> std::result::Result<i32, HostError> {
                let bind_host = if host.is_empty() {
                    "0.0.0.0"
                } else {
                    host.as_str()
                };
                let addr = format!("{bind_host}:{port}");
                let listener = TcpListener::bind(&addr)
                    .map_err(|e| HostError::msg(format!("listen {addr} failed: {e}")))?;
                listener
                    .set_nonblocking(true)
                    .map_err(|e| HostError::msg(format!("set_nonblocking failed: {e}")))?;
                let local = listener
                    .local_addr()
                    .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;
                let mut st = s_listen.lock().unwrap();
                let id = st.alloc_id();
                st.listeners.insert(
                    id,
                    TcpListenerEntry {
                        listener: Arc::new(listener),
                        closed: Arc::new(AtomicBool::new(false)),
                        local,
                    },
                );
                Ok(id)
            },
        )
        .func(
            "tcpListenerAddr",
            move |id: i32| -> std::result::Result<Vec<String>, HostError> {
                let st = s_laddr.lock().unwrap();
                let entry = st
                    .listeners
                    .get(&id)
                    .ok_or_else(|| HostError::msg("invalid listener id"))?;
                Ok(addr_info(entry.local))
            },
        )
        .async_func("tcpAccept", move |id: i32| {
            let state_arc = s_accept.clone();
            spawn_blocking(move || -> std::result::Result<i32, HostError> {
                let (listener, closed) = {
                    let st = state_arc.lock().unwrap();
                    let Some(e) = st.listeners.get(&id) else {
                        return Ok(-1);
                    };
                    (e.listener.clone(), e.closed.clone())
                };
                loop {
                    if closed.load(Ordering::Relaxed) {
                        return Ok(-1);
                    }
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let mut st = state_arc.lock().unwrap();
                            let cid = st
                                .insert_stream(stream)
                                .map_err(|e| HostError::msg(format!("accept setup failed: {e}")))?;
                            return Ok(cid);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => {
                            if closed.load(Ordering::Relaxed) {
                                return Ok(-1);
                            }
                            return Err(HostError::msg(format!("accept failed: {e}")));
                        }
                    }
                }
            })
        })
        .func("tcpListenerClose", move |id: i32| {
            let mut st = s_lclose.lock().unwrap();
            if let Some(entry) = st.listeners.remove(&id) {
                entry.closed.store(true, Ordering::Relaxed);
            }
        })
        // ======================== TCP Socket ========================
        .async_func("tcpConnect", move |host: String, port: i32| {
            let state_arc = s_connect.clone();
            spawn_blocking(move || -> std::result::Result<i32, HostError> {
                let h = if host.is_empty() {
                    "127.0.0.1".to_string()
                } else {
                    host
                };
                let addr = format!("{h}:{port}");
                let stream = TcpStream::connect(&addr)
                    .map_err(|e| HostError::msg(format!("connect ECONNREFUSED {addr}: {e}")))?;
                let mut st = state_arc.lock().unwrap();
                st.insert_stream(stream)
                    .map_err(|e| HostError::msg(format!("connect setup failed: {e}")))
            })
        })
        .func(
            "tcpConnInfo",
            move |id: i32| -> std::result::Result<Vec<String>, HostError> {
                let st = s_caddr.lock().unwrap();
                let entry = st
                    .conns
                    .get(&id)
                    .ok_or_else(|| HostError::msg("invalid socket id"))?;
                let mut out = addr_info(entry.local);
                out.extend(addr_info(entry.peer));
                Ok(out)
            },
        )
        .async_func("tcpRead", move |id: i32| {
            let state_arc = s_read.clone();
            spawn_blocking(move || -> std::result::Result<Vec<u8>, HostError> {
                let (reader, closed) = {
                    let st = state_arc.lock().unwrap();
                    let Some(e) = st.conns.get(&id) else {
                        return Ok(Vec::new());
                    };
                    (e.reader.clone(), e.closed.clone())
                };
                let mut buf = vec![0u8; 16384];
                loop {
                    if closed.load(Ordering::Relaxed) {
                        return Ok(Vec::new());
                    }
                    let res = {
                        let mut guard = reader.lock().unwrap();
                        guard.read(&mut buf)
                    };
                    match res {
                        Ok(0) => return Ok(Vec::new()),
                        Ok(n) => {
                            buf.truncate(n);
                            return Ok(buf);
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(e) => {
                            if closed.load(Ordering::Relaxed) {
                                return Ok(Vec::new());
                            }
                            return Err(HostError::msg(format!("read failed: {e}")));
                        }
                    }
                }
            })
        })
        .async_func("tcpWrite", move |id: i32, data: Vec<u8>| {
            let state_arc = s_write.clone();
            spawn_blocking(move || -> std::result::Result<i32, HostError> {
                let writer = {
                    let st = state_arc.lock().unwrap();
                    let entry = st
                        .conns
                        .get(&id)
                        .ok_or_else(|| HostError::msg("socket is closed"))?;
                    entry.writer.clone()
                };
                let mut guard = writer.lock().unwrap();
                guard
                    .write_all(&data)
                    .map_err(|e| HostError::msg(format!("write failed: {e}")))?;
                let _ = guard.flush();
                Ok(data.len() as i32)
            })
        })
        .func("tcpShutdownWrite", move |id: i32| {
            let st = s_end.lock().unwrap();
            if let Some(entry) = st.conns.get(&id) {
                let guard = entry.writer.lock().unwrap();
                let _ = guard.shutdown(Shutdown::Write);
            }
        })
        .func("tcpClose", move |id: i32| {
            let mut st = s_close.lock().unwrap();
            if let Some(entry) = st.conns.remove(&id) {
                entry.closed.store(true, Ordering::Relaxed);
                if let Ok(guard) = entry.writer.lock() {
                    let _ = guard.shutdown(Shutdown::Both);
                }
            }
        })
        // ======================== UDP (dgram) ========================
        .func(
            "udpBind",
            move |host: String, port: i32| -> std::result::Result<i32, HostError> {
                let addr = format!("{host}:{port}");
                let sock = UdpSocket::bind(&addr)
                    .map_err(|e| HostError::msg(format!("bind {addr} failed: {e}")))?;
                let _ = sock.set_read_timeout(Some(Duration::from_millis(25)));
                let local = sock
                    .local_addr()
                    .map_err(|e| HostError::msg(format!("local_addr failed: {e}")))?;
                let mut st = s_ubind.lock().unwrap();
                let id = st.alloc_id();
                st.udps.insert(
                    id,
                    UdpEntry {
                        socket: Arc::new(sock),
                        closed: Arc::new(AtomicBool::new(false)),
                        local,
                    },
                );
                Ok(id)
            },
        )
        .func(
            "udpAddr",
            move |id: i32| -> std::result::Result<Vec<String>, HostError> {
                let st = s_uaddr.lock().unwrap();
                let entry = st
                    .udps
                    .get(&id)
                    .ok_or_else(|| HostError::msg("invalid udp socket id"))?;
                Ok(addr_info(entry.local))
            },
        )
        .async_func("udpRecv", move |id: i32| {
            let state_arc = s_urecv.clone();
            spawn_blocking(move || -> std::result::Result<Vec<u8>, HostError> {
                let (sock, closed) = {
                    let st = state_arc.lock().unwrap();
                    let Some(e) = st.udps.get(&id) else {
                        return Ok(Vec::new());
                    };
                    (e.socket.clone(), e.closed.clone())
                };
                let mut buf = vec![0u8; 65535];
                loop {
                    if closed.load(Ordering::Relaxed) {
                        return Ok(Vec::new());
                    }
                    match sock.recv_from(&mut buf) {
                        Ok((n, peer)) => {
                            // Pack: header "<ip>|<family>|<port>\n" + raw
                            // payload bytes
                            let family = if peer.is_ipv4() { "IPv4" } else { "IPv6" };
                            let hdr = format!("{}|{}|{}\n", peer.ip(), family, peer.port());
                            let mut out = Vec::with_capacity(hdr.len() + n);
                            out.extend_from_slice(hdr.as_bytes());
                            out.extend_from_slice(&buf[..n]);
                            return Ok(out);
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(e) => {
                            if closed.load(Ordering::Relaxed) {
                                return Ok(Vec::new());
                            }
                            return Err(HostError::msg(format!("recv_from failed: {e}")));
                        }
                    }
                }
            })
        })
        .async_func(
            "udpSend",
            move |id: i32, data: Vec<u8>, port: i32, host: String| {
                let state_arc = s_usend.clone();
                spawn_blocking(move || -> std::result::Result<i32, HostError> {
                    let sock = {
                        let st = state_arc.lock().unwrap();
                        let entry = st
                            .udps
                            .get(&id)
                            .ok_or_else(|| HostError::msg("udp socket not bound"))?;
                        entry.socket.clone()
                    };
                    let target = format!("{host}:{port}");
                    let n = sock
                        .send_to(&data, &target)
                        .map_err(|e| HostError::msg(format!("send_to {target} failed: {e}")))?;
                    Ok(n as i32)
                })
            },
        )
        .func("udpClose", move |id: i32| {
            let mut st = s_uclose.lock().unwrap();
            if let Some(entry) = st.udps.remove(&id) {
                entry.closed.store(true, Ordering::Relaxed);
            }
        })
        // ======================== DNS ========================
        .async_func("dnsLookup", |hostname: String, family: i32| {
            spawn_blocking(move || -> std::result::Result<Vec<String>, HostError> {
                let addrs = (hostname.as_str(), 0u16)
                    .to_socket_addrs()
                    .map_err(|e| HostError::msg(format!("ENOTFOUND {hostname}: {e}")))?;
                let mut out = Vec::new();
                for sa in addrs {
                    let ip = sa.ip();
                    let fam = match ip {
                        IpAddr::V4(_) => 4,
                        IpAddr::V6(_) => 6,
                    };
                    if family != 0 && family != fam {
                        continue;
                    }
                    let ip_str = ip.to_string();
                    if !out.as_chunks::<2>().0.iter().any(|p| p[0] == ip_str) {
                        out.push(ip_str);
                        out.push(fam.to_string());
                    }
                }
                if out.is_empty() {
                    return Err(HostError::msg(format!("ENOTFOUND {hostname}")));
                }
                Ok(out)
            })
        })
}
