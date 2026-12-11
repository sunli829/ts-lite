//! Node.js-compatible `node:fs` and `node:fs/promises` modules for `ts-lite`.

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::UNIX_EPOCH,
};

use ts_lite::{HostError, HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

pub const FS_TS: &str = include_str!("../ts/fs.ts");
pub const FS_PROMISES_TS: &str = include_str!("../ts/fs_promises.ts");

/// Registers `node:fs` and `node:fs/promises` (and bare aliases `fs`,
/// `fs/promises`) on `vm`. Safe to call multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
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

#[derive(Default)]
struct FdTable {
    next_fd: i32,
    files: HashMap<i32, File>,
}

impl FdTable {
    fn new() -> Self {
        Self {
            next_fd: 10,
            files: HashMap::new(),
        }
    }

    fn insert(&mut self, file: File) -> i32 {
        let fd = self.next_fd;
        self.next_fd += 1;
        self.files.insert(fd, file);
        fd
    }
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

/// Encodes `Metadata` as `[size, kind, mode, atimeMs, mtimeMs, ctimeMs,
/// birthtimeMs]` where `kind`: 1 = file, 2 = dir, 3 = symlink, 0 = other.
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

fn do_read_file(path: String) -> std::result::Result<Vec<u8>, HostError> {
    fs::read(&path).map_err(|e| io_err("open", &path, e))
}

fn do_write_file(path: String, data: Vec<u8>) -> std::result::Result<(), HostError> {
    fs::write(&path, &data).map_err(|e| io_err("open", &path, e))
}

fn do_append_file(path: String, data: Vec<u8>) -> std::result::Result<(), HostError> {
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| io_err("open", &path, e))?;
    f.write_all(&data).map_err(|e| io_err("write", &path, e))
}

fn do_stat(path: String, follow: bool) -> std::result::Result<Vec<f64>, HostError> {
    let m = if follow {
        fs::metadata(&path)
    } else {
        fs::symlink_metadata(&path)
    }
    .map_err(|e| io_err(if follow { "stat" } else { "lstat" }, &path, e))?;
    Ok(encode_stat(&m))
}

fn do_mkdir(path: String, recursive: bool) -> std::result::Result<(), HostError> {
    if recursive {
        fs::create_dir_all(&path)
    } else {
        fs::create_dir(&path)
    }
    .map_err(|e| io_err("mkdir", &path, e))
}

fn do_rmdir(path: String, recursive: bool) -> std::result::Result<(), HostError> {
    if recursive {
        fs::remove_dir_all(&path)
    } else {
        fs::remove_dir(&path)
    }
    .map_err(|e| io_err("rmdir", &path, e))
}

fn do_rm(path: String, recursive: bool, force: bool) -> std::result::Result<(), HostError> {
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && force => return Ok(()),
        Err(e) => return Err(io_err("rm", &path, e)),
    };
    let res = if meta.is_dir() {
        if recursive {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_dir(&path)
        }
    } else {
        fs::remove_file(&path)
    };
    match res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && force => Ok(()),
        Err(e) => Err(io_err("rm", &path, e)),
    }
}

fn do_unlink(path: String) -> std::result::Result<(), HostError> {
    fs::remove_file(&path).map_err(|e| io_err("unlink", &path, e))
}

fn do_rename(old_path: String, new_path: String) -> std::result::Result<(), HostError> {
    fs::rename(&old_path, &new_path).map_err(|e| io_err("rename", &old_path, e))
}

fn do_copy_file(src: String, dest: String, excl: bool) -> std::result::Result<(), HostError> {
    if excl && Path::new(&dest).exists() {
        return Err(HostError::msg(format!(
            "EEXIST: file already exists, copyfile '{src}' -> '{dest}'"
        )));
    }
    fs::copy(&src, &dest)
        .map(|_| ())
        .map_err(|e| io_err("copyfile", &src, e))
}

