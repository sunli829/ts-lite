//! Node.js-compatible `node:fs` and `node:fs/promises` modules for `ts-lite`,
//! backed by `tokio::fs`, `notify`, and `filetime`.

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::UNIX_EPOCH,
};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::{mpsc, Mutex as AsyncMutex, Notify};
use ts_lite::{ts_module, HostError, HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

pub const FS_TS: &str = include_str!("../ts/fs.ts");
pub const FS_PROMISES_TS: &str = include_str!("../ts/fs_promises.ts");

/// Registers `node:fs` and `node:fs/promises` (and bare aliases `fs`,
/// `fs/promises`) on `vm`. Safe to call multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    tsl_std_stream::register(vm)?;
    if !vm.has_module("host:tsl_std_fs") {
        vm.register_module(host_module())?;
    }
    for (name, src) in [("node:fs", FS_TS), ("node:fs/promises", FS_PROMISES_TS)] {
        if !vm.has_ts_module(name) {
            vm.register_ts_module(name, src)?;
        }
    }
    Ok(())
}

pub fn host_module() -> HostModule {
    host_fs::module()
}

struct FdTable {
    next_fd: i32,
    files: HashMap<i32, File>,
}

fn fd_table() -> &'static Mutex<FdTable> {
    static TABLE: OnceLock<Mutex<FdTable>> = OnceLock::new();
    TABLE.get_or_init(|| {
        Mutex::new(FdTable {
            next_fd: 10,
            files: HashMap::new(),
        })
    })
}

struct WatchEntry {
    _watcher: RecommendedWatcher,
    rx: Arc<AsyncMutex<mpsc::UnboundedReceiver<(String, String)>>>,
    close_notify: Arc<Notify>,
}

static NEXT_WATCH_ID: AtomicI32 = AtomicI32::new(1);

fn watchers() -> &'static Mutex<HashMap<i32, WatchEntry>> {
    static MAP: OnceLock<Mutex<HashMap<i32, WatchEntry>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn io_err(op: &str, path: &str, e: std::io::Error) -> HostError {
    let code = match e.kind() {
        std::io::ErrorKind::NotFound => "ENOENT",
        std::io::ErrorKind::AlreadyExists => "EEXIST",
        std::io::ErrorKind::PermissionDenied => "EACCES",
        std::io::ErrorKind::IsADirectory => "EISDIR",
        std::io::ErrorKind::NotADirectory => "ENOTDIR",
        std::io::ErrorKind::DirectoryNotEmpty => "ENOTEMPTY",
        std::io::ErrorKind::InvalidInput => "EINVAL",
        _ => "EIO",
    };
    HostError::msg(format!("{code}: {e}, {op} '{path}'"))
}

