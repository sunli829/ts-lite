//! Umbrella extension crate for the Node.js-compatible `ts-lite` standard
//! library (H1).
//!
//! Built on the unified `tsl-native` / `tsl-abi` v2 extension architecture
//! (zero dependency on `ts-lite`):
//!
//! - **Static linking (`rlib`)**: `vm.register_extension(tsl_std::entry)?;` (or
//!   register individual sub-extensions such as
//!   `vm.register_extension(tsl_std::fs::entry)?;`).
//! - **Dynamic linking (`cdylib`)**: `vm.load_native("path/to/tsl_std.dll")?;`
//!   or `tsl run --no-std --ext path/to/tsl_std.dll app.ts`.
//!
//! Each domain also lives in its own independent extension crate so embedders
//! can pick only the host capabilities they want:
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
//!   `node:dns/promises`, `node:http`, `node:https`, `node:http2`, `node:fetch`

use tsl_native::Extension;
pub use tsl_std_core as core;
pub use tsl_std_crypto as crypto;
pub use tsl_std_fs as fs;
pub use tsl_std_net as net;
pub use tsl_std_os as os;
pub use tsl_std_path as path;
pub use tsl_std_process as process;
pub use tsl_std_stream as stream;
pub use tsl_std_zlib as zlib;

/// Builds the combined `tsl-std` extension containing all standard library
/// host modules and embedded TypeScript modules.
pub fn extension() -> Extension {
    Extension::new("tsl-std")
        .with(core::extension())
        .with(path::extension())
        .with(os::extension())
        .with(fs::extension())
        .with(process::extension())
        .with(crypto::extension())
        .with(zlib::extension())
        .with(stream::extension())
        .with(net::extension())
}

tsl_native::export_extension!(extension());
