/**
 * Promise-based asynchronous filesystem APIs (`fs/promises`).
 *
 * Re-exports the async filesystem operations from `fs` alongside
 * `constants`, `Stats`, `Dirent`, and `FileHandle`.
 *
 * @module
 * @example
 * ```ts
 * import * as fs from "fs/promises";
 *
 * await fs.writeFile("hello.txt", "world");
 * const text = await fs.readFile("hello.txt", "utf8");
 * ```
 */

import { Buffer } from "buffer";
import {
  constants,
  Stats,
  Dirent,
  FileHandle,
  EncodingOptions,
  MkdirOptions,
  RmOptions,
  CpOptions,
  ReaddirOptions,
  promises,
  _readFileAsync,
  _writeFileAsync,
  _appendFileAsync,
  _statAsync,
  _lstatAsync,
  _mkdirAsync,
  _rmdirAsync,
  _rmAsync,
  _unlinkAsync,
  _renameAsync,
  _copyFileAsync,
  _cpAsync,
  _readdirAsync,
  _realpathAsync,
  _mkdtempAsync,
  _accessAsync,
  _truncateAsync,
  _readlinkAsync,
  _symlinkAsync,
  _linkAsync,
  _chmodAsync,
  _utimesAsync,
  _openAsync,
} from "fs";

export { constants, Stats, Dirent, FileHandle };

/**
 * Asynchronously reads the entire contents of a file.
 *
 * When `options` is omitted or has no `encoding`, resolves to a raw `Buffer`. When an
 * encoding string (such as `"utf8"`, `"hex"`, or `"base64"`) or `{ encoding }` object is
 * provided, resolves to the decoded `string`.
 *
 * @param path - Path to the file to read.
 * @param options - Optional character encoding string or {@link EncodingOptions} object.
 * @returns A promise resolving to a `string` if an encoding is specified, or a `Buffer` otherwise.
 * @throws {Error} Rejects if the file does not exist, is a directory, or cannot be read.
 * @example
 * ```ts
 * import { readFile } from "fs/promises";
 *
 * const text = await readFile("config.json", "utf8");
 * const raw = await readFile("image.png");
 * ```
 */
export function readFile(path: string, options?: { encoding?: null } | null): Promise<Buffer>;
export function readFile(path: string, options: string | { encoding: string }): Promise<string>;
export function readFile(
  path: string,
  options?: string | EncodingOptions | null
): Promise<string> | Promise<Buffer>;
export function readFile(
  path: string,
  options?: string | EncodingOptions | null
): Promise<string> | Promise<Buffer> {
  return _readFileAsync(path, options);
}
/**
 * Asynchronously writes data to a file, creating it if it does not exist or replacing it if it does.
 *
 * String data is encoded using `options` (defaulting to `"utf8"`); `Buffer` data is written verbatim.
 *
 * @param path - Destination file path.
 * @param data - String or `Buffer` contents to write.
 * @param options - Optional character encoding string or {@link EncodingOptions} (defaults to `"utf8"` for strings).
 * @returns A promise that resolves when the write completes.
 * @throws {Error} Rejects if the parent directory does not exist or the file cannot be written.
 * @example
 * ```ts
 * import { writeFile } from "fs/promises";
 *
 * await writeFile("output.txt", "hello world\n", "utf8");
 * ```
 */
export function writeFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
  return _writeFileAsync(path, data, options);
}
/**
 * Asynchronously appends data to a file, creating the file if it does not yet exist.
 *
 * @param path - Target file path.
 * @param data - String or `Buffer` contents to append.
 * @param options - Optional character encoding string or {@link EncodingOptions} (defaults to `"utf8"` for strings).
 * @returns A promise that resolves when the append completes.
 * @throws {Error} Rejects if the path is a directory or cannot be opened for appending.
 * @example
 * ```ts
 * import { appendFile } from "fs/promises";
 *
 * await appendFile("app.log", "2026-01-01 INFO started\n");
 * ```
 */
export function appendFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
  return _appendFileAsync(path, data, options);
}
/**
 * Asynchronously retrieves filesystem metadata for `path`, following symbolic links.
 *
 * Use {@link lstat} instead if you want to inspect a symbolic link itself without resolving it.
 *
 * @param path - Path to inspect.
 * @returns A promise resolving to a {@link Stats} object with size, type checks, and timestamps.
 * @throws {Error} Rejects if `path` does not exist or cannot be accessed.
 * @example
 * ```ts
 * import { stat } from "fs/promises";
 *
 * const info = await stat("package.json");
 * console.log(info.isFile(), info.size, info.mtime);
 * ```
 */
