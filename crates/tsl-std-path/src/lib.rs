//! Node.js-compatible `tsl:path`, `tsl:path/posix`, and `tsl:path/win32`
//! modules for `ts-lite`.

use tsl_native::{ts_module, Extension, HostModule};

pub const PATH_TS: &str = include_str!("../ts/path.ts");
pub const PATH_POSIX_TS: &str = include_str!("../ts/path_posix.ts");
pub const PATH_WIN32_TS: &str = include_str!("../ts/path_win32.ts");

/// Builds the `tsl-std-path` extension (`tsl:path`, `tsl:path/posix`,
/// `tsl:path/win32`).
pub fn extension() -> Extension {
    Extension::new("tsl-std-path")
        .host_module(host_module())
        .ts_modules([
            ("tsl:path", PATH_TS),
            ("tsl:path/posix", PATH_POSIX_TS),
            ("tsl:path/win32", PATH_WIN32_TS),
        ])
}

tsl_native::define_extension!(extension());

pub fn host_module() -> HostModule {
    host_path::module()
}

#[ts_module(name = "host:tsl_std_path")]
mod host_path {
    #[ts_fn]
    pub fn is_windows() -> bool {
        cfg!(windows)
    }

    #[ts_fn]
    pub fn cwd() -> String {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| {
                if cfg!(windows) {
                    "C:\\".to_string()
                } else {
                    "/".to_string()
                }
            })
    }
}
