//! Standard library `process`, `child_process`, `timers`,
//! `timers/promises`, and `perf_hooks` modules for `ts-lite`, backed
//! by `tokio::process` and `sysinfo`.

use std::{
    collections::HashMap,
    io::Write,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command as TokioCommand},
    sync::Mutex as AsyncMutex,
};
use tsl_native::{ts_module, Extension, HostCx, HostError, HostModule};

fn tokio_handle() -> tokio::runtime::Handle {
    static FALLBACK_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    tokio::runtime::Handle::try_current().unwrap_or_else(|_| {
        FALLBACK_RT
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("failed to initialize process tokio runtime")
            })
            .handle()
            .clone()
    })
}

pub const PROCESS_TS: &str = include_str!("../ts/process.ts");
pub const CHILD_PROCESS_TS: &str = include_str!("../ts/child_process.ts");
pub const TIMERS_TS: &str = include_str!("../ts/timers.ts");
pub const TIMERS_PROMISES_TS: &str = include_str!("../ts/timers_promises.ts");
pub const PERF_HOOKS_TS: &str = include_str!("../ts/perf_hooks.ts");

struct ProcessTiming {
    started: Instant,
    time_origin: f64,
}

impl ProcessTiming {
    fn now() -> Self {
        let time_origin = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        Self {
            started: Instant::now(),
            time_origin,
        }
    }
}

fn process_timing<'a>(cx: &'a mut HostCx<'_>) -> &'a ProcessTiming {
    // SAFETY: this key is only ever used for `ProcessTiming`.
    unsafe { cx.get_or_init_data("tsl_std_process::timing", |_| ProcessTiming::now()) }
}

/// Builds the `tsl-std-process` extension (`process`,
/// `child_process`, `timers`, `timers/promises`,
/// `perf_hooks`).
pub fn extension() -> Extension {
    Extension::new("tsl-std-process")
        .requires_all(["buffer", "events", "stream"])
        .host_module(host_module())
        .ts_modules([
            ("process", PROCESS_TS),
            ("child_process", CHILD_PROCESS_TS),
            ("timers", TIMERS_TS),
            ("timers/promises", TIMERS_PROMISES_TS),
            ("perf_hooks", PERF_HOOKS_TS),
        ])
}

tsl_native::define_extension!(extension());

pub fn host_module() -> HostModule {
    host_process::module()
}

struct SpawnedChild {
    pid: i32,
    stdin: Arc<AsyncMutex<Option<ChildStdin>>>,
    stdout: Arc<AsyncMutex<Option<ChildStdout>>>,
    stderr: Arc<AsyncMutex<Option<ChildStderr>>>,
    child: Arc<AsyncMutex<Option<Child>>>,
}

static NEXT_CHILD_ID: AtomicI32 = AtomicI32::new(1);

/// `process.exitCode`: the code the process ends with when the program
/// finishes normally (process-wide, like the OS process it describes).
static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

/// The value of `process.exitCode` (`0` unless the program set it), for
/// hosts to use as the process exit status when the program finishes.
pub fn exit_code() -> i32 {
    EXIT_CODE.load(std::sync::atomic::Ordering::Relaxed)
}

fn children() -> &'static Mutex<HashMap<i32, SpawnedChild>> {
    static MAP: OnceLock<Mutex<HashMap<i32, SpawnedChild>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn apply_env_pairs_std(cmd: &mut Command, env_pairs: &[String]) {
    if env_pairs.is_empty() {
        return;
    }
    cmd.env_clear();
    let mut i = 0;
    while i + 1 < env_pairs.len() {
        cmd.env(&env_pairs[i], &env_pairs[i + 1]);
        i += 2;
    }
}

fn apply_env_pairs_tokio(cmd: &mut TokioCommand, env_pairs: &[String]) {
    if env_pairs.is_empty() {
        return;
    }
    cmd.env_clear();
    let mut i = 0;
    while i + 1 < env_pairs.len() {
        cmd.env(&env_pairs[i], &env_pairs[i + 1]);
        i += 2;
    }
}