export function stat(path: string): Promise<Stats> {
  return _statAsync(path);
}
/**
 * Asynchronously retrieves filesystem metadata for `path` without following a final symbolic link.
 *
 * @param path - Path to inspect.
 * @returns A promise resolving to a {@link Stats} object for the link or entry itself.
 * @throws {Error} Rejects if `path` does not exist or cannot be accessed.
 * @example
 * ```ts
 * import { lstat } from "fs/promises";
 *
 * const info = await lstat("latest-link");
 * console.log("is symlink:", info.isSymbolicLink());
 * ```
 */
export function lstat(path: string): Promise<Stats> {
  return _lstatAsync(path);
}
/**
 * Asynchronously creates a directory at `path`.
 *
 * By default, fails if parent directories do not exist or if `path` already exists.
 * Pass `{ recursive: true }` to create missing parent directories and succeed if `path`
 * already exists.
 *
 * @param path - Directory path to create.
 * @param options - Optional {@link MkdirOptions}; set `{ recursive: true }` for `mkdir -p` behavior.
 * @returns A promise that resolves once the directory exists.
 * @throws {Error} Rejects if creation fails (e.g. missing parent without `recursive: true`).
 * @example
 * ```ts
 * import { mkdir } from "fs/promises";
 *
 * await mkdir("build/assets/icons", { recursive: true });
 * ```
 */
export function mkdir(path: string, options?: MkdirOptions): Promise<void> {
  return _mkdirAsync(path, options);
}
/**
 * Asynchronously removes a directory at `path`.
 *
 * @param path - Directory path to remove.
 * @param options - Set `{ recursive: true }` to remove non-empty directories recursively.
 * @returns A promise that resolves when the directory has been removed.
 */
export function rmdir(path: string, options?: MkdirOptions): Promise<void> {
  return _rmdirAsync(path, options);
}
/**
 * Asynchronously removes a file or directory at `path`.
 *
 * Set `{ recursive: true }` to delete non-empty directories, and `{ force: true }` to
 * ignore errors when `path` does not exist.
 *
 * @param path - Path to remove.
 * @param options - Optional {@link RmOptions} (`recursive`, `force`).
 * @returns A promise that resolves when removal completes.
 * @throws {Error} Rejects if `path` does not exist (unless `force: true`) or is a non-empty directory without `recursive: true`.
 * @example
 * ```ts
 * import { rm } from "fs/promises";
 *
 * await rm("tmp/cache", { recursive: true, force: true });
 * ```
 */
export function rm(path: string, options?: RmOptions): Promise<void> {
  return _rmAsync(path, options);
}
/**
 * Asynchronously removes a file or symbolic link at `path`.
 *
 * @param path - Path to unlink.
 * @returns A promise that resolves when the entry is removed.
 */
export function unlink(path: string): Promise<void> {
  return _unlinkAsync(path);
}
/**
 * Asynchronously renames or moves `oldPath` to `newPath`.
 *
 * If `newPath` already exists as a file on POSIX, it is overwritten atomically.
 *
 * @param oldPath - Existing file or directory path.
 * @param newPath - Destination path.
 * @returns A promise that resolves once the rename completes.
 * @throws {Error} Rejects if `oldPath` does not exist or the destination directory is missing.
 * @example
 * ```ts
 * import { rename } from "fs/promises";
 *
 * await rename("draft.txt", "final.txt");
 * ```
 */
export function rename(oldPath: string, newPath: string): Promise<void> {
  return _renameAsync(oldPath, newPath);
}
/**
 * Asynchronously copies a file from `src` to `dest`.
 *
 * @param src - Source file path.
 * @param dest - Destination file path.
 * @param mode - Optional copy modifier bitmask (e.g. `constants.COPYFILE_EXCL`).
 * @returns A promise that resolves when the copy completes.
 */
