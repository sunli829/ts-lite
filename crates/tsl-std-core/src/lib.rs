//! Core Node.js-compatible standard library modules for `ts-lite`:
//!
//! - `node:buffer` (`buffer`)
//! - `node:events` (`events`)
//! - `node:assert` (`assert`) and `node:assert/strict` (`assert/strict`)
//! - `node:url` (`url`)
//! - `node:querystring` (`querystring`)
//! - `node:util` (`util`)

use ts_lite::{HostError, HostModule, Result, Vm};

/// Runs blocking work on a dedicated OS thread and resolves as a `Future`
/// without blocking the VM event loop.
pub fn spawn_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl std::future::Future<Output = T> {
    struct State<T> {
        result: Option<T>,
        waker: Option<std::task::Waker>,
    }
    struct BlockingFut<T>(std::sync::Arc<std::sync::Mutex<State<T>>>);
    impl<T> std::future::Future for BlockingFut<T> {
        type Output = T;
        fn poll(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Self::Output> {
            let mut g = self.0.lock().unwrap();
            if let Some(res) = g.result.take() {
                std::task::Poll::Ready(res)
            } else {
                g.waker = Some(cx.waker().clone());
                std::task::Poll::Pending
            }
        }
    }
    let state = std::sync::Arc::new(std::sync::Mutex::new(State {
        result: None,
        waker: None,
    }));
    let state2 = state.clone();
    std::thread::spawn(move || {
        let res = f();
        let waker = {
            let mut g = state2.lock().unwrap();
            g.result = Some(res);
            g.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    });
    BlockingFut(state)
}

pub const BUFFER_TS: &str = include_str!("../ts/buffer.ts");
pub const EVENTS_TS: &str = include_str!("../ts/events.ts");
pub const ASSERT_TS: &str = include_str!("../ts/assert.ts");
pub const ASSERT_STRICT_TS: &str = include_str!("../ts/assert_strict.ts");
pub const URL_TS: &str = include_str!("../ts/url.ts");
pub const QUERYSTRING_TS: &str = include_str!("../ts/querystring.ts");
pub const UTIL_TS: &str = include_str!("../ts/util.ts");

/// Registers `node:buffer`, `node:events`, `node:assert`, `node:assert/strict`,
/// `node:url`, `node:querystring`, and `node:util` (plus their bare aliases) on
/// `vm`. Safe to call multiple times on the same `Vm`.
pub fn register(vm: &mut Vm) -> Result<()> {
    if !vm.has_module("host:tsl_std_core") {
        vm.register_module(host_module())?;
    }
    for (name, src) in [
        ("node:buffer", BUFFER_TS),
        ("node:events", EVENTS_TS),
        ("node:util", UTIL_TS),
        ("node:assert", ASSERT_TS),
        ("node:assert/strict", ASSERT_STRICT_TS),
        ("node:url", URL_TS),
        ("node:querystring", QUERYSTRING_TS),
    ] {
        if !vm.has_ts_module(name) {
            vm.register_ts_module(name, src)?;
        }
    }
    Ok(())
}

/// Low-level Rust host module (`host:tsl_std_core`) backing codecs, IEEE-754
/// float serialization, URL/path conversions, and terminal VT stripping.
pub fn host_module() -> HostModule {
    HostModule::new("host:tsl_std_core")
        .func("strToBytes", str_to_bytes)
        .func("bytesToStr", bytes_to_str)
        .func("byteLength", byte_length)
        .func("isEncoding", is_encoding)
        .func("f32ToBytes", f32_to_bytes)
        .func("bytesToF32", bytes_to_f32)
        .func("f64ToBytes", f64_to_bytes)
        .func("bytesToF64", bytes_to_f64)
        .func("atob", host_atob)
        .func("btoa", host_btoa)
        .func("isWindows", || cfg!(windows))
        .func("fileUrlToPath", file_url_to_path)
        .func("pathToFileUrl", path_to_file_url)
        .func("stripVt", strip_vt)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Ascii,
    Latin1,
    Hex,
    Base64,
    Base64Url,
    Utf16Le,
}

fn parse_encoding(enc: &str) -> std::result::Result<Encoding, HostError> {
    match enc.to_ascii_lowercase().as_str() {
        "" | "utf8" | "utf-8" => Ok(Encoding::Utf8),
        "ascii" => Ok(Encoding::Ascii),
        "latin1" | "binary" => Ok(Encoding::Latin1),
        "hex" => Ok(Encoding::Hex),
        "base64" => Ok(Encoding::Base64),
        "base64url" => Ok(Encoding::Base64Url),
        "utf16le" | "utf-16le" | "ucs2" | "ucs-2" => Ok(Encoding::Utf16Le),
        _ => Err(HostError::type_error(format!("Unknown encoding: {enc}"))),
    }
}

fn is_encoding(enc: String) -> bool {
    !enc.is_empty() && parse_encoding(&enc).is_ok()
}

fn str_to_bytes(s: String, enc: String) -> std::result::Result<Vec<u8>, HostError> {
    match parse_encoding(&enc)? {
        Encoding::Utf8 => Ok(s.into_bytes()),
        Encoding::Ascii | Encoding::Latin1 => {
            Ok(s.encode_utf16().map(|u| (u & 0xFF) as u8).collect())
        }
        Encoding::Utf16Le => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            Ok(out)
        }
        Encoding::Hex => Ok(decode_hex(&s)),
        Encoding::Base64 | Encoding::Base64Url => Ok(decode_base64(&s)),
    }
}

fn bytes_to_str(bytes: Vec<u8>, enc: String) -> std::result::Result<String, HostError> {
    match parse_encoding(&enc)? {
        Encoding::Utf8 => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Encoding::Ascii => Ok(bytes.into_iter().map(|b| (b & 0x7F) as char).collect()),
        Encoding::Latin1 => Ok(bytes.into_iter().map(|b| b as char).collect()),
        Encoding::Utf16Le => {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            Ok(String::from_utf16_lossy(&units))
        }
        Encoding::Hex => Ok(encode_hex(&bytes)),
        Encoding::Base64 => Ok(encode_base64(&bytes, false)),
        Encoding::Base64Url => Ok(encode_base64(&bytes, true)),
    }
}

fn byte_length(s: String, enc: String) -> std::result::Result<i32, HostError> {
    Ok(str_to_bytes(s, enc)?.len() as i32)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Node.js `Buffer.from(hex, 'hex')`: parses pairs until the first invalid
/// char.
fn decode_hex(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 2);
    let mut i = 0;
    while i + 1 < b.len() {
        let (Some(hi), Some(lo)) = (hex_val(b[i]), hex_val(b[i + 1])) else {
            break;
        };
        out.push((hi << 4) | lo);
        i += 2;
    }
    out
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// Node.js permissive base64/base64url decoder: ignores non-alphabet chars and
/// stops at `=`.
fn decode_base64(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in s.bytes() {
        if b == b'=' {
            break;
        }
        let Some(v) = b64_val(b) else {
            continue;
        };
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    out
}

fn encode_base64(bytes: &[u8], url_safe: bool) -> String {
    let table: &[u8; 64] = if url_safe {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
    } else {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    };
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(table[((n >> 18) & 63) as usize] as char);
        out.push(table[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(table[((n >> 6) & 63) as usize] as char);
        } else if !url_safe {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(table[(n & 63) as usize] as char);
        } else if !url_safe {
            out.push('=');
        }
    }
    out
}

fn f32_to_bytes(v: f64, le: bool) -> Vec<u8> {
    let f = v as f32;
    if le {
        f.to_le_bytes().to_vec()
    } else {
        f.to_be_bytes().to_vec()
    }
}

fn bytes_to_f32(b: Vec<u8>, off: i32, le: bool) -> std::result::Result<f64, HostError> {
    let off = usize::try_from(off).map_err(|_| HostError::range_error("Index out of range"))?;
    if off + 4 > b.len() {
        return Err(HostError::range_error("Index out of range"));
    }
    let arr = [b[off], b[off + 1], b[off + 2], b[off + 3]];
    let f = if le {
        f32::from_le_bytes(arr)
    } else {
        f32::from_be_bytes(arr)
    };
    Ok(f as f64)
}

fn f64_to_bytes(v: f64, le: bool) -> Vec<u8> {
    if le {
        v.to_le_bytes().to_vec()
    } else {
        v.to_be_bytes().to_vec()
    }
}

fn bytes_to_f64(b: Vec<u8>, off: i32, le: bool) -> std::result::Result<f64, HostError> {
    let off = usize::try_from(off).map_err(|_| HostError::range_error("Index out of range"))?;
    if off + 8 > b.len() {
        return Err(HostError::range_error("Index out of range"));
    }
    let arr = [
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ];
    Ok(if le {
        f64::from_le_bytes(arr)
    } else {
        f64::from_be_bytes(arr)
    })
}

fn host_atob(s: String) -> std::result::Result<String, HostError> {
    let cleaned: String = s
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C'))
        .collect();
    if cleaned.len() % 4 == 1 {
        return Err(HostError::msg("Invalid character"));
    }
    let mut pad_seen = false;
    for ch in cleaned.bytes() {
        if ch == b'=' {
            pad_seen = true;
            continue;
        }
        if pad_seen || !matches!(ch, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/') {
            return Err(HostError::msg("Invalid character"));
        }
    }
    let bytes = decode_base64(&cleaned);
    Ok(bytes.into_iter().map(|b| b as char).collect())
}

fn host_btoa(s: String) -> std::result::Result<String, HostError> {
    let mut bytes = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let code = ch as u32;
        if code > 0xFF {
            return Err(HostError::msg("Invalid character"));
        }
        bytes.push(code as u8);
    }
    Ok(encode_base64(&bytes, false))
}

fn percent_decode_bytes(s: &str) -> std::result::Result<Vec<u8>, HostError> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() {
                return Err(HostError::msg("URI malformed"));
            }
            let (Some(hi), Some(lo)) = (hex_val(b[i + 1]), hex_val(b[i + 2])) else {
                return Err(HostError::msg("URI malformed"));
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn file_url_to_path(url: String) -> std::result::Result<String, HostError> {
    let rest = url
        .strip_prefix("file://")
        .ok_or_else(|| HostError::type_error("The URL must be of scheme file"))?;
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let decoded_bytes = percent_decode_bytes(path)?;
    let decoded = String::from_utf8(decoded_bytes)
        .map_err(|_| HostError::type_error("Invalid UTF-8 in file URL path"))?;
    if cfg!(windows) {
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            let unc = decoded.replace('/', "\\");
            return Ok(format!("\\\\{host}{unc}"));
        }
        let p = decoded.strip_prefix('/').unwrap_or(&decoded);
        let bytes = p.as_bytes();
        if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
            return Err(HostError::type_error("File URL path must be absolute"));
        }
        Ok(p.replace('/', "\\"))
    } else {
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return Err(HostError::type_error(
                "File URL host must be \"localhost\" or empty",
            ));
        }
        Ok(decoded)
    }
}

