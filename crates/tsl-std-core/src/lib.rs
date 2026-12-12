//! Core Node.js-compatible standard library modules for `ts-lite`:
//!
//! - `node:buffer` (`buffer`) — `Buffer`, `Blob`, `atob`, `btoa`
//! - `node:events` (`events`)
//! - `node:assert` (`assert`) and `node:assert/strict` (`assert/strict`)
//! - `node:url` (`url`) — WHATWG `URL` (`url` + `idna`), `URLSearchParams`,
//!   `domainToASCII`, `domainToUnicode`, `fileURLToPath`, `pathToFileURL`
//! - `node:querystring` (`querystring`)
//! - `node:util` (`util`) & `node:util/types` (`util/types`) — `format`,
//!   `inspect`, `isDeepStrictEqual`, `TextEncoder`, `TextDecoder`
//!   (`encoding_rs`), `parseArgs`, `promisify`, `callbackify`, `types`
//! - `node:punycode` (`punycode`)
//! - `node:constants` (`constants`)
//! - `node:console` (`console`)
//! - `node:diagnostics_channel` (`diagnostics_channel`)
//! - `node:async_hooks` (`async_hooks`) — `AsyncLocalStorage`

use std::sync::OnceLock;

use base64::Engine as _;
use tsl_native::{ts_module, Extension, HostError, HostModule};

static SHARED_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Returns the current Tokio runtime handle if called inside a Tokio context,
/// otherwise falls back to a lazily-initialized shared multi-threaded Tokio
/// runtime (e.g. when top-level JS calls an async/IO starter before
/// `Vm::block_on_idle()` enters its runtime).
pub fn tokio_handle() -> tokio::runtime::Handle {
    tokio::runtime::Handle::try_current().unwrap_or_else(|_| {
        SHARED_RT
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("failed to initialize shared tokio runtime")
            })
            .handle()
            .clone()
    })
}

/// Enters the shared Tokio runtime for the duration of `poll` so async host
/// functions using `tokio::fs` / `tokio::net` / `tokio::process` work even
/// across a `cdylib` boundary where the host's Tokio TLS is separate.
pub fn enter_tokio(poll: &mut dyn FnMut()) {
    let _guard = tokio_handle().enter();
    poll();
}

/// Runs blocking work on Tokio's managed blocking thread pool
/// (`tokio::task::spawn_blocking`) and resolves as a `Future` without blocking
/// the VM event loop.
pub async fn spawn_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio_handle()
        .spawn_blocking(f)
        .await
        .expect("blocking task panicked")
}

pub const BUFFER_TS: &str = include_str!("../ts/buffer.ts");
pub const EVENTS_TS: &str = include_str!("../ts/events.ts");
pub const ASSERT_TS: &str = include_str!("../ts/assert.ts");
pub const ASSERT_STRICT_TS: &str = include_str!("../ts/assert_strict.ts");
pub const URL_TS: &str = include_str!("../ts/url.ts");
pub const QUERYSTRING_TS: &str = include_str!("../ts/querystring.ts");
pub const UTIL_TS: &str = include_str!("../ts/util.ts");
pub const UTIL_TYPES_TS: &str = include_str!("../ts/util_types.ts");
pub const PUNYCODE_TS: &str = include_str!("../ts/punycode.ts");
pub const CONSTANTS_TS: &str = include_str!("../ts/constants.ts");
pub const CONSOLE_TS: &str = include_str!("../ts/console.ts");
pub const DIAGNOSTICS_CHANNEL_TS: &str = include_str!("../ts/diagnostics_channel.ts");
pub const ASYNC_HOOKS_TS: &str = include_str!("../ts/async_hooks.ts");

/// Builds the `tsl-std-core` extension (`host:tsl_std_core` plus all core
/// `node:*` virtual TypeScript modules).
pub fn extension() -> Extension {
    Extension::new("tsl-std-core")
        .host_module(host_module())
        .ts_modules([
            ("node:buffer", BUFFER_TS),
            ("node:events", EVENTS_TS),
            ("node:util", UTIL_TS),
            ("node:util/types", UTIL_TYPES_TS),
            ("node:assert", ASSERT_TS),
            ("node:assert/strict", ASSERT_STRICT_TS),
            ("node:url", URL_TS),
            ("node:querystring", QUERYSTRING_TS),
            ("node:punycode", PUNYCODE_TS),
            ("node:constants", CONSTANTS_TS),
            ("node:console", CONSOLE_TS),
            ("node:diagnostics_channel", DIAGNOSTICS_CHANNEL_TS),
            ("node:async_hooks", ASYNC_HOOKS_TS),
        ])
}

tsl_native::define_extension!(extension());