export function copyFile(src: string, dest: string, mode?: number): Promise<void> {
  return _copyFileAsync(src, dest, mode);
}
/**
 * Asynchronously copies a file or directory tree from `src` to `dest`.
 *
 * Pass `{ recursive: true }` to copy directories. Existing destination files are
 * overwritten by default (`force: true`); set `{ force: false }` to preserve existing files.
 *
 * @param src - Source file or directory path.
 * @param dest - Destination path.
 * @param options - Optional {@link CpOptions} (`recursive`, `force`).
 * @returns A promise that resolves when copying completes.
 * @throws {Error} Rejects if `src` is a directory without `recursive: true` or if copying fails.
 * @example
 * ```ts
 * import { cp } from "fs/promises";
 *
 * await cp("assets", "dist/assets", { recursive: true });
 * ```
 */
export function cp(src: string, dest: string, options?: CpOptions): Promise<void> {
  return _cpAsync(src, dest, options);
}
/**
 * Asynchronously reads the contents of a directory, excluding `"."` and `".."`.
 *
 * By default returns an array of entry name strings. Pass `{ withFileTypes: true }` to
 * receive {@link Dirent} objects that identify files, directories, and symlinks without
 * extra `stat` calls.
 *
 * @param path - Directory path to read.
 * @param options - Optional {@link ReaddirOptions}; set `{ withFileTypes: true }` for {@link Dirent} entries.
 * @returns A promise resolving to `string[]` or `Dirent[]`.
 * @throws {Error} Rejects if `path` does not exist or is not a directory.
 * @example
 * ```ts
 * import { readdir } from "fs/promises";
 *
 * const entries = await readdir("src", { withFileTypes: true });
 * for (const entry of entries) {
 *   console.log(entry.name, entry.isDirectory() ? "[dir]" : "[file]");
 * }
 * ```
 */
export function readdir(path: string, options: { withFileTypes: true }): Promise<Dirent[]>;
export function readdir(path: string, options?: { withFileTypes?: false }): Promise<string[]>;
export function readdir(path: string, options?: ReaddirOptions): Promise<string[]> | Promise<Dirent[]>;
export function readdir(path: string, options?: ReaddirOptions): Promise<string[]> | Promise<Dirent[]> {
  return _readdirAsync(path, options);
}
/**
 * Asynchronously resolves the canonical absolute path of `path`, expanding all symbolic links.
 *
 * @param path - Path to canonicalize.
 * @returns A promise resolving to the canonical path string.
 */
export function realpath(path: string): Promise<string> {
  return _realpathAsync(path);
}
/**
 * Asynchronously creates a unique temporary directory with the given path prefix.
 *
 * Six random characters are appended to `prefix` to produce a unique directory name.
 * Combine with `os.tmpdir()` and `path.join()` to create directories inside the OS temp folder.
 *
 * @param prefix - Path prefix for the temporary directory name.
 * @returns A promise resolving to the created directory path.
 * @throws {Error} Rejects if the parent directory does not exist or cannot be written.
 * @example
 * ```ts
 * import { mkdtemp } from "fs/promises";
 * import { tmpdir } from "os";
 * import { join } from "path";
 *
 * const dir = await mkdtemp(join(tmpdir(), "myapp-"));
 * console.log("Created temp dir:", dir);
 * ```
 */
export function mkdtemp(prefix: string): Promise<string> {
  return _mkdtempAsync(prefix);
}
/**
 * Asynchronously tests user permissions for the file or directory at `path`.
 *
 * Combine bitmask flags from {@link constants} (`F_OK`, `R_OK`, `W_OK`, `X_OK`).
 * Resolves to `undefined` if all requested permissions are granted; rejects otherwise.
 *
 * @param path - Path to test.
 * @param mode - Optional accessibility bitmask (defaults to `constants.F_OK`, existence check).
 * @returns A promise that resolves if accessible, or rejects otherwise.
 * @throws {Error} Rejects if the path does not exist or lacks the requested permissions.
 * @example
 * ```ts
 * import { access, constants } from "fs/promises";
 *
 * try {
 *   await access("config.json", constants.R_OK | constants.W_OK);
 *   console.log("readable and writable");
 * } catch {
 *   console.log("not accessible");
 * }
 * ```
 */
export function access(path: string, mode?: number): Promise<void> {
  return _accessAsync(path, mode);
}
/**
 * Asynchronously truncates or extends a file to the specified byte length.
 *
 * @param path - File path to truncate.
 * @param len - Desired file length in bytes (defaults to `0`).
 * @returns A promise that resolves when truncation completes.
 */