fn run_command_sync(
    file: &str,
    args: &[String],
    cwd: &str,
    stdin_data: &[u8],
    env_pairs: &[String],
) -> std::result::Result<Vec<String>, HostError> {
    let mut cmd = Command::new(file);
    cmd.args(args);
    if !cwd.is_empty() {
        cmd.current_dir(cwd);
    }
    apply_env_pairs_std(&mut cmd, env_pairs);
    if !stdin_data.is_empty() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| HostError::msg(format!("spawn {file} failed: {e}")))?;
    if !stdin_data.is_empty() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(stdin_data);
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

fn shell_command_args(command: &str) -> (&'static str, Vec<String>) {
    #[cfg(windows)]
    {
        (
            "cmd.exe",
            vec![
                "/d".to_string(),
                "/s".to_string(),
                "/c".to_string(),
                command.to_string(),
            ],
        )
    }
    #[cfg(not(windows))]
    {
        ("/bin/sh", vec!["-c".to_string(), command.to_string()])
    }
}

async fn run_command_async(
    file: String,
    args: Vec<String>,
    cwd: String,
    stdin_data: Vec<u8>,
    env_pairs: Vec<String>,
) -> std::result::Result<Vec<String>, HostError> {
    let mut cmd = TokioCommand::new(&file);
    cmd.args(&args);
    if !cwd.is_empty() {
        cmd.current_dir(&cwd);
    }
    apply_env_pairs_tokio(&mut cmd, &env_pairs);
    if !stdin_data.is_empty() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| HostError::msg(format!("spawn {file} failed: {e}")))?;
    if !stdin_data.is_empty() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&stdin_data).await;
        }
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| HostError::msg(format!("wait {file} failed: {e}")))?;
    let status = output.status.code().unwrap_or(-1).to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    Ok(vec![status, stdout, stderr])
}

#[ts_module(name = "native:process")]
mod host_process {
    use super::*;

    #[ts_fn]
    pub fn argv(cx: &mut HostCx<'_>) -> Vec<String> {
        let args = cx.vm_args();
        if args.is_empty() {
            std::env::args().collect()
        } else {
            args
        }
    }

    /// Sets the exit code of a normal finish (`process.exitCode`).
    #[ts_fn]
    pub fn set_exit_code(code: i32) {
        EXIT_CODE.store(code, std::sync::atomic::Ordering::Relaxed);
    }

    /// Ends the program with exit code `code`.
    #[ts_fn]
    pub fn exit(code: i32) -> std::result::Result<(), HostError> {
        Err(HostError::exit(code))
    }

    #[ts_fn]
    pub fn exec_path() -> String {
        std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    #[ts_fn]
    pub fn cwd() -> std::result::Result<String, HostError> {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| HostError::msg(format!("cwd failed: {e}")))
    }

    #[ts_fn]
    pub fn chdir(dir: &str) -> std::result::Result<(), HostError> {
        std::env::set_current_dir(dir)
            .map_err(|e| HostError::msg(format!("ENOENT: chdir '{dir}' failed: {e}")))
    }

    #[ts_fn]
    pub fn env_pairs() -> Vec<String> {
        let mut out = Vec::new();
        for (k, v) in std::env::vars() {
            out.push(k);
            out.push(v);
        }
        out
    }

    #[ts_fn]
    pub fn env_get(key: &str) -> Option<String> {
        std::env::var(key).ok()
    }

    #[ts_fn]
    pub fn env_set(key: &str, val: &str) {
        std::env::set_var(key, val);
    }

    #[ts_fn]
    pub fn env_delete(key: &str) {
        std::env::remove_var(key);
    }

    #[ts_fn]
    pub fn pid() -> i32 {
        std::process::id() as i32
    }

