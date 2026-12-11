//! Node.js-compatible `node:process`, `node:child_process`, `node:timers`,
//! `node:timers/promises`, and `node:perf_hooks` modules for `ts-lite`.

use std::{
    io::Write,
    process::Command,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use ts_lite::{HostError, HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

pub const PROCESS_TS: &str = include_str!("../ts/process.ts");
pub const CHILD_PROCESS_TS: &str = include_str!("../ts/child_process.ts");
pub const TIMERS_TS: &str = include_str!("../ts/timers.ts");
pub const TIMERS_PROMISES_TS: &str = include_str!("../ts/timers_promises.ts");
pub const PERF_HOOKS_TS: &str = include_str!("../ts/perf_hooks.ts");

/// Registers `node:process`, `node:child_process`, `node:timers`,
/// `node:timers/promises`, and `node:perf_hooks` (and bare aliases) using the
/// current process's `std::env::args()`. Safe to call multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    register_with_args(vm, argv)
}

/// Same as [`register`], but supplies an explicit `process.argv` list.
pub fn register_with_args(vm: &mut Vm, argv: Vec<String>) -> Result<()> {
    tsl_std_core::register(vm)?;
    if !vm.has_module("host:tsl_std_process") {
        vm.register_module(host_module(argv))?;
    }
    for (name, src) in [
        ("node:process", PROCESS_TS),
        ("node:child_process", CHILD_PROCESS_TS),
        ("node:timers", TIMERS_TS),
        ("node:timers/promises", TIMERS_PROMISES_TS),
        ("node:perf_hooks", PERF_HOOKS_TS),
    ] {
        if !vm.has_ts_module(name) {
            vm.register_ts_module(name, src)?;
        }
    }
    Ok(())
}

fn run_command(
    file: String,
    args: Vec<String>,
    cwd: String,
    stdin_data: Vec<u8>,
) -> std::result::Result<Vec<String>, HostError> {
    let mut cmd = Command::new(&file);
    cmd.args(&args);
    if !cwd.is_empty() {
        cmd.current_dir(&cwd);
    }
    if !stdin_data.is_empty() {
        cmd.stdin(std::process::Stdio::piped());
    } else {
        cmd.stdin(std::process::Stdio::null());
    }
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| HostError::msg(format!("spawn {file} failed: {e}")))?;
    if !stdin_data.is_empty() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&stdin_data);
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| HostError::msg(format!("wait {file} failed: {e}")))?;
    let status = output.status.code().unwrap_or(-1).to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    Ok(vec![status, stdout, stderr])
}

fn run_shell(
    command: String,
    cwd: String,
    stdin_data: Vec<u8>,
) -> std::result::Result<Vec<String>, HostError> {
    #[cfg(windows)]
    {
        run_command(
            "cmd.exe".to_string(),
            vec![
                "/d".to_string(),
                "/s".to_string(),
                "/c".to_string(),
                command,
            ],
            cwd,
            stdin_data,
        )
    }
    #[cfg(not(windows))]
    {
        run_command(
            "/bin/sh".to_string(),
            vec!["-c".to_string(), command],
            cwd,
            stdin_data,
        )
    }
}

pub fn host_module(argv: Vec<String>) -> HostModule {
    let argv = Arc::new(argv);
    let started = Instant::now();
    let time_origin = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);

    let argv_clone = argv.clone();
    let started_hr = started;
    let started_up = started;
    let started_perf = started;

    HostModule::new("host:tsl_std_process")
        .func("argv", move || (*argv_clone).clone())
        .func("execPath", || {
            std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .func("cwd", || {
            std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .map_err(|e| HostError::msg(format!("cwd failed: {e}")))
        })
        .func("chdir", |dir: String| {
            std::env::set_current_dir(&dir)
                .map_err(|e| HostError::msg(format!("ENOENT: chdir '{dir}' failed: {e}")))
        })
        .func("envPairs", || {
            let mut out = Vec::new();
            for (k, v) in std::env::vars() {
                out.push(k);
                out.push(v);
            }
            out
        })
        .func("envGet", |key: String| std::env::var(&key).ok())
        .func("envSet", |key: String, val: String| {
            std::env::set_var(&key, &val);
        })
        .func("envDelete", |key: String| {
            std::env::remove_var(&key);
        })
        .func("pid", || std::process::id() as i32)
        .func("platform", || {
            match std::env::consts::OS {
                "windows" => "win32",
                "macos" => "darwin",
                other => other,
            }
            .to_string()
        })
        .func("arch", || {
            match std::env::consts::ARCH {
                "x86_64" => "x64",
                "x86" => "ia32",
                "aarch64" => "arm64",
                other => other,
            }
            .to_string()
        })
        .func("hrtimeNs", move || started_hr.elapsed().as_nanos() as f64)
        .func("uptime", move || started_up.elapsed().as_secs_f64())
        .func("perfNow", move || {
            started_perf.elapsed().as_secs_f64() * 1000.0
        })
        .func("timeOrigin", move || time_origin)
        .func("stdoutWrite", |s: String| {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(s.as_bytes());
            let _ = out.flush();
            true
        })
        .func("stderrWrite", |s: String| {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(s.as_bytes());
            let _ = err.flush();
            true
        })
        .func("spawnSync", run_command)
        .func("execShellSync", run_shell)
        .async_func(
            "spawnAsync",
            |file: String, args: Vec<String>, cwd: String, stdin: Vec<u8>| {
                spawn_blocking(move || run_command(file, args, cwd, stdin))
            },
        )
        .async_func(
            "execShellAsync",
            |command: String, cwd: String, stdin: Vec<u8>| {
                spawn_blocking(move || run_shell(command, cwd, stdin))
            },
        )
}