export function truncate(path: string, len?: number): Promise<void> {
  return _truncateAsync(path, len);
}
/**
 * Asynchronously reads the target of a symbolic link.
 *
 * Unlike {@link realpath}, returns the literal link target without resolving relative
 * paths or intermediate symlinks.
 *
 * @param path - Path to the symbolic link.
 * @returns A promise resolving to the link target path string.
 * @throws {Error} Rejects if `path` does not exist or is not a symbolic link.
 * @example
 * ```ts
 * import { readlink } from "fs/promises";
 *
 * const target = await readlink("current-release");
 * console.log("points to:", target);
 * ```
 */
export function readlink(path: string): Promise<string> {
  return _readlinkAsync(path);
}
/**
 * Asynchronously creates a symbolic link at `path` pointing to `target`.
 *
 * @param target - Target path the symlink points to.
 * @param path - Location where the symlink will be created.
 * @param type - Optional Windows symlink type hint (`"file"` or `"dir"`). Ignored on POSIX.
 * @returns A promise that resolves once the symlink is created.
 * @throws {Error} Rejects if `path` already exists or the OS denies symlink creation.
 * @example
 * ```ts
 * import { symlink, readlink } from "fs/promises";
 *
 * await symlink("v2.0.0", "current", "dir");
 * console.log(await readlink("current"));
 * ```
 */
export function symlink(target: string, path: string, type?: string): Promise<void> {
  return _symlinkAsync(target, path, type);
}
/**
 * Asynchronously creates a hard link from `existingPath` to `newPath`.
 *
 * @param existingPath - Existing file path.
 * @param newPath - New hard link path.
 * @returns A promise that resolves once the hard link is created.
 */
export function link(existingPath: string, newPath: string): Promise<void> {
  return _linkAsync(existingPath, newPath);
}
/**
 * Asynchronously changes the permissions of a file or directory.
 *
 * On Windows, only the write permission bit can be modified.
 *
 * @param path - Target path.
 * @param mode - Numeric POSIX permission bits (e.g. `0o755` for rwxr-xr-x, `0o644` for rw-r--r--).
 * @returns A promise that resolves once permissions are updated.
 * @throws {Error} Rejects if `path` does not exist or permission is denied.
 * @example
 * ```ts
 * import { chmod } from "fs/promises";
 *
 * await chmod("deploy.sh", 0o755);
 * ```
 */
export function chmod(path: string, mode: number): Promise<void> {
  return _chmodAsync(path, mode);
}
/**
 * Asynchronously updates the access and modification timestamps of `path`.
 *
 * @param path - Target file or directory path.
 * @param atime - New last-access time as Unix seconds or a `Date`.
 * @param mtime - New last-modified time as Unix seconds or a `Date`.
 * @returns A promise that resolves once timestamps are updated.
 */
export function utimes(path: string, atime: number | Date, mtime: number | Date): Promise<void> {
  return _utimesAsync(path, atime, mtime);
}
/**
 * Asynchronously opens a file and returns a {@link FileHandle} for low-level positional I/O.
 *
 * Always close the handle in a `finally` block (`await handle.close()`) to avoid leaking
 * file descriptors.
 *
 * @param path - Path to the file to open.
 * @param flags - File open mode flags (e.g. `"r"`, `"w"`, `"a"`, `"r+"`, `"w+"`; defaults to `"r"`).
 * @returns A promise resolving to an open {@link FileHandle}.
 * @throws {Error} Rejects if the file cannot be opened with the requested flags.
 * @example
 * ```ts
 * import { open } from "fs/promises";
 * import { Buffer } from "buffer";
 *
 * const handle = await open("data.bin", "w+");
 * try {
 *   await handle.write(Buffer.from("hello"), 0, 5, 0);
 *   const buf = Buffer.alloc(5);
 *   await handle.read(buf, 0, 5, 0);
 *   console.log(buf.toString("utf8")); // "hello"
 * } finally {
 *   await handle.close();
 * }
 * ```
 */
export function open(path: string, flags?: string): Promise<FileHandle> {
  return _openAsync(path, flags);
}

/** Default export providing the `FsPromises` namespace object. */
export default promises;