/// Returns flat pairs `[name, kind_str, ...]` for `readdir`.
fn do_readdir(path: String) -> std::result::Result<Vec<String>, HostError> {
    let mut entries: Vec<(String, String)> = Vec::new();
    for entry in fs::read_dir(&path).map_err(|e| io_err("scandir", &path, e))? {
        let entry = entry.map_err(|e| io_err("scandir", &path, e))?;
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

fn do_realpath(path: String) -> std::result::Result<String, HostError> {
    let p = fs::canonicalize(&path).map_err(|e| io_err("realpath", &path, e))?;
    let s = p.to_string_lossy().into_owned();
    // Strip Windows extended-length `\\?\` prefix for Node.js compatibility.
    #[cfg(windows)]
    if let Some(stripped) = s.strip_prefix("\\\\?\\") {
        return Ok(stripped.to_string());
    }
    Ok(s)
}

fn do_mkdtemp(prefix: String) -> std::result::Result<String, HostError> {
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

fn do_access(path: String, mode: i32) -> std::result::Result<(), HostError> {
    let meta = fs::metadata(&path).map_err(|e| io_err("access", &path, e))?;
    // W_OK = 2
    if (mode & 2) != 0 && meta.permissions().readonly() {
        return Err(HostError::msg(format!(
            "EACCES: permission denied, access '{path}'"
        )));
    }
    Ok(())
}

fn do_truncate(path: String, len: f64) -> std::result::Result<(), HostError> {
    let f = OpenOptions::new()
        .write(true)
        .open(&path)
        .map_err(|e| io_err("open", &path, e))?;
    f.set_len(len.max(0.0) as u64)
        .map_err(|e| io_err("ftruncate", &path, e))
}

fn do_readlink(path: String) -> std::result::Result<String, HostError> {
    fs::read_link(&path)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| io_err("readlink", &path, e))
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

pub fn host_module() -> HostModule {
    let fds = Arc::new(Mutex::new(FdTable::new()));
    let fds_open = fds.clone();
    let fds_read = fds.clone();
    let fds_write = fds.clone();
    let fds_fstat = fds.clone();
    let fds_close = fds;

    HostModule::new("host:tsl_std_fs")
        // Sync operations
        .func("readFileSync", do_read_file)
        .func("writeFileSync", do_write_file)
        .func("appendFileSync", do_append_file)
        .func("existsSync", |path: String| Path::new(&path).exists())
        .func("statSync", do_stat)
        .func("mkdirSync", do_mkdir)
        .func("rmdirSync", do_rmdir)
        .func("rmSync", do_rm)
        .func("unlinkSync", do_unlink)
        .func("renameSync", do_rename)
        .func("copyFileSync", do_copy_file)
        .func("readdirSync", do_readdir)
        .func("realpathSync", do_realpath)
        .func("mkdtempSync", do_mkdtemp)
        .func("accessSync", do_access)
        .func("truncateSync", do_truncate)
        .func("readlinkSync", do_readlink)
        // Low-level file descriptor ops
        .func("openSync", move |path: String, flags: String| {
            let file = open_with_flags(&path, &flags)?;
            Ok::<i32, HostError>(fds_open.lock().unwrap().insert(file))
        })
        .func(
            "readSync",
            move |fd: i32, length: i32, position: f64| -> std::result::Result<Vec<u8>, HostError> {
                let mut table = fds_read.lock().unwrap();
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
            },
        )
        .func(
            "writeSync",
            move |fd: i32, data: Vec<u8>, position: f64| -> std::result::Result<i32, HostError> {
                let mut table = fds_write.lock().unwrap();
                let file = table
                    .files
                    .get_mut(&fd)
                    .ok_or_else(|| HostError::msg("EBADF: bad file descriptor, write"))?;
                if position >= 0.0 {
                    file.seek(SeekFrom::Start(position as u64))
                        .map_err(|e| HostError::msg(format!("EIO: {e}, write")))?;
                }
                let n = file
                    .write(&data)
                    .map_err(|e| HostError::msg(format!("EIO: {e}, write")))?;
                Ok(n as i32)
            },
        )
        .func(
            "fstatSync",
            move |fd: i32| -> std::result::Result<Vec<f64>, HostError> {
                let table = fds_fstat.lock().unwrap();
                let file = table
                    .files
                    .get(&fd)
                    .ok_or_else(|| HostError::msg("EBADF: bad file descriptor, fstat"))?;
                let meta = file
                    .metadata()
                    .map_err(|e| HostError::msg(format!("EIO: {e}, fstat")))?;
                Ok(encode_stat(&meta))
            },
        )
        .func(
            "closeSync",
            move |fd: i32| -> std::result::Result<(), HostError> {
                fds_close
                    .lock()
                    .unwrap()
                    .files
                    .remove(&fd)
                    .ok_or_else(|| HostError::msg("EBADF: bad file descriptor, close"))?;
                Ok(())
            },
        )
        // Async Promise operations
        .async_func("readFileAsync", |path: String| {
            spawn_blocking(move || do_read_file(path))
        })
        .async_func("writeFileAsync", |path: String, data: Vec<u8>| {
            spawn_blocking(move || do_write_file(path, data))
        })
        .async_func("appendFileAsync", |path: String, data: Vec<u8>| {
            spawn_blocking(move || do_append_file(path, data))
        })
        .async_func("statAsync", |path: String, follow: bool| {
            spawn_blocking(move || do_stat(path, follow))
        })
        .async_func("mkdirAsync", |path: String, recursive: bool| {
            spawn_blocking(move || do_mkdir(path, recursive))
        })
        .async_func("rmdirAsync", |path: String, recursive: bool| {
            spawn_blocking(move || do_rmdir(path, recursive))
        })
        .async_func("rmAsync", |path: String, recursive: bool, force: bool| {
            spawn_blocking(move || do_rm(path, recursive, force))
        })
        .async_func("unlinkAsync", |path: String| {
            spawn_blocking(move || do_unlink(path))
        })
        .async_func("renameAsync", |old_path: String, new_path: String| {
            spawn_blocking(move || do_rename(old_path, new_path))
        })
        .async_func("copyFileAsync", |src: String, dest: String, excl: bool| {
            spawn_blocking(move || do_copy_file(src, dest, excl))
        })
        .async_func("readdirAsync", |path: String| {
            spawn_blocking(move || do_readdir(path))
        })
        .async_func("realpathAsync", |path: String| {
            spawn_blocking(move || do_realpath(path))
        })
        .async_func("mkdtempAsync", |prefix: String| {
            spawn_blocking(move || do_mkdtemp(prefix))
        })
        .async_func("accessAsync", |path: String, mode: i32| {
            spawn_blocking(move || do_access(path, mode))
        })
        .async_func("truncateAsync", |path: String, len: f64| {
            spawn_blocking(move || do_truncate(path, len))
        })
        .async_func("readlinkAsync", |path: String| {
            spawn_blocking(move || do_readlink(path))
        })
}