    #[ts_fn]
    pub fn ppid() -> i32 {
        let my_pid = Pid::from_u32(std::process::id());
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[my_pid]),
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.process(my_pid)
            .and_then(|p| p.parent())
            .map(|p| p.as_u32() as i32)
            .unwrap_or(0)
    }

    /// Returns `[rss, virtual_mem]` in bytes using `sysinfo`.
    #[ts_fn]
    pub fn memory_info() -> Vec<f64> {
        let my_pid = Pid::from_u32(std::process::id());
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[my_pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        if let Some(p) = sys.process(my_pid) {
            vec![p.memory() as f64, p.virtual_memory() as f64]
        } else {
            vec![0.0, 0.0]
        }
    }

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
    pub fn hrtime_ns(cx: &mut HostCx<'_>) -> f64 {
        process_timing(cx).started.elapsed().as_nanos() as f64
    }

    #[ts_fn]
    pub fn uptime(cx: &mut HostCx<'_>) -> f64 {
        process_timing(cx).started.elapsed().as_secs_f64()
    }

    #[ts_fn]
    pub fn perf_now(cx: &mut HostCx<'_>) -> f64 {
        process_timing(cx).started.elapsed().as_secs_f64() * 1000.0
    }

    #[ts_fn]
    pub fn time_origin(cx: &mut HostCx<'_>) -> f64 {
        process_timing(cx).time_origin
    }

    #[ts_fn]
    pub fn stdout_write(s: &str) -> bool {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
        true
    }

    #[ts_fn]
    pub fn stderr_write(s: &str) -> bool {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(s.as_bytes());
        let _ = err.flush();
        true
    }

    // ======================== One-shot sync & async child processes
    // ========================

    #[ts_fn]
    pub fn spawn_sync(
        file: &str,
        args: Vec<String>,
        cwd: &str,
        stdin_data: &[u8],
        env_pairs: Vec<String>,
    ) -> std::result::Result<Vec<String>, HostError> {
        run_command_sync(file, &args, cwd, stdin_data, &env_pairs)
    }

    #[ts_fn]
    pub fn exec_shell_sync(
        command: &str,
        cwd: &str,
        stdin_data: &[u8],
        env_pairs: Vec<String>,
    ) -> std::result::Result<Vec<String>, HostError> {
        let (sh, args) = shell_command_args(command);
        run_command_sync(sh, &args, cwd, stdin_data, &env_pairs)
    }

    #[ts_fn]
    pub async fn spawn_async(
        file: String,
        args: Vec<String>,
        cwd: String,
        stdin_data: Vec<u8>,
        env_pairs: Vec<String>,
    ) -> std::result::Result<Vec<String>, HostError> {
        run_command_async(file, args, cwd, stdin_data, env_pairs).await
    }

    #[ts_fn]
    pub async fn exec_shell_async(
        command: String,
        cwd: String,
        stdin_data: Vec<u8>,
        env_pairs: Vec<String>,
    ) -> std::result::Result<Vec<String>, HostError> {
        let (sh, args) = shell_command_args(&command);
        run_command_async(sh.to_string(), args, cwd, stdin_data, env_pairs).await
    }

    // ======================== Streaming async `spawn` (`ChildProcess`)
    // ========================

    #[ts_fn]
    pub fn child_spawn(
        file: &str,
        args: Vec<String>,
        cwd: &str,
        shell: bool,
        env_pairs: Vec<String>,
    ) -> std::result::Result<Vec<i32>, HostError> {
        let handle = tokio_handle();
        let _guard = handle.enter();
        let mut cmd = if shell {
            let full = if args.is_empty() {
                file.to_string()
            } else {
                format!("{file} {}", args.join(" "))
            };
            let (sh, sh_args) = shell_command_args(&full);
            let mut c = TokioCommand::new(sh);
            c.args(sh_args);
            c
        } else {
            let mut c = TokioCommand::new(file);
            c.args(&args);
            c
        };
        if !cwd.is_empty() {
            cmd.current_dir(cwd);
        }
        apply_env_pairs_tokio(&mut cmd, &env_pairs);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| HostError::msg(format!("spawn {file} failed: {e}")))?;
        let pid = child.id().unwrap_or(0) as i32;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let id = NEXT_CHILD_ID.fetch_add(1, Ordering::Relaxed);
        children().lock().unwrap().insert(
            id,
            SpawnedChild {
                pid,
                stdin: Arc::new(AsyncMutex::new(stdin)),
                stdout: Arc::new(AsyncMutex::new(stdout)),
                stderr: Arc::new(AsyncMutex::new(stderr)),
                child: Arc::new(AsyncMutex::new(Some(child))),
            },
        );
        Ok(vec![id, pid])
    }

    #[ts_fn]
    pub async fn child_write_stdin(id: i32, data: Vec<u8>) -> std::result::Result<(), HostError> {
        let stdin_arc = {
            let map = children().lock().unwrap();
            let Some(c) = map.get(&id) else {
                return Ok(());
            };
            c.stdin.clone()
        };
        let mut guard = stdin_arc.lock().await;
        if let Some(stdin) = guard.as_mut() {
            stdin
                .write_all(&data)
                .await
                .map_err(|e| HostError::msg(format!("child stdin write failed: {e}")))?;
            let _ = stdin.flush().await;
        }
        Ok(())
    }

    #[ts_fn]
    pub async fn child_end_stdin(id: i32) {
        let stdin_arc = {
            let map = children().lock().unwrap();
            map.get(&id).map(|c| c.stdin.clone())
        };
        if let Some(arc) = stdin_arc {
            let mut guard = arc.lock().await;
            let _ = guard.take();
        }
    }

    #[ts_fn]
    pub async fn child_read_stdout(id: i32) -> std::result::Result<Vec<u8>, HostError> {
        let stdout_arc = {
            let map = children().lock().unwrap();
            let Some(c) = map.get(&id) else {
                return Ok(Vec::new());
            };
            c.stdout.clone()
        };
        let mut guard = stdout_arc.lock().await;
        let Some(stdout) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        let mut buf = vec![0u8; 8192];
        let n = stdout
            .read(&mut buf)
            .await
            .map_err(|e| HostError::msg(format!("child stdout read failed: {e}")))?;
        buf.truncate(n);
        Ok(buf)
    }

    #[ts_fn]
    pub async fn child_read_stderr(id: i32) -> std::result::Result<Vec<u8>, HostError> {
        let stderr_arc = {
            let map = children().lock().unwrap();
            let Some(c) = map.get(&id) else {
                return Ok(Vec::new());
            };
            c.stderr.clone()
        };
        let mut guard = stderr_arc.lock().await;
        let Some(stderr) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        let mut buf = vec![0u8; 8192];
        let n = stderr
            .read(&mut buf)
            .await
            .map_err(|e| HostError::msg(format!("child stderr read failed: {e}")))?;
        buf.truncate(n);
        Ok(buf)
    }

    #[ts_fn]
    pub async fn child_wait(id: i32) -> std::result::Result<i32, HostError> {
        let child_arc = {
            let map = children().lock().unwrap();
            let Some(c) = map.get(&id) else {
                return Ok(-1);
            };
            c.child.clone()
        };
        let mut guard = child_arc.lock().await;
        let Some(mut child) = guard.take() else {
            return Ok(-1);
        };
        let status = child
            .wait()
            .await
            .map_err(|e| HostError::msg(format!("child wait failed: {e}")))?;
        children().lock().unwrap().remove(&id);
        Ok(status.code().unwrap_or(-1))
    }

    #[ts_fn]
    pub fn child_kill(id: i32) -> bool {
        let child_arc = {
            let map = children().lock().unwrap();
            map.get(&id).map(|c| c.child.clone())
        };
        if let Some(arc) = child_arc {
            if let Ok(mut guard) = arc.try_lock() {
                if let Some(child) = guard.as_mut() {
                    let _ = child.start_kill();
                    return true;
                }
                return false;
            }
            tokio_handle().spawn(async move {
                let mut guard = arc.lock().await;
                if let Some(child) = guard.as_mut() {
                    let _ = child.kill().await;
                }
            });
            return true;
        }
        false
    }

    #[ts_fn]
    pub fn child_pid(id: i32) -> i32 {
        children()
            .lock()
            .unwrap()
            .get(&id)
            .map(|c| c.pid)
            .unwrap_or(0)
    }
}