fn time_ms(t: std::io::Result<std::time::SystemTime>) -> f64 {
    t.ok()
        .and_then(|st| st.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn encode_stat(m: &fs::Metadata) -> Vec<f64> {
    let ft = m.file_type();
    let kind = if ft.is_symlink() {
        3.0
    } else if ft.is_dir() {
        2.0
    } else if ft.is_file() {
        1.0
    } else {
        0.0
    };
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode() as f64
    };
    #[cfg(not(unix))]
    let mode = if ft.is_dir() {
        0o040777 as f64
    } else if m.permissions().readonly() {
        0o100444 as f64
    } else {
        0o100666 as f64
    };
    let mtime = time_ms(m.modified());
    let atime = time_ms(m.accessed());
    let btime = time_ms(m.created());
    vec![m.len() as f64, kind, mode, atime, mtime, mtime, btime]
}

fn open_with_flags(path: &str, flags: &str) -> std::result::Result<File, HostError> {
    let mut opts = OpenOptions::new();
    match flags {
        "r" | "rs" | "sr" => {
            opts.read(true);
        }
        "r+" | "rs+" | "sr+" => {
            opts.read(true).write(true);
        }
        "w" => {
            opts.write(true).create(true).truncate(true);
        }
        "wx" | "xw" => {
            opts.write(true).create_new(true);
        }
        "w+" => {
            opts.read(true).write(true).create(true).truncate(true);
        }
        "wx+" | "xw+" => {
            opts.read(true).write(true).create_new(true);
        }
        "a" => {
            opts.append(true).create(true);
        }
        "ax" | "xa" => {
            opts.append(true).create_new(true);
        }
        "a+" => {
            opts.read(true).append(true).create(true);
        }
        "ax+" | "xa+" => {
            opts.read(true).append(true).create_new(true);
        }
        _ => return Err(HostError::type_error(format!("Invalid flag: {flags}"))),
    }
    opts.open(path).map_err(|e| io_err("open", path, e))
}

fn do_cp_recursive(
    src: &Path,
    dest: &Path,
    recursive: bool,
    force: bool,
) -> std::result::Result<(), HostError> {
    let meta = fs::symlink_metadata(src).map_err(|e| io_err("cp", &src.to_string_lossy(), e))?;
    if meta.is_dir() {
        if !recursive {
            return Err(HostError::msg(format!(
                "ERR_FS_EISDIR: cannot copy directory '{}' without recursive: true",
                src.display()
            )));
        }
        fs::create_dir_all(dest).map_err(|e| io_err("mkdir", &dest.to_string_lossy(), e))?;
        for entry in fs::read_dir(src).map_err(|e| io_err("scandir", &src.to_string_lossy(), e))? {
            let entry = entry.map_err(|e| io_err("scandir", &src.to_string_lossy(), e))?;
            do_cp_recursive(&entry.path(), &dest.join(entry.file_name()), true, force)?;
        }
        Ok(())
    } else {
        if !force && dest.exists() {
            return Err(HostError::msg(format!(
                "EEXIST: file already exists, cp '{}'",
                dest.display()
            )));
        }
        fs::copy(src, dest)
            .map(|_| ())
            .map_err(|e| io_err("cp", &src.to_string_lossy(), e))
    }
}

fn do_symlink(target: &str, path: &str, kind: &str) -> std::result::Result<(), HostError> {
    #[cfg(windows)]
    {
        let is_dir =
            kind == "dir" || kind == "junction" || (kind.is_empty() && Path::new(target).is_dir());
        let res = if is_dir {
            std::os::windows::fs::symlink_dir(target, path)
        } else {
            std::os::windows::fs::symlink_file(target, path)
        };
        res.map_err(|e| io_err("symlink", path, e))
    }
    #[cfg(not(windows))]
    {
        let _ = kind;
        std::os::unix::fs::symlink(target, path).map_err(|e| io_err("symlink", path, e))
    }
}

fn do_chmod(path: &str, mode: i32) -> std::result::Result<(), HostError> {
    let mut perms = fs::metadata(path)
        .map_err(|e| io_err("chmod", path, e))?
        .permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(mode as u32);
    }
    #[cfg(not(unix))]
    {
        perms.set_readonly((mode & 0o200) == 0);
    }
    fs::set_permissions(path, perms).map_err(|e| io_err("chmod", path, e))
}

fn do_utimes(path: &str, atime_sec: f64, mtime_sec: f64) -> std::result::Result<(), HostError> {
    let to_st = |sec: f64| -> std::time::SystemTime {
        if sec >= 0.0 {
            UNIX_EPOCH + std::time::Duration::from_secs_f64(sec)
        } else {
            UNIX_EPOCH
                .checked_sub(std::time::Duration::from_secs_f64(-sec))
                .unwrap_or(UNIX_EPOCH)
        }
    };
    let f = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| io_err("utimes", path, e))?;
    let times = fs::FileTimes::new()
        .set_accessed(to_st(atime_sec))
        .set_modified(to_st(mtime_sec));
    f.set_times(times).map_err(|e| io_err("utimes", path, e))
}

fn do_mkdtemp(prefix: &str) -> std::result::Result<String, HostError> {
    let mut seed = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    for _ in 0..100 {
        let mut suffix = String::with_capacity(6);
        for _ in 0..6 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            suffix.push(CHARS[((seed >> 33) as usize) % CHARS.len()] as char);
        }
        let candidate = format!("{prefix}{suffix}");
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_err("mkdtemp", &candidate, e)),
        }
    }
    Err(HostError::msg(format!(
        "EEXIST: could not create temp dir for '{prefix}'"
    )))
}

