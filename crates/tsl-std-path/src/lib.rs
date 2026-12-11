//! Node.js-compatible `node:path`, `node:path/posix`, and `node:path/win32`
//! modules for `ts-lite`.

use ts_lite::{HostModule, Result, Vm};

pub const PATH_TS: &str = include_str!("../ts/path.ts");
pub const PATH_POSIX_TS: &str = include_str!("../ts/path_posix.ts");
pub const PATH_WIN32_TS: &str = include_str!("../ts/path_win32.ts");

/// Registers `node:path`, `node:path/posix`, and `node:path/win32` (and their
/// bare aliases) on `vm`. Safe to call multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    if !vm.has_module("host:tsl_std_path") {
        vm.register_module(host_module())?;
    }
    for (name, src) in [
        ("node:path", PATH_TS),
        ("node:path/posix", PATH_POSIX_TS),
        ("node:path/win32", PATH_WIN32_TS),
    ] {
        if !vm.has_ts_module(name) {
            vm.register_ts_module(name, src)?;
        }
    }
    Ok(())
}

pub fn host_module() -> HostModule {
    HostModule::new("host:tsl_std_path")
        .func("isWindows", || cfg!(windows))
        .func("cwd", || {
            std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| {
                    if cfg!(windows) {
                        "C:\\".to_string()
                    } else {
                        "/".to_string()
                    }
                })
        })
}
