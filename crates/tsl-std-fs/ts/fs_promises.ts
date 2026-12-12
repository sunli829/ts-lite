/**
 * Promise-based asynchronous filesystem APIs (`tsl:fs/promises`).
 *
 * Re-exports the async filesystem operations from `tsl:fs` alongside
 * `constants`, `Stats`, `Dirent`, and `FileHandle`.
 *
 * @module
 * @example
 * ```ts
 * import * as fs from "tsl:fs/promises";
 *
 * await fs.writeFile("hello.txt", "world");
 * const text = await fs.readFile("hello.txt", "utf8");
 * ```
 */

import { Buffer } from "tsl:buffer";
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
} from "tsl:fs";

export { constants, Stats, Dirent, FileHandle };

/**
 * Asynchronously reads the entire contents of a file.
 *
 * @param path - Path to the file to read.
 * @param options - Optional character encoding string or options object.
 * @returns A promise resolving to a `string` if an encoding is specified, or a `Buffer` otherwise.
 * @example
 * ```ts
 * const content = await readFile("config.json", "utf8");
 * ```
 */
export function readFile(path: string, options?: string | EncodingOptions): Promise<any> {
  return _readFileAsync(path, options);
}
/**
 * Asynchronously writes data to a file, replacing it if it already exists.
 *
 * @param path - Destination file path.
 * @param data - String or `Buffer` contents to write.
 * @param options - Optional character encoding (defaults to `"utf8"` for strings).
 * @returns A promise that resolves when the write completes.
 */
export function writeFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
  return _writeFileAsync(path, data, options);
}
/**
 * Asynchronously appends data to a file, creating the file if it does not yet exist.
 *
 * @param path - Target file path.
 * @param data - String or `Buffer` contents to append.
 * @param options - Optional character encoding (defaults to `"utf8"` for strings).
 * @returns A promise that resolves when the append completes.
 */
export function appendFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
  return _appendFileAsync(path, data, options);
}
/**
 * Asynchronously retrieves filesystem metadata for `path`, following symbolic links.
 *
 * @param path - Path to inspect.
 * @returns A promise resolving to a {@link Stats} object.
 */
export function stat(path: string): Promise<Stats> {
  return _statAsync(path);
}
/**
 * Asynchronously retrieves filesystem metadata for `path` without following a final symbolic link.
 *
 * @param path - Path to inspect.
 * @returns A promise resolving to a {@link Stats} object for the link or entry itself.
 */
export function lstat(path: string): Promise<Stats> {
  return _lstatAsync(path);
}
/**
 * Asynchronously creates a directory at `path`.
 *
 * @param path - Directory path to create.
 * @param options - Set `{ recursive: true }` to create parent directories as needed.
 * @returns A promise that resolves once the directory exists.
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
 * @param path - Path to remove.
 * @param options - Options controlling recursive deletion and ignoring missing paths (`force`).
 * @returns A promise that resolves when removal completes.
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
 * @param oldPath - Existing path.
 * @param newPath - New path.
 * @returns A promise that resolves once the rename completes.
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
 * @param src - Source file or directory path.
 * @param dest - Destination path.
 * @param options - Options controlling recursive copy and overwrite behavior (`force`, default `true`).
 * @returns A promise that resolves when copying completes.
 */
export function cp(src: string, dest: string, options?: CpOptions): Promise<void> {
  return _cpAsync(src, dest, options);
}
/**
 * Asynchronously reads the contents of a directory.
 *
 * @param path - Directory path to read.
 * @param options - Set `{ withFileTypes: true }` to return {@link Dirent} objects instead of strings.
 * @returns A promise resolving to an array of entry names (`string[]`) or {@link Dirent} objects.
 */
export function readdir(path: string, options?: ReaddirOptions): Promise<any> {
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
 * @param prefix - Path prefix for the temporary directory name.
 * @returns A promise resolving to the created directory path.
 */
export function mkdtemp(prefix: string): Promise<string> {
  return _mkdtempAsync(prefix);
}
/**
 * Asynchronously tests user permissions for the file or directory at `path`.
 *
 * @param path - Path to test.
 * @param mode - Optional accessibility check bitmask (defaults to `constants.F_OK`).
 * @returns A promise that resolves if accessible, or rejects otherwise.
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
 * @param path - Path to the symbolic link.
 * @returns A promise resolving to the link target path string.
 */
export function readlink(path: string): Promise<string> {
  return _readlinkAsync(path);
}
/**
 * Asynchronously creates a symbolic link at `path` pointing to `target`.
 *
 * @param target - Target path the symlink points to.
 * @param path - Location where the symlink will be created.
 * @param type - Optional Windows symlink type hint (e.g. `"file"` or `"dir"`).
 * @returns A promise that resolves once the symlink is created.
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
 * @param path - Target path.
 * @param mode - Numeric POSIX permission bits (e.g. `0o755`).
 * @returns A promise that resolves once permissions are updated.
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
 * Asynchronously opens a file and returns a {@link FileHandle}.
 *
 * @param path - Path to the file to open.
 * @param flags - File open mode flags (e.g. `"r"`, `"w"`, `"a"`, `"r+"`; defaults to `"r"`).
 * @returns A promise resolving to an open {@link FileHandle}.
 */
export function open(path: string, flags?: string): Promise<FileHandle> {
  return _openAsync(path, flags);
}

/** Default export providing the `FsPromises` namespace object. */
export default promises;
