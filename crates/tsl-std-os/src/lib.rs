//! Node.js-compatible `node:os` module for `ts-lite`, backed by `sysinfo`.

use std::net::IpAddr;

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, Networks, RefreshKind, System};
use ts_lite::{ts_module, HostModule, Result, Vm};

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
    host_os::module()
}

fn prefix_to_netmask_v4(prefix: u8) -> String {
    let mask = if prefix == 0 {
        0u32
    } else if prefix >= 32 {
        u32::MAX
    } else {
        u32::MAX << (32 - prefix)
    };
    let [a, b, c, d] = mask.to_be_bytes();
    format!("{a}.{b}.{c}.{d}")
}

fn prefix_to_netmask_v6(prefix: u8) -> String {
    let mask = if prefix == 0 {
        0u128
    } else if prefix >= 128 {
        u128::MAX
    } else {
        u128::MAX << (128 - prefix)
    };
    std::net::Ipv6Addr::from(mask).to_string()
}

#[ts_module(name = "host:tsl_std_os")]
mod host_os {
    use super::*;

    #[ts_fn]
    pub fn platform() -> String {
        match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            other => other,
        }
        .to_string()
    }

    #[ts_fn]
    pub fn arch() -> String {
        match std::env::consts::ARCH {
            "x86_64" => "x64",
            "x86" => "ia32",
            "aarch64" => "arm64",
            other => other,
        }
        .to_string()
    }

    #[ts_fn]
    pub fn os_type() -> String {
        match std::env::consts::OS {
            "windows" => "Windows_NT",
            "macos" => "Darwin",
            "linux" => "Linux",
            other => other,
        }
        .to_string()
    }

    #[ts_fn]
    pub fn release() -> String {
        System::kernel_version()
            .or_else(System::os_version)
            .unwrap_or_else(|| "0.0.0".to_string())
    }

    #[ts_fn]
    pub fn version() -> String {
        System::long_os_version().unwrap_or_else(|| format!("{} {}", os_type(), release()))
    }

    #[ts_fn]
    pub fn hostname() -> String {
        System::host_name().unwrap_or_else(|| "localhost".to_string())
    }

    #[ts_fn]
    pub fn homedir() -> String {
        std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default()
    }

    #[ts_fn]
    pub fn tmpdir() -> String {
        let mut p = std::env::temp_dir().to_string_lossy().into_owned();
        if p.len() > 1 && (p.ends_with('/') || p.ends_with('\\')) && !p.ends_with(":\\") {
            p.pop();
        }
        p
    }

    #[ts_fn]
    pub fn cpu_count() -> i32 {
        std::thread::available_parallelism()
            .map(|n| n.get() as i32)
            .unwrap_or(1)
    }

    /// Returns flat `[model, speed_mhz, ...]` pairs for each logical CPU.
    #[ts_fn]
    pub fn cpus_flat() -> Vec<String> {
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing().with_frequency()),
        );
        let mut out = Vec::with_capacity(sys.cpus().len() * 2);
        for cpu in sys.cpus() {
            let brand = cpu.brand().trim();
            out.push(if brand.is_empty() {
                cpu.name().to_string()
            } else {
                brand.to_string()
            });
            out.push(cpu.frequency().to_string());
        }
        out
    }

    #[ts_fn]
    pub fn endianness() -> String {
        if cfg!(target_endian = "little") {
            "LE".to_string()
        } else {
            "BE".to_string()
        }
    }

    #[ts_fn]
    pub fn eol() -> String {
        if cfg!(windows) {
            "\r\n".to_string()
        } else {
            "\n".to_string()
        }
    }

    #[ts_fn]
    pub fn dev_null() -> String {
        if cfg!(windows) {
            "\\\\.\\nul".to_string()
        } else {
            "/dev/null".to_string()
        }
    }

    #[ts_fn]
    pub fn username() -> String {
        std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "unknown".to_string())
    }

    #[ts_fn]
    pub fn totalmem() -> f64 {
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
        );
        sys.total_memory() as f64
    }

    #[ts_fn]
    pub fn freemem() -> f64 {
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
        );
        sys.available_memory() as f64
    }

    #[ts_fn]
    pub fn uptime() -> f64 {
        System::uptime() as f64
    }

    #[ts_fn]
    pub fn loadavg() -> Vec<f64> {
        let avg = System::load_average();
        vec![avg.one, avg.five, avg.fifteen]
    }

    /// Returns flat tuples `[ifaceName, address, netmask, family, mac,
    /// internal("1"/"0"), cidr, ...]`.
    #[ts_fn]
    pub fn network_interfaces_flat() -> Vec<String> {
        let networks = Networks::new_with_refreshed_list();
        let mut out = Vec::new();
        for (name, data) in &networks {
            let mac = data.mac_address().to_string();
            for ip_net in data.ip_networks() {
                let addr = ip_net.addr;
                let prefix = ip_net.prefix;
                let (family, netmask) = match addr {
                    IpAddr::V4(_) => ("IPv4", prefix_to_netmask_v4(prefix)),
                    IpAddr::V6(_) => ("IPv6", prefix_to_netmask_v6(prefix)),
                };
                let internal = if addr.is_loopback() { "1" } else { "0" };
                let cidr = format!("{addr}/{prefix}");
                out.push(name.clone());
                out.push(addr.to_string());
                out.push(netmask);
                out.push(family.to_string());
                out.push(mac.clone());
                out.push(internal.to_string());
                out.push(cidr);
            }
        }
        out
    }
}