fn path_to_file_url(path: String) -> String {
    let abs = if std::path::Path::new(&path).is_absolute() {
        std::path::PathBuf::from(&path)
    } else {
        std::env::current_dir().unwrap_or_default().join(&path)
    };
    let raw = abs.to_string_lossy();
    let normalized = if cfg!(windows) {
        format!("/{}", raw.replace('\\', "/").trim_start_matches('/'))
    } else {
        raw.into_owned()
    };
    let mut out = String::from("file://");
    for b in normalized.bytes() {
        match b {
            b'%' => out.push_str("%25"),
            b' ' => out.push_str("%20"),
            b'#' => out.push_str("%23"),
            b'?' => out.push_str("%3F"),
            b'\n' => out.push_str("%0A"),
            b'\r' => out.push_str("%0D"),
            b'\t' => out.push_str("%09"),
            b'[' => out.push_str("%5B"),
            b']' => out.push_str("%5D"),
            0x00..=0x1F | 0x7F..=0xFF => {
                out.push_str(&format!("%{:02X}", b));
            }
            _ => out.push(b as char),
        }
    }
    out
}

fn strip_vt(s: String) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1B && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    // CSI sequence: ESC [ ... final byte 0x40..=0x7E
                    i += 2;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    continue;
                }
                b']' => {
                    // OSC sequence: ESC ] ... (BEL or ESC \)
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                _ => {
                    i += 2;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
