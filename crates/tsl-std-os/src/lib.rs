//! Node.js-compatible `node:os` module for `ts-lite`.

use ts_lite::{HostModule, Result, Vm};

pub const OS_TS: &str = include_str!("../ts/os.ts");

/// Registers `node:os` (and bare alias `os`) on `vm`. Safe to call multiple
/// times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    if !vm.has_module("host:tsl_std_os") {
        vm.register_module(host_module())?;
    }
    if !vm.has_ts_module("node:os") {
        vm.register_ts_module("node:os", OS_TS)?;
    }
    Ok(())
}

pub fn host_module() -> HostModule {
    HostModule::new("host:tsl_std_os")
        .func("platform", os_platform)
        .func("arch", os_arch)
        .func("osType", os_type)
        .func("release", os_release)
        .func("hostname", os_hostname)
        .func("homedir", os_homedir)
        .func("tmpdir", os_tmpdir)
        .func("cpuCount", cpu_count)
        .func("endianness", os_endianness)
        .func("eol", os_eol)
        .func("devNull", os_dev_null)
        .func("username", os_username)
        .func("totalmem", os_totalmem)
        .func("freemem", os_freemem)
        .func("uptime", os_uptime)
}

fn os_platform() -> String {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
    .to_string()
}

fn os_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        other => other,
    }
    .to_string()
}

fn os_type() -> String {
    match std::env::consts::OS {
        "windows" => "Windows_NT",
        "macos" => "Darwin",
        "linux" => "Linux",
        other => other,
    }
    .to_string()
}

fn os_release() -> String {
    #[cfg(windows)]
    {
        std::env::var("OS").unwrap_or_else(|_| "10.0.0".to_string())
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "0.0.0".to_string())
    }
}

fn os_hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .or_else(|_| std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()))
        .unwrap_or_else(|_| "localhost".to_string())
}

fn os_homedir() -> String {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default()
}

fn os_tmpdir() -> String {
    let mut p = std::env::temp_dir().to_string_lossy().into_owned();
    if p.len() > 1 && (p.ends_with('/') || p.ends_with('\\')) && !p.ends_with(":\\") {
        p.pop();
    }
    p
}

fn cpu_count() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as i32)
        .unwrap_or(1)
}

fn os_endianness() -> String {
    if cfg!(target_endian = "little") {
        "LE".to_string()
    } else {
        "BE".to_string()
    }
}

fn os_eol() -> String {
    if cfg!(windows) {
        "\r\n".to_string()
    } else {
        "\n".to_string()
    }
}

fn os_dev_null() -> String {
    if cfg!(windows) {
        "\\\\.\\nul".to_string()
    } else {
        "/dev/null".to_string()
    }
}

fn os_username() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".to_string())
}

#[cfg(windows)]
fn os_memory_info() -> (f64, f64) {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut status = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok != 0 {
        (status.ull_total_phys as f64, status.ull_avail_phys as f64)
    } else {
        (0.0, 0.0)
    }
}

#[cfg(not(windows))]
fn os_memory_info() -> (f64, f64) {
    if let Ok(info) = std::fs::read_to_string("/proc/meminfo") {
        let mut total = 0.0;
        let mut avail = 0.0;
        for line in info.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    total = kb * 1024.0;
                }
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    avail = kb * 1024.0;
                }
            }
        }
        return (total, avail);
    }
    (0.0, 0.0)
}

fn os_totalmem() -> f64 {
    os_memory_info().0
}

fn os_freemem() -> f64 {
    os_memory_info().1
}

fn os_uptime() -> f64 {
    #[cfg(windows)]
    {
        extern "system" {
            fn GetTickCount64() -> u64;
        }
        (unsafe { GetTickCount64() } as f64) / 1000.0
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.0)
    }
}