/// Low-level Rust host module (`host:tsl_std_core`).
pub fn host_module() -> HostModule {
    host_core::module()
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

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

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

fn decode_base64_permissive(s: &str) -> Vec<u8> {
    // Node.js permissive base64/base64url decoder: ignores
    // whitespace/non-alphabet chars, normalizes base64url chars (`-` -> `+`,
    // `_` -> `/`), stops at `=`.
    let mut cleaned = Vec::with_capacity(s.len());
    for b in s.bytes() {
        if b == b'=' {
            break;
        }
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' => cleaned.push(b),
            b'-' => cleaned.push(b'+'),
            b'_' => cleaned.push(b'/'),
            _ => {}
        }
    }
    if cleaned.len() % 4 == 1 {
        cleaned.pop();
    }
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(&cleaned)
        .unwrap_or_default()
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

#[ts_module(name = "host:tsl_std_core")]
mod host_core {
    use super::*;

    #[ts_fn]
    pub fn is_encoding(enc: &str) -> bool {
        !enc.is_empty() && parse_encoding(enc).is_ok()
    }

    #[ts_fn]
    pub fn str_to_bytes(s: &str, enc: &str) -> std::result::Result<Vec<u8>, HostError> {
        match parse_encoding(enc)? {
            Encoding::Utf8 => Ok(s.as_bytes().to_vec()),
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
            Encoding::Hex => Ok(decode_hex(s)),
            Encoding::Base64 | Encoding::Base64Url => Ok(decode_base64_permissive(s)),
        }
    }

    #[ts_fn]
    pub fn bytes_to_str(bytes: &[u8], enc: &str) -> std::result::Result<String, HostError> {
        match parse_encoding(enc)? {
            Encoding::Utf8 => Ok(String::from_utf8_lossy(bytes).into_owned()),
            Encoding::Ascii => Ok(bytes.iter().map(|&b| (b & 0x7F) as char).collect()),
            Encoding::Latin1 => Ok(bytes.iter().map(|&b| b as char).collect()),
            Encoding::Utf16Le => {
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                Ok(String::from_utf16_lossy(&units))
            }
            Encoding::Hex => Ok(encode_hex(bytes)),
            Encoding::Base64 => Ok(base64::engine::general_purpose::STANDARD.encode(bytes)),
            Encoding::Base64Url => {
                Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
            }
        }
    }

    #[ts_fn]
    pub fn byte_length(s: &str, enc: &str) -> std::result::Result<i32, HostError> {
        Ok(str_to_bytes(s, enc)?.len() as i32)
    }

    /// Multi-encoding TextDecoder backed by `encoding_rs` (supports UTF-8,
    /// UTF-16LE/BE, Latin-1/Windows-1252, GBK/GB18030, Shift_JIS, EUC-JP,
    /// EUC-KR, Big5, ISO-8859-*, etc.).
    #[ts_fn]
    pub fn text_decoder_canonical(label: &str) -> std::result::Result<String, HostError> {
        let trimmed = label.trim();
        let l = if trimmed.is_empty() { "utf-8" } else { trimmed };
        let Some(enc) = encoding_rs::Encoding::for_label(l.as_bytes()) else {
            return Err(HostError::range_error(format!(
                "The \"{label}\" encoding is not supported"
            )));
        };
        Ok(enc.name().to_ascii_lowercase())
    }

    #[ts_fn]
    pub fn text_decode(
        bytes: &[u8],
        label: &str,
        fatal: bool,
        ignore_bom: bool,
    ) -> std::result::Result<String, HostError> {
        let enc = encoding_rs::Encoding::for_label(label.trim().as_bytes())
            .ok_or_else(|| HostError::range_error(format!("Unsupported encoding: {label}")))?;
        let slice = if !ignore_bom {
            if enc == encoding_rs::UTF_8 && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                &bytes[3..]
            } else if (enc == encoding_rs::UTF_16LE && bytes.starts_with(&[0xFF, 0xFE]))
                || (enc == encoding_rs::UTF_16BE && bytes.starts_with(&[0xFE, 0xFF]))
            {
                &bytes[2..]
            } else {
                bytes
            }
        } else {
            bytes
        };
        let (cow, had_errors) = enc.decode_without_bom_handling(slice);
        if fatal && had_errors {
            return Err(HostError::type_error(
                "The encoded data was not valid for encoding",
            ));
        }
        Ok(cow.into_owned())
    }

    #[ts_fn]
    pub fn f32_to_bytes(v: f64, le: bool) -> Vec<u8> {
        let f = v as f32;
        if le {
            f.to_le_bytes().to_vec()
        } else {
            f.to_be_bytes().to_vec()
        }
    }

    #[ts_fn]
    pub fn bytes_to_f32(b: &[u8], off: i32, le: bool) -> std::result::Result<f64, HostError> {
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

    #[ts_fn]
    pub fn f64_to_bytes(v: f64, le: bool) -> Vec<u8> {
        if le {
            v.to_le_bytes().to_vec()
        } else {
            v.to_be_bytes().to_vec()
        }
    }

    #[ts_fn]
    pub fn bytes_to_f64(b: &[u8], off: i32, le: bool) -> std::result::Result<f64, HostError> {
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

    #[ts_fn]
    pub fn bytes_to_bigint64_str(
        b: &[u8],
        off: i32,
        le: bool,
        signed: bool,
    ) -> std::result::Result<String, HostError> {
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
        if signed {
            let v = if le {
                i64::from_le_bytes(arr)
            } else {
                i64::from_be_bytes(arr)
            };
            Ok(v.to_string())
        } else {
            let v = if le {
                u64::from_le_bytes(arr)
            } else {
                u64::from_be_bytes(arr)
            };
            Ok(v.to_string())
        }
    }

    #[ts_fn]
    pub fn bigint64_str_to_bytes(
        s: &str,
        le: bool,
        signed: bool,
    ) -> std::result::Result<Vec<u8>, HostError> {
        if signed {
            let v: i64 = s
                .parse()
                .map_err(|_| HostError::range_error("Value out of signed 64-bit integer range"))?;
            Ok(if le {
                v.to_le_bytes().to_vec()
            } else {
                v.to_be_bytes().to_vec()
            })
        } else {
            let v: u64 = s.parse().map_err(|_| {
                HostError::range_error("Value out of unsigned 64-bit integer range")
            })?;
            Ok(if le {
                v.to_le_bytes().to_vec()
            } else {
                v.to_be_bytes().to_vec()
            })
        }
    }

    #[ts_fn]
    pub fn atob(s: &str) -> std::result::Result<String, HostError> {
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
        let bytes = decode_base64_permissive(&cleaned);
        Ok(bytes.into_iter().map(|b| b as char).collect())
    }

    #[ts_fn]
    pub fn btoa(s: &str) -> std::result::Result<String, HostError> {
        let mut bytes = Vec::with_capacity(s.len());
        for ch in s.chars() {
            let code = ch as u32;
            if code > 0xFF {
                return Err(HostError::msg("Invalid character"));
            }
            bytes.push(code as u8);
        }
        Ok(base64::engine::general_purpose::STANDARD.encode(&bytes))
    }

    #[ts_fn]
    pub fn is_windows() -> bool {
        cfg!(windows)
    }

    /// WHATWG URL parser backed by the `url` crate. Returns 9 parts:
    /// `[protocol, username, password, hostname, port, pathname, search, hash,
    /// hasAuthority("1"/"0")]`.
    #[ts_fn]
    pub fn parse_url(input: &str, base: &str) -> std::result::Result<Vec<String>, HostError> {
        let parsed = if base.is_empty() {
            url::Url::parse(input)
        } else {
            let base_url = url::Url::parse(base)
                .map_err(|e| HostError::type_error(format!("Invalid base URL '{base}': {e}")))?;
            base_url.join(input)
        }
        .map_err(|e| HostError::type_error(format!("Invalid URL '{input}': {e}")))?;

        let protocol = format!("{}:", parsed.scheme());
        let username = parsed.username().to_string();
        let password = parsed.password().unwrap_or("").to_string();
        let hostname = parsed.host_str().unwrap_or("").to_string();
        let port = parsed.port().map(|p| p.to_string()).unwrap_or_default();
        let pathname = parsed.path().to_string();
        let search = parsed
            .query()
            .filter(|q| !q.is_empty())
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        let hash = parsed
            .fragment()
            .filter(|f| !f.is_empty())
            .map(|f| format!("#{f}"))
            .unwrap_or_default();
        let has_auth = if parsed.has_authority() { "1" } else { "0" }.to_string();
        Ok(vec![
            protocol, username, password, hostname, port, pathname, search, hash, has_auth,
        ])
    }

    #[ts_fn]
    pub fn domain_to_ascii(domain: &str) -> String {
        idna::domain_to_ascii(domain).unwrap_or_default()
    }

    #[ts_fn]
    pub fn domain_to_unicode(domain: &str) -> String {
        let (out, _res) = idna::domain_to_unicode(domain);
        out
    }

    #[ts_fn]
    pub fn file_url_to_path(url_str: &str) -> std::result::Result<String, HostError> {
        let rest = url_str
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

    #[ts_fn]
    pub fn path_to_file_url(path: &str) -> String {
        let abs = if std::path::Path::new(path).is_absolute() {
            std::path::PathBuf::from(path)
        } else {
            std::env::current_dir().unwrap_or_default().join(path)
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

    #[ts_fn]
    pub fn strip_vt(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == 0x1B && i + 1 < bytes.len() {
                match bytes[i + 1] {
                    b'[' => {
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

    #[ts_fn]
    pub fn write_stdout(s: &str) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
    }

    #[ts_fn]
    pub fn write_stderr(s: &str) {
        use std::io::Write;
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(s.as_bytes());
        let _ = err.flush();
    }
}