fn strip_win_prefix(p: std::path::PathBuf) -> String {
    let s = p.to_string_lossy().into_owned();
    #[cfg(windows)]
    if let Some(stripped) = s.strip_prefix("\\\\?\\") {
        return stripped.to_string();
    }
    s
}

#[ts_module(name = "host:tsl_std_fs")]
mod host_fs {
    use super::*;

    // ======================== Sync operations ========================

    #[ts_fn]
    pub fn read_file_sync(path: &str) -> std::result::Result<Vec<u8>, HostError> {
        fs::read(path).map_err(|e| io_err("open", path, e))
    }

    #[ts_fn]
    pub fn write_file_sync(path: &str, data: &[u8]) -> std::result::Result<(), HostError> {
        fs::write(path, data).map_err(|e| io_err("open", path, e))
    }

    #[ts_fn]
    pub fn append_file_sync(path: &str, data: &[u8]) -> std::result::Result<(), HostError> {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| io_err("open", path, e))?;
        f.write_all(data).map_err(|e| io_err("write", path, e))
    }

    #[ts_fn]
    pub fn exists_sync(path: &str) -> bool {
        Path::new(path).exists()
    }

    #[ts_fn]
    pub fn stat_sync(path: &str, follow: bool) -> std::result::Result<Vec<f64>, HostError> {
        let m = if follow {
            fs::metadata(path)
        } else {
            fs::symlink_metadata(path)
        }
        .map_err(|e| io_err(if follow { "stat" } else { "lstat" }, path, e))?;
        Ok(encode_stat(&m))
    }

    #[ts_fn]
    pub fn mkdir_sync(path: &str, recursive: bool) -> std::result::Result<(), HostError> {
        if recursive {
            fs::create_dir_all(path)
        } else {
            fs::create_dir(path)
        }
        .map_err(|e| io_err("mkdir", path, e))
    }

    #[ts_fn]
    pub fn rmdir_sync(path: &str, recursive: bool) -> std::result::Result<(), HostError> {
        if recursive {
            fs::remove_dir_all(path)
        } else {
            fs::remove_dir(path)
        }
        .map_err(|e| io_err("rmdir", path, e))
    }

    #[ts_fn]
    pub fn rm_sync(path: &str, recursive: bool, force: bool) -> std::result::Result<(), HostError> {
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && force => return Ok(()),
            Err(e) => return Err(io_err("rm", path, e)),
        };
        let res = if meta.is_dir() {
            if recursive {
                fs::remove_dir_all(path)
            } else {
                fs::remove_dir(path)
            }
        } else {
            fs::remove_file(path)
        };
        match res {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && force => Ok(()),
            Err(e) => Err(io_err("rm", path, e)),
        }
    }

    #[ts_fn]
    pub fn unlink_sync(path: &str) -> std::result::Result<(), HostError> {
        fs::remove_file(path).map_err(|e| io_err("unlink", path, e))
    }

    #[ts_fn]
    pub fn rename_sync(old_path: &str, new_path: &str) -> std::result::Result<(), HostError> {
        fs::rename(old_path, new_path).map_err(|e| io_err("rename", old_path, e))
    }

    #[ts_fn]
    pub fn copy_file_sync(src: &str, dest: &str, excl: bool) -> std::result::Result<(), HostError> {
        if excl && Path::new(dest).exists() {
            return Err(HostError::msg(format!(
                "EEXIST: file already exists, copyfile '{src}' -> '{dest}'"
            )));
        }
        fs::copy(src, dest)
            .map(|_| ())
            .map_err(|e| io_err("copyfile", src, e))
    }

    #[ts_fn]
    pub fn cp_sync(
        src: &str,
        dest: &str,
        recursive: bool,
        force: bool,
    ) -> std::result::Result<(), HostError> {
        do_cp_recursive(Path::new(src), Path::new(dest), recursive, force)
    }

    #[ts_fn]
    pub fn readdir_sync(path: &str) -> std::result::Result<Vec<String>, HostError> {
        let mut entries: Vec<(String, String)> = Vec::new();
        for entry in fs::read_dir(path).map_err(|e| io_err("scandir", path, e))? {
            let entry = entry.map_err(|e| io_err("scandir", path, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = match entry.file_type() {
                Ok(ft) if ft.is_symlink() => "3",
                Ok(ft) if ft.is_dir() => "2",
                Ok(ft) if ft.is_file() => "1",
                _ => "0",
            };
            entries.push((name, kind.to_string()));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut flat = Vec::with_capacity(entries.len() * 2);
        for (n, k) in entries {
            flat.push(n);
            flat.push(k);
        }
        Ok(flat)
    }

    #[ts_fn]
    pub fn realpath_sync(path: &str) -> std::result::Result<String, HostError> {
        let p = fs::canonicalize(path).map_err(|e| io_err("realpath", path, e))?;
        Ok(strip_win_prefix(p))
    }

    #[ts_fn]
    pub fn mkdtemp_sync(prefix: &str) -> std::result::Result<String, HostError> {
        do_mkdtemp(prefix)
    }

    #[ts_fn]
    pub fn access_sync(path: &str, mode: i32) -> std::result::Result<(), HostError> {
        let meta = fs::metadata(path).map_err(|e| io_err("access", path, e))?;
        if (mode & 2) != 0 && meta.permissions().readonly() {
            return Err(HostError::msg(format!(
                "EACCES: permission denied, access '{path}'"
            )));
        }
        Ok(())
    }

    #[ts_fn]
    pub fn truncate_sync(path: &str, len: f64) -> std::result::Result<(), HostError> {
        let f = OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|e| io_err("open", path, e))?;
        f.set_len(len.max(0.0) as u64)
            .map_err(|e| io_err("ftruncate", path, e))
    }

    #[ts_fn]
    pub fn readlink_sync(path: &str) -> std::result::Result<String, HostError> {
        fs::read_link(path)
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| io_err("readlink", path, e))
    }

    #[ts_fn]
    pub fn symlink_sync(
        target: &str,
        path: &str,
        kind: &str,
    ) -> std::result::Result<(), HostError> {
        do_symlink(target, path, kind)
    }

    #[ts_fn]
    pub fn link_sync(existing: &str, new_path: &str) -> std::result::Result<(), HostError> {
        fs::hard_link(existing, new_path).map_err(|e| io_err("link", existing, e))
    }

    #[ts_fn]
    pub fn chmod_sync(path: &str, mode: i32) -> std::result::Result<(), HostError> {
        do_chmod(path, mode)
    }

    #[ts_fn]
    pub fn utimes_sync(
        path: &str,
        atime_sec: f64,
        mtime_sec: f64,
    ) -> std::result::Result<(), HostError> {
        do_utimes(path, atime_sec, mtime_sec)
    }

    // ======================== File Descriptor ops ========================

    #[ts_fn]
    pub fn open_sync(path: &str, flags: &str) -> std::result::Result<i32, HostError> {
        let file = open_with_flags(path, flags)?;
        let mut t = fd_table().lock().unwrap();
        let fd = t.next_fd;
        t.next_fd += 1;
        t.files.insert(fd, file);
        Ok(fd)
    }

    #[ts_fn]
    pub fn read_sync(
        fd: i32,
        length: i32,
        position: f64,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let mut table = fd_table().lock().unwrap();
        let file = table
            .files
            .get_mut(&fd)
            .ok_or_else(|| HostError::msg("EBADF: bad file descriptor, read"))?;
        if position >= 0.0 {
            file.seek(SeekFrom::Start(position as u64))
                .map_err(|e| HostError::msg(format!("EIO: {e}, read")))?;
        }
        let mut buf = vec![0u8; length.max(0) as usize];
        let n = file
            .read(&mut buf)
            .map_err(|e| HostError::msg(format!("EIO: {e}, read")))?;
        buf.truncate(n);
        Ok(buf)
    }

    #[ts_fn]
    pub fn write_sync(fd: i32, data: &[u8], position: f64) -> std::result::Result<i32, HostError> {
        let mut table = fd_table().lock().unwrap();
        let file = table
            .files
            .get_mut(&fd)
            .ok_or_else(|| HostError::msg("EBADF: bad file descriptor, write"))?;
        if position >= 0.0 {
            file.seek(SeekFrom::Start(position as u64))
                .map_err(|e| HostError::msg(format!("EIO: {e}, write")))?;
        }
        let n = file
            .write(data)
            .map_err(|e| HostError::msg(format!("EIO: {e}, write")))?;
        Ok(n as i32)
    }

    #[ts_fn]
    pub fn fstat_sync(fd: i32) -> std::result::Result<Vec<f64>, HostError> {
        let table = fd_table().lock().unwrap();
        let file = table
            .files
            .get(&fd)
            .ok_or_else(|| HostError::msg("EBADF: bad file descriptor, fstat"))?;
        let meta = file
            .metadata()
            .map_err(|e| HostError::msg(format!("EIO: {e}, fstat")))?;
        Ok(encode_stat(&meta))
    }

    #[ts_fn]
    pub fn close_sync(fd: i32) -> std::result::Result<(), HostError> {
        fd_table()
            .lock()
            .unwrap()
            .files
            .remove(&fd)
            .ok_or_else(|| HostError::msg("EBADF: bad file descriptor, close"))?;
        Ok(())
    }

    // ======================== Async Tokio::fs operations
    // ========================

    #[ts_fn]
    pub async fn read_file_async(path: String) -> std::result::Result<Vec<u8>, HostError> {
        tokio::fs::read(&path)
            .await
            .map_err(|e| io_err("open", &path, e))
    }

    #[ts_fn]
    pub async fn write_file_async(
        path: String,
        data: Vec<u8>,
    ) -> std::result::Result<(), HostError> {
        tokio::fs::write(&path, &data)
            .await
            .map_err(|e| io_err("open", &path, e))
    }

    #[ts_fn]
    pub async fn append_file_async(
        path: String,
        data: Vec<u8>,
    ) -> std::result::Result<(), HostError> {
        use tokio::io::AsyncWriteExt;
        let mut f = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .await
            .map_err(|e| io_err("open", &path, e))?;
        f.write_all(&data)
            .await
            .map_err(|e| io_err("write", &path, e))
    }

    #[ts_fn]
    pub async fn stat_async(
        path: String,
        follow: bool,
    ) -> std::result::Result<Vec<f64>, HostError> {
        let m = if follow {
            tokio::fs::metadata(&path).await
        } else {
            tokio::fs::symlink_metadata(&path).await
        }
        .map_err(|e| io_err(if follow { "stat" } else { "lstat" }, &path, e))?;
        Ok(encode_stat(&m))
    }

    #[ts_fn]
    pub async fn mkdir_async(path: String, recursive: bool) -> std::result::Result<(), HostError> {
        if recursive {
            tokio::fs::create_dir_all(&path).await
        } else {
            tokio::fs::create_dir(&path).await
        }
        .map_err(|e| io_err("mkdir", &path, e))
    }

    #[ts_fn]
    pub async fn rmdir_async(path: String, recursive: bool) -> std::result::Result<(), HostError> {
        if recursive {
            tokio::fs::remove_dir_all(&path).await
        } else {
            tokio::fs::remove_dir(&path).await
        }
        .map_err(|e| io_err("rmdir", &path, e))
    }

    #[ts_fn]
    pub async fn rm_async(
        path: String,
        recursive: bool,
        force: bool,
    ) -> std::result::Result<(), HostError> {
        let meta = match tokio::fs::symlink_metadata(&path).await {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && force => return Ok(()),
            Err(e) => return Err(io_err("rm", &path, e)),
        };
        let res = if meta.is_dir() {
            if recursive {
                tokio::fs::remove_dir_all(&path).await
            } else {
                tokio::fs::remove_dir(&path).await
            }
        } else {
            tokio::fs::remove_file(&path).await
        };
        match res {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && force => Ok(()),
            Err(e) => Err(io_err("rm", &path, e)),
        }
    }

    #[ts_fn]
    pub async fn unlink_async(path: String) -> std::result::Result<(), HostError> {
        tokio::fs::remove_file(&path)
            .await
            .map_err(|e| io_err("unlink", &path, e))
    }

    #[ts_fn]
    pub async fn rename_async(
        old_path: String,
        new_path: String,
    ) -> std::result::Result<(), HostError> {
        tokio::fs::rename(&old_path, &new_path)
            .await
            .map_err(|e| io_err("rename", &old_path, e))
    }

    #[ts_fn]
    pub async fn copy_file_async(
        src: String,
        dest: String,
        excl: bool,
    ) -> std::result::Result<(), HostError> {
        if excl && tokio::fs::try_exists(&dest).await.unwrap_or(false) {
            return Err(HostError::msg(format!(
                "EEXIST: file already exists, copyfile '{src}' -> '{dest}'"
            )));
        }
        tokio::fs::copy(&src, &dest)
            .await
            .map(|_| ())
            .map_err(|e| io_err("copyfile", &src, e))
    }

    #[ts_fn]
    pub async fn cp_async(
        src: String,
        dest: String,
        recursive: bool,
        force: bool,
    ) -> std::result::Result<(), HostError> {
        spawn_blocking(move || do_cp_recursive(Path::new(&src), Path::new(&dest), recursive, force))
            .await
    }

    #[ts_fn]
    pub async fn readdir_async(path: String) -> std::result::Result<Vec<String>, HostError> {
        let mut rd = tokio::fs::read_dir(&path)
            .await
            .map_err(|e| io_err("scandir", &path, e))?;
        let mut entries: Vec<(String, String)> = Vec::new();
        while let Some(entry) = rd
            .next_entry()
            .await
            .map_err(|e| io_err("scandir", &path, e))?
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = match entry.file_type().await {
                Ok(ft) if ft.is_symlink() => "3",
                Ok(ft) if ft.is_dir() => "2",
                Ok(ft) if ft.is_file() => "1",
                _ => "0",
            };
            entries.push((name, kind.to_string()));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut flat = Vec::with_capacity(entries.len() * 2);
        for (n, k) in entries {
            flat.push(n);
            flat.push(k);
        }
        Ok(flat)
    }

    #[ts_fn]
    pub async fn realpath_async(path: String) -> std::result::Result<String, HostError> {
        let p = tokio::fs::canonicalize(&path)
            .await
            .map_err(|e| io_err("realpath", &path, e))?;
        Ok(strip_win_prefix(p))
    }

    #[ts_fn]
    pub async fn mkdtemp_async(prefix: String) -> std::result::Result<String, HostError> {
        spawn_blocking(move || do_mkdtemp(&prefix)).await
    }

    #[ts_fn]
    pub async fn access_async(path: String, mode: i32) -> std::result::Result<(), HostError> {
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| io_err("access", &path, e))?;
        if (mode & 2) != 0 && meta.permissions().readonly() {
            return Err(HostError::msg(format!(
                "EACCES: permission denied, access '{path}'"
            )));
        }
        Ok(())
    }

    #[ts_fn]
    pub async fn truncate_async(path: String, len: f64) -> std::result::Result<(), HostError> {
        let f = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .await
            .map_err(|e| io_err("open", &path, e))?;
        f.set_len(len.max(0.0) as u64)
            .await
            .map_err(|e| io_err("ftruncate", &path, e))
    }

    #[ts_fn]
    pub async fn readlink_async(path: String) -> std::result::Result<String, HostError> {
        tokio::fs::read_link(&path)
            .await
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| io_err("readlink", &path, e))
    }

    #[ts_fn]
    pub async fn symlink_async(
        target: String,
        path: String,
        kind: String,
    ) -> std::result::Result<(), HostError> {
        spawn_blocking(move || do_symlink(&target, &path, &kind)).await
    }

    #[ts_fn]
    pub async fn link_async(
        existing: String,
        new_path: String,
    ) -> std::result::Result<(), HostError> {
        tokio::fs::hard_link(&existing, &new_path)
            .await
            .map_err(|e| io_err("link", &existing, e))
    }

    #[ts_fn]
    pub async fn chmod_async(path: String, mode: i32) -> std::result::Result<(), HostError> {
        spawn_blocking(move || do_chmod(&path, mode)).await
    }

    #[ts_fn]
    pub async fn utimes_async(
        path: String,
        atime_sec: f64,
        mtime_sec: f64,
    ) -> std::result::Result<(), HostError> {
        spawn_blocking(move || do_utimes(&path, atime_sec, mtime_sec)).await
    }

    // Async fd ops for FileHandle & ReadStream / WriteStream
    #[ts_fn]
    pub async fn open_async(path: String, flags: String) -> std::result::Result<i32, HostError> {
        spawn_blocking(move || open_sync(&path, &flags)).await
    }

    #[ts_fn]
    pub async fn read_async(
        fd: i32,
        length: i32,
        position: f64,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || read_sync(fd, length, position)).await
    }

    #[ts_fn]
    pub async fn write_async(
        fd: i32,
        data: Vec<u8>,
        position: f64,
    ) -> std::result::Result<i32, HostError> {
        spawn_blocking(move || write_sync(fd, &data, position)).await
    }

    #[ts_fn]
    pub async fn fstat_async(fd: i32) -> std::result::Result<Vec<f64>, HostError> {
        spawn_blocking(move || fstat_sync(fd)).await
    }

    #[ts_fn]
    pub async fn close_async(fd: i32) -> std::result::Result<(), HostError> {
        spawn_blocking(move || close_sync(fd)).await
    }

    // ======================== OS File Watcher (`notify`)
    // ========================

    #[ts_fn]
    pub fn watch_start(path: &str, recursive: bool) -> std::result::Result<i32, HostError> {
        let (tx, rx) = mpsc::unbounded_channel::<(String, String)>();
        let watch_root = Path::new(path).to_path_buf();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                let kind = match event.kind {
                    EventKind::Create(_) | EventKind::Remove(_) => "rename",
                    EventKind::Modify(_) => "change",
                    _ => return,
                };
                for p in event.paths {
                    let rel = p
                        .strip_prefix(&watch_root)
                        .ok()
                        .and_then(|r| {
                            if r.as_os_str().is_empty() {
                                p.file_name().map(Path::new)
                            } else {
                                Some(r)
                            }
                        })
                        .unwrap_or(&p);
                    let _ = tx.send((kind.to_string(), rel.to_string_lossy().into_owned()));
                }
            }
        })
        .map_err(|e| HostError::msg(format!("watch init failed: {e}")))?;
        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        watcher
            .watch(Path::new(path), mode)
            .map_err(|e| HostError::msg(format!("watch '{path}' failed: {e}")))?;
        let id = NEXT_WATCH_ID.fetch_add(1, Ordering::Relaxed);
        watchers().lock().unwrap().insert(
            id,
            WatchEntry {
                _watcher: watcher,
                rx: Arc::new(AsyncMutex::new(rx)),
                close_notify: Arc::new(Notify::new()),
            },
        );
        Ok(id)
    }

    /// Awaits the next `[eventType, filename]` pair, or returns an empty array
    /// when closed.
    #[ts_fn]
    pub async fn watch_next(id: i32) -> Vec<String> {
        let (rx, notify) = {
            let map = watchers().lock().unwrap();
            let Some(e) = map.get(&id) else {
                return Vec::new();
            };
            (e.rx.clone(), e.close_notify.clone())
        };
        let mut guard = rx.lock().await;
        tokio::select! {
            _ = notify.notified() => Vec::new(),
            ev = guard.recv() => match ev {
                Some((kind, file)) => vec![kind, file],
                None => Vec::new(),
            }
        }
    }

    #[ts_fn]
    pub fn watch_close(id: i32) {
        if let Some(entry) = watchers().lock().unwrap().remove(&id) {
            entry.close_notify.notify_waiters();
        }
    }
}
