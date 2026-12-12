//! Umbrella crate for the Node.js-compatible `ts-lite` standard library (H1).
//!
//! Each domain also lives in its own independent crate so embedders can pick
//! only the host capabilities they want:
//!
//! - [`core`] (`tsl-std-core`): `node:buffer`, `node:events`, `node:assert`,
//!   `node:assert/strict`, `node:url`, `node:querystring`, `node:util`,
//!   `node:util/types`, `node:punycode`, `node:constants`, `node:console`,
//!   `node:diagnostics_channel`, `node:async_hooks`
//! - [`path`] (`tsl-std-path`): `node:path`, `node:path/posix`,
//!   `node:path/win32`
//! - [`os`] (`tsl-std-os`): `node:os`
//! - [`fs`] (`tsl-std-fs`): `node:fs`, `node:fs/promises`
//! - [`process`] (`tsl-std-process`): `node:process`, `node:child_process`,
//!   `node:timers`, `node:timers/promises`, `node:perf_hooks`
//! - [`crypto`] (`tsl-std-crypto`): `node:crypto`
//! - [`zlib`] (`tsl-std-zlib`): `node:zlib`
//! - [`stream`] (`tsl-std-stream`): `node:stream`, `node:stream/promises`,
//!   `node:stream/consumers`, `node:stream/web`, `node:string_decoder`,
//!   `node:readline`, `node:readline/promises`
//! - [`net`] (`tsl-std-net`): `node:net`, `node:dgram`, `node:tls`, `node:dns`,
//!   `node:dns/promises`, `node:http`, `node:https`, `node:http2`

use ts_lite::{Result, Vm};
pub use tsl_std_core as core;
pub use tsl_std_crypto as crypto;
pub use tsl_std_fs as fs;
pub use tsl_std_net as net;
pub use tsl_std_os as os;
pub use tsl_std_path as path;
pub use tsl_std_process as process;
pub use tsl_std_stream as stream;
pub use tsl_std_zlib as zlib;

/// Registers all Node.js-compatible standard library modules on `vm`, using
/// `std::env::args()` for `process.argv`.
pub fn register_all(vm: &mut Vm) -> Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    register_all_with_args(vm, argv)
}

/// Registers all Node.js-compatible standard library modules on `vm` with an
/// explicit `process.argv`.
pub fn register_all_with_args(vm: &mut Vm, argv: Vec<String>) -> Result<()> {
    core::register(vm)?;
    path::register(vm)?;
    os::register(vm)?;
    fs::register(vm)?;
    process::register_with_args(vm, argv)?;
    crypto::register(vm)?;
    zlib::register(vm)?;
    stream::register(vm)?;
    net::register(vm)?;
    Ok(())
}
