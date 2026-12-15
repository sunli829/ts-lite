/**
 * Filesystem operations, streams, file handles, and directory watchers (`fs`).
 *
 * Provides Node.js-compatible synchronous APIs (`*Sync`), Promise-based APIs via
 * {@link promises} (and `fs/promises`), streaming file I/O (`ReadStream`,
 * `WriteStream`), and filesystem change monitoring (`watch` / `FSWatcher`).
 *
 * @module
 * @example
 * ```ts
 * import * as fs from "fs";
 *
 * fs.writeFileSync("greeting.txt", "hello");
 * const text = fs.readTextFileSync("greeting.txt");
 * ```
 */

import * as _fs from "native:fs";
import { Buffer } from "buffer";
import { EventEmitter } from "events";
import { Readable, Writable } from "stream";

/** Bitmask constants used with {@link accessSync}, {@link copyFileSync}, and their async counterparts. */
export interface FsConstants {
  /** Flag indicating the file is visible to the calling process (`0`). */
  F_OK: number;
  /** Flag indicating the file can be read by the calling process (`4`). */
  R_OK: number;
  /** Flag indicating the file can be written by the calling process (`2`). */
  W_OK: number;
  /** Flag indicating the file can be executed by the calling process (`1`). */
  X_OK: number;
  /** Copy modifier: fail if the destination file already exists (`1`). */
  COPYFILE_EXCL: number;
  /** Copy modifier: attempt to create a copy-on-write reflink (`2`). */
  COPYFILE_FICLONE: number;
  /** Copy modifier: require a copy-on-write reflink and fail if unsupported (`4`). */
  COPYFILE_FICLONE_FORCE: number;
}

/** Options object specifying a character encoding for file read/write operations. */
export interface EncodingOptions {
  /** Character encoding (e.g. `"utf8"`, `"hex"`, `"base64"`), or `null` for raw `Buffer`. */
  encoding?: string | null;
}

/** Options for {@link mkdirSync}, {@link rmdirSync}, and their async counterparts. */
export interface MkdirOptions {
  /** When `true`, creates or removes parent/child directories recursively. */
  recursive?: boolean;
}

/** Options for {@link rmSync} and {@link FsPromises.rm}. */
export interface RmOptions {
  /** When `true`, recursively removes directories and their contents. */
  recursive?: boolean;
  /** When `true`, ignores errors if the target path does not exist. */
  force?: boolean;
}

/** Options for {@link cpSync} and {@link FsPromises.cp}. */
export interface CpOptions {
  /** When `true`, copies directories recursively. */
  recursive?: boolean;
  /** When `true` (default), overwrites existing files at the destination. */
  force?: boolean;
}

/** Options for {@link readdirSync} and {@link FsPromises.readdir}. */
export interface ReaddirOptions {
  /** When `true`, returns {@link Dirent} objects instead of entry name strings. */
  withFileTypes?: boolean;
}

/** Options for {@link watch} and {@link FSWatcher}. */
export interface WatchOptions {
  /** When `true`, watches subdirectories recursively. */
  recursive?: boolean;
  /** Whether the watcher should keep the event loop alive while active. */
  persistent?: boolean;
}

/** Options for {@link createReadStream} and {@link ReadStream}. */
export interface ReadStreamOptions {
  /** File open flags (defaults to `"r"`). */
  flags?: string;
  /** Optional text encoding to apply to the stream via `setEncoding`. */
  encoding?: string;
  /** Zero-based starting byte offset in the file (defaults to `0`). */
  start?: number;
  /** Inclusive ending byte offset in the file. */
  end?: number;
  /** Maximum number of bytes read per chunk (defaults to `65536`). */
  highWaterMark?: number;
}

/** Options for {@link createWriteStream} and {@link WriteStream}. */
export interface WriteStreamOptions {
  /** File open flags (defaults to `"w"`). */
  flags?: string;
  /** Default text encoding for string chunks. */
  encoding?: string;
}

/** Result returned by {@link FileHandle.read}. */
export interface FileReadResult {
  /** Number of bytes actually read into `buffer`. */
  bytesRead: number;
  /** Target buffer populated with the read bytes. */
  buffer: Buffer;
}

/** Result returned by {@link FileHandle.write}. */
export interface FileWriteResult {
  /** Number of bytes actually written to the file. */
  bytesWritten: number;
  /** Buffer containing the written data. */
  buffer: Buffer;
}

/** Filesystem access and copy mode constants. */
export const constants: FsConstants = {
  F_OK: 0,
  R_OK: 4,
  W_OK: 2,
  X_OK: 1,
  COPYFILE_EXCL: 1,
  COPYFILE_FICLONE: 2,
  COPYFILE_FICLONE_FORCE: 4,
};

/**
 * File metadata snapshot returned by {@link statSync}, {@link lstatSync},
 * {@link fstatSync}, and their async counterparts.
 */
export class Stats {
  /** File size in bytes. */
  size: number;
  _kind: number;
  /** Numeric file type and permission mode bits. */
  mode: number;
  /** Last access time in milliseconds since the Unix epoch. */
  atimeMs: number;
  /** Last modification time in milliseconds since the Unix epoch. */
  mtimeMs: number;
  /** Last status-change time in milliseconds since the Unix epoch. */
  ctimeMs: number;
  /** File creation (birth) time in milliseconds since the Unix epoch. */
  birthtimeMs: number;

  /**
   * Constructs a `Stats` object from raw numeric metadata fields returned by the host.
   *
   * @param raw - Seven-element array `[size, kind, mode, atimeMs, mtimeMs, ctimeMs, birthtimeMs]`.
   */
  constructor(raw: number[]) {
    this.size = raw[0];
    this._kind = raw[1];
    this.mode = raw[2];
    this.atimeMs = raw[3];
    this.mtimeMs = raw[4];
    this.ctimeMs = raw[5];
    this.birthtimeMs = raw[6];
  }

  /** Last access timestamp as a `Date`. */
  get atime(): Date {
    return new Date(this.atimeMs);
  }
  /** Last modification timestamp as a `Date`. */
  get mtime(): Date {
    return new Date(this.mtimeMs);
  }
  /** Last status-change timestamp as a `Date`. */
  get ctime(): Date {
    return new Date(this.ctimeMs);
  }
  /** Creation (birth) timestamp as a `Date`. */
  get birthtime(): Date {
    return new Date(this.birthtimeMs);
  }

  /** Returns `true` if this entry is a regular file. */
  isFile(): boolean {
    return this._kind === 1;
  }
  /** Returns `true` if this entry is a directory. */
  isDirectory(): boolean {
    return this._kind === 2;
  }
  /** Returns `true` if this entry is a symbolic link. */
  isSymbolicLink(): boolean {
    return this._kind === 3;
  }
  /** Returns `true` if this entry is a block device (always `false` in this runtime). */
  isBlockDevice(): boolean {
    return false;
  }
  /** Returns `true` if this entry is a character device (always `false` in this runtime). */
  isCharacterDevice(): boolean {
    return false;
  }
  /** Returns `true` if this entry is a FIFO named pipe (always `false` in this runtime). */
  isFIFO(): boolean {
    return false;
  }
  /** Returns `true` if this entry is a socket (always `false` in this runtime). */
  isSocket(): boolean {
    return false;
  }
}

/**
 * Directory entry representation returned by {@link readdirSync} and
 * {@link FsPromises.readdir} when `{ withFileTypes: true }` is specified.
 */
export class Dirent {
  /** Entry name relative to its parent directory. */
  name: string;
  _kind: number;

  /**
   * Creates a new `Dirent` instance.
   *
   * @param name - Entry filename.
   * @param kind - Numeric entry kind (`1` = file, `2` = directory, `3` = symlink).
   */
  constructor(name: string, kind: number) {
    this.name = name;
    this._kind = kind;
  }

  /** Returns `true` if the directory entry is a regular file. */
  isFile(): boolean {
    return this._kind === 1;
  }
  /** Returns `true` if the directory entry is a directory. */
  isDirectory(): boolean {
    return this._kind === 2;
  }
  /** Returns `true` if the directory entry is a symbolic link. */
  isSymbolicLink(): boolean {
    return this._kind === 3;
  }
  /** Returns `true` if the directory entry is a block device (always `false`). */
  isBlockDevice(): boolean {
    return false;
  }
  /** Returns `true` if the directory entry is a character device (always `false`). */
  isCharacterDevice(): boolean {
    return false;
  }
  /** Returns `true` if the directory entry is a FIFO named pipe (always `false`). */
  isFIFO(): boolean {
    return false;
  }
  /** Returns `true` if the directory entry is a socket (always `false`). */
  isSocket(): boolean {
    return false;
  }
}

/**
 * Object wrapper around an open numeric file descriptor, returned by {@link FsPromises.open}.
 *
 * Provides positional `read` and `write`, metadata inspection via `stat`, whole-file reading
 * via `readFile`, and explicit cleanup via `close`. Always close handles in a `finally` block
 * to prevent file descriptor leaks.
 *
 * @example
 * ```ts
 * import { promises as fs } from "fs";
 * import { Buffer } from "buffer";
 *
 * const fh = await fs.open("notes.txt", "w+");
 * try {
 *   await fh.write("hello world");
 *   const text = await fh.readFile("utf8");
 *   console.log(text);
 * } finally {
 *   await fh.close();
 * }
 * ```
 */
export class FileHandle {
  /** Underlying numeric file descriptor. */
  fd: number;
  _closed: boolean = false;

  /**
   * Wraps an open file descriptor in a `FileHandle`.
   *
   * @param fd - Numeric file descriptor.
   */
  constructor(fd: number) {
    this.fd = fd;
  }

  /**
   * Asynchronously reads data from this file into `buffer`.
   *
   * If `position` is `null` or `undefined`, reads from and advances the current file offset;
   * otherwise reads from the specified byte offset without changing the file position.
   *
   * @param buffer - Destination `Buffer` to populate.
   * @param offset - Starting byte offset in `buffer` where data is written (defaults to `0`).
   * @param length - Maximum number of bytes to read (defaults to `buffer.length - offset`).
   * @param position - Byte offset in the file to read from, or `null`/`undefined` for current position.
   * @returns A promise resolving to a {@link FileReadResult} with `bytesRead` and `buffer`.
   * @throws {Error} Rejects if the handle is closed or the underlying read fails.
   * @example
   * ```ts
   * import { promises as fs } from "fs";
   * import { Buffer } from "buffer";
   *
   * const fh = await fs.open("data.bin", "r");
   * try {
   *   const buf = Buffer.alloc(16);
   *   const { bytesRead } = await fh.read(buf, 0, buf.length, 0);
   *   console.log("read bytes:", bytesRead);
   * } finally {
   *   await fh.close();
   * }
   * ```
   */
  async read(
    buffer: Buffer,
    offset?: number,
    length?: number,
    position?: number | null
  ): Promise<FileReadResult> {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    const len =
      length !== undefined ? Math.trunc(length) : Math.max(0, buffer.length - off);
    const pos = position !== undefined && position !== null ? position : -1;
    const data = await _fs.readAsync(i32(Math.trunc(this.fd)), i32(len), pos);
    for (let i: i32 = 0; i < data.length && off + f64(i) < buffer.length; i++) {
      buffer._bytes[i32(off) + i] = data[i];
    }
    return { bytesRead: f64(data.length), buffer };
  }

  /**
   * Asynchronously writes a `Buffer` or UTF-8 string to this file.
   *
   * When `data` is a `string`, it is UTF-8 encoded and `offset` acts as the optional file
   * position. When `data` is a `Buffer`, `offset` and `length` slice `data`, and `position`
   * selects the file byte offset (`null`/`undefined` writes at the current file position).
   *
   * @param data - `Buffer` or UTF-8 string to write.
   * @param offset - Starting byte offset in `data` (for `Buffer`) or file position (for `string`).
   * @param length - Number of bytes to write from `data` (for `Buffer`, defaults to `data.length - offset`).
   * @param position - File byte offset to write at, or `null`/`undefined` for current position.
   * @returns A promise resolving to a {@link FileWriteResult} with `bytesWritten` and `buffer`.
   * @throws {Error} Rejects if the handle is closed, read-only, or the write fails.
   * @example
   * ```ts
   * import { promises as fs } from "fs";
   * import { Buffer } from "buffer";
   *
   * const fh = await fs.open("out.bin", "w");
   * try {
   *   await fh.write(Buffer.from([0xde, 0xad, 0xbe, 0xef]), 0, 4, 0);
   * } finally {
   *   await fh.close();
   * }
   * ```
   */
  async write(
    data: Buffer | string,
    offset?: number,
    length?: number,
    position?: number | null
  ): Promise<FileWriteResult> {
    if (typeof data === "string") {
      const buf = Buffer.from(data, "utf8");
      const pos = offset !== undefined ? offset : -1;
      const n = await _fs.writeAsync(i32(Math.trunc(this.fd)), buf._bytes, pos);
      return { bytesWritten: f64(n), buffer: buf };
    }
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    const len =
      length !== undefined ? Math.trunc(length) : Math.max(0, data.length - off);
    const pos = position !== undefined && position !== null ? position : -1;
    const slice = data.subarray(off, off + len);
    const n = await _fs.writeAsync(i32(Math.trunc(this.fd)), slice._bytes, pos);
    return { bytesWritten: f64(n), buffer: data };
  }

  /**
   * Asynchronously retrieves {@link Stats} metadata for this open file handle.
   *
   * @returns A promise resolving to a {@link Stats} instance.
   */
  async stat(): Promise<Stats> {
    return new Stats(await _fs.fstatAsync(i32(Math.trunc(this.fd))));
  }

  /**
   * Asynchronously reads the entire file from offset `0` via this handle.
   *
   * @param encoding - Optional character encoding (e.g. `"utf8"`); when omitted, resolves to a `Buffer`.
   * @returns A promise resolving to a decoded `string` or raw `Buffer`.
   * @throws {Error} Rejects if the handle is closed or unreadable.
   * @example
   * ```ts
   * import { promises as fs } from "fs";
   *
   * const fh = await fs.open("config.json", "r");
   * try {
   *   const text = await fh.readFile("utf8");
   *   console.log(text);
   * } finally {
   *   await fh.close();
   * }
   * ```
   */
  async readFile(encoding?: string): Promise<Buffer | string> {
    const st = await this.stat();
    const buf = Buffer.alloc(st.size);
    await this.read(buf, 0, st.size, 0);
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  /**
   * Asynchronously closes the underlying file descriptor. Safe to call more than once.
   *
   * @returns A promise that resolves once closed.
   */
  async close(): Promise<void> {
    if (this._closed) return;
    this._closed = true;
    await _fs.closeAsync(i32(Math.trunc(this.fd)));
  }
}

/**
 * Watches a file or directory for filesystem changes and emits `"change"` and `"close"` events.
 *
 * `"change"` listeners receive `(eventType, filename)` where `eventType` is typically
 * `"rename"` or `"change"`. Call {@link close} when monitoring is no longer needed to
 * release OS watcher resources.
 */
export class FSWatcher extends EventEmitter {
  _id: i32;
  _closed: boolean = false;

  /**
   * Starts watching `path` for filesystem events.
   *
   * @param path - File or directory path to watch.
   * @param options - Optional watch settings (e.g. `{ recursive: true }`).
   * @param listener - Optional listener attached to the `"change"` event.
   */
  constructor(path: string, options?: WatchOptions, listener?: (eventType: string, filename: string) => void) {
    super();
    const recursive = options !== undefined && options.recursive === true;
    if (listener !== undefined) {
      this.on("change", listener);
    }
    this._id = _fs.watchStart(path, recursive);
    this._pollLoop();
  }

  private async _pollLoop(): Promise<void> {
    while (!this._closed && this._id > 0) {
      const pair = await _fs.watchNext(this._id);
      if (pair.length < 2) return;
      if (!this._closed) {
        this.emit("change", pair[0], pair[1]);
      }
    }
  }

  /**
   * Stops watching for changes, releases native watcher resources, and emits `"close"`.
   */
  close(): void {
    if (this._closed) return;
    this._closed = true;
    const id = this._id;
    this._id = i32(-1);
    if (id > 0) {
      _fs.watchClose(id);
    }
    this.emit("close");
  }
}

/**
 * Readable stream that asynchronously reads chunks from a file on disk.
 *
 * Emits `"open"` `(fd)`, `"data"` `(chunk)`, `"end"`, `"close"`, and `"error"` `(err)` events.
 * Defaults to `65536`-byte chunks (`highWaterMark`) and supports optional byte ranges via
 * `options.start` and inclusive `options.end`.
 */
export class ReadStream extends Readable {
  /** Path to the file being read. */
  path: string;
  /** Total number of bytes read so far. */
  bytesRead: number = 0;
  _fd: i32 = i32(-1);
  _chunkSize: i32;
  _pos: number;
  _end: number;
  _started: boolean = false;

  /**
   * Opens `path` and begins streaming its contents.
   *
   * @param path - File path to read.
   * @param options - Optional range, encoding, flags, and chunk size (`highWaterMark`).
   */
  constructor(path: string, options?: ReadStreamOptions) {
    super();
    this.path = path;
    this._chunkSize = i32(
      options !== undefined && options.highWaterMark !== undefined
        ? Math.trunc(options.highWaterMark)
        : 65536
    );
    this._pos = options !== undefined && options.start !== undefined ? options.start : 0;
    this._end = options !== undefined && options.end !== undefined ? options.end : -1;
    if (options !== undefined && options.encoding !== undefined) {
      this.setEncoding(options.encoding);
    }
    const flags = options !== undefined && options.flags !== undefined ? options.flags : "r";
    this._start(flags);
  }

  private async _start(flags: string): Promise<void> {
    if (this._started) return;
    this._started = true;
    try {
      this._fd = await _fs.openAsync(this.path, flags);
      this.emit("open", f64(this._fd));
      while (!this.destroyed) {
        let toRead = f64(this._chunkSize);
        if (this._end >= 0) {
          const rem = this._end - this._pos + 1;
          if (rem <= 0) break;
          if (rem < toRead) toRead = rem;
        }
        const chunk = await _fs.readAsync(this._fd, i32(Math.trunc(toRead)), this._pos);
        if (chunk.length === 0) break;
        this._pos += f64(chunk.length);
        this.bytesRead += f64(chunk.length);
        this.push(new Buffer(chunk));
      }
      const fd = this._fd;
      this._fd = i32(-1);
      if (fd >= 0) {
        await _fs.closeAsync(fd);
      }
      this.push(null);
      this.emit("close");
    } catch (e) {
      if (this._fd >= 0) {
        const fd = this._fd;
        this._fd = i32(-1);
        try {
          await _fs.closeAsync(fd);
        } catch (_e2) {}
      }
      this.emit("error", e);
    }
  }
}

/**
 * Writable stream that writes chunks asynchronously to a file on disk.
 *
 * Emits `"open"` `(fd)`, `"finish"`, `"close"`, and `"error"` `(err)` events.
 * String chunks are UTF-8 encoded by default unless an explicit encoding is passed to `write()`.
 */
export class WriteStream extends Writable {
  /** Path to the file being written. */
  path: string;
  /** Total number of bytes written so far. */
  bytesWritten: number = 0;
  _fd: i32;
  _closed: boolean = false;

  /**
   * Opens `path` for writing and emits `"open"` on the next microtask.
   *
   * @param path - Destination file path.
   * @param options - Optional open flags (defaults to `"w"`) and default encoding.
   */
  constructor(path: string, options?: WriteStreamOptions) {
    super();
    this.path = path;
    const flags = options !== undefined && options.flags !== undefined ? options.flags : "w";
    this._fd = _fs.openSync(path, flags);
    Promise.resolve(undefined).then(() => {
      this.emit("open", f64(this._fd));
    });
  }

  _write(chunk: unknown, encoding: string, callback: (err?: Error | null) => void): void {
    const bytes =
      chunk instanceof Buffer
        ? chunk._bytes
        : Buffer.from(String(chunk), encoding !== "" ? encoding : "utf8")._bytes;
    _fs
      .writeAsync(this._fd, bytes, -1)
      .then((n: i32) => {
        this.bytesWritten += f64(n);
        callback(null);
      })
      .catch((e: Error) => {
        callback(e);
      });
  }

  _final(callback: (err?: Error | null) => void): void {
    if (this._closed || this._fd < 0) {
      callback(null);
      return;
    }
    this._closed = true;
    const fd = this._fd;
    this._fd = i32(-1);
    _fs
      .closeAsync(fd)
      .then(() => {
        this.emit("close");
        callback(null);
      })
      .catch((e: Error) => {
        callback(e);
      });
  }
}

function resolveEncoding(options?: string | EncodingOptions | null): string | null {
  if (options === undefined || options === null) return null;
  if (typeof options === "string") return options;
  if (options.encoding !== undefined && options.encoding !== null) {
    return options.encoding;
  }
  return null;
}

function toBytes(data: string | Buffer, encoding?: string): u8[] {
  if (data instanceof Buffer) {
    return data._bytes;
  }
  return Buffer.from(data, encoding !== undefined ? encoding : "utf8")._bytes;
}

function timeToSec(t: number | Date): number {
  if (t instanceof Date) {
    return t.getTime() / 1000.0;
  }
  return t;
}

/**
 * Synchronously reads the entire contents of a file.
 *
 * Returns a raw `Buffer` when `options` is omitted or has no `encoding`. When an encoding
 * string (such as `"utf8"`, `"hex"`, or `"base64"`) or `{ encoding }` object is supplied,
 * returns the decoded `string`.
 *
 * @param path - File path to read.
 * @param options - Optional character encoding string or {@link EncodingOptions} object.
 * @returns A decoded `string` if an encoding is given, otherwise a `Buffer`.
 * @throws {Error} If the file does not exist, is a directory, or cannot be read.
 * @example
 * ```ts
 * import { readFileSync } from "fs";
 *
 * const raw = readFileSync("data.bin");
 * const text = readFileSync("readme.md", "utf8");
 * ```
 */
export function readFileSync(path: string, options?: { encoding?: null } | null): Buffer;
export function readFileSync(path: string, options: string | { encoding: string }): string;
export function readFileSync(path: string, options?: string | EncodingOptions | null): string | Buffer;
export function readFileSync(
  path: string,
  options?: string | EncodingOptions | null
): string | Buffer {
  const bytes = _fs.readFileSync(path);
  const buf = new Buffer(bytes);
  const enc = resolveEncoding(options);
  return enc !== null ? buf.toString(enc) : buf;
}

/**
 * Synchronously reads a file and decodes its contents as a string.
 *
 * @param path - File path to read.
 * @param encoding - Character encoding (defaults to `"utf8"`).
 * @returns The decoded file contents.
 */
export function readTextFileSync(path: string, encoding?: string): string {
  const buf = new Buffer(_fs.readFileSync(path));
  return buf.toString(encoding !== undefined ? encoding : "utf8");
}

/**
 * Synchronously reads the raw bytes of a file into a `Buffer`.
 *
 * @param path - File path to read.
 * @returns `Buffer` containing the file's bytes.
 */
export function readBytesSync(path: string): Buffer {
  return new Buffer(_fs.readFileSync(path));
}

/**
 * Synchronously writes data to a file, creating it if it does not exist or replacing it if it does.
 *
 * String data is encoded using `options` (defaulting to `"utf8"`); `Buffer` data is written verbatim.
 *
 * @param path - Destination file path.
 * @param data - String or `Buffer` contents to write.
 * @param options - Optional encoding string or {@link EncodingOptions} (defaults to `"utf8"` for strings).
 * @throws {Error} If the parent directory does not exist or the file cannot be written.
 * @example
 * ```ts
 * import { writeFileSync } from "fs";
 *
 * writeFileSync("greeting.txt", "hello world\n", "utf8");
 * ```
 */
export function writeFileSync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): void {
  const enc = resolveEncoding(options);
  _fs.writeFileSync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

/**
 * Synchronously appends data to a file, creating the file if it does not yet exist.
 *
 * @param path - Target file path.
 * @param data - String or `Buffer` contents to append.
 * @param options - Optional encoding string or {@link EncodingOptions} (defaults to `"utf8"` for strings).
 * @throws {Error} If the path is a directory or cannot be opened for appending.
 * @example
 * ```ts
 * import { appendFileSync } from "fs";
 *
 * appendFileSync("events.log", "server started\n");
 * ```
 */
export function appendFileSync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): void {
  const enc = resolveEncoding(options);
  _fs.appendFileSync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

/**
 * Synchronously checks whether a file or directory exists at `path`.
 *
 * Does not throw if the path is missing.
 *
 * @param path - Path to check.
 * @returns `true` if the path exists, otherwise `false`.
 * @example
 * ```ts
 * import { existsSync } from "fs";
 *
 * if (existsSync("config.json")) {
 *   console.log("config found");
 * }
 * ```
 */
export function existsSync(path: string): boolean {
  return _fs.existsSync(path);
}

/**
 * Synchronously retrieves {@link Stats} metadata for `path`, following symbolic links.
 *
 * Use {@link lstatSync} to inspect a symbolic link itself without resolving its target.
 *
 * @param path - Path to inspect.
 * @returns A {@link Stats} object with `size`, `mode`, timestamps, and type predicates.
 * @throws {Error} If `path` does not exist or cannot be accessed.
 * @example
 * ```ts
 * import { statSync } from "fs";
 *
 * const st = statSync("package.json");
 * console.log(st.isFile(), st.size, st.mtime);
 * ```
 */
export function statSync(path: string): Stats {
  return new Stats(_fs.statSync(path, true));
}

/**
 * Synchronously retrieves {@link Stats} metadata for `path` without following a final symbolic link.
 *
 * @param path - Path to inspect.
 * @returns A {@link Stats} object for the entry itself.
 */
export function lstatSync(path: string): Stats {
  return new Stats(_fs.statSync(path, false));
}

/**
 * Synchronously creates a directory at `path`.
 *
 * Fails if parent directories are missing or `path` already exists unless
 * `{ recursive: true }` is passed.
 *
 * @param path - Directory path to create.
 * @param options - Pass `{ recursive: true }` to create intermediate parent directories.
 * @throws {Error} If the directory cannot be created (e.g. missing parent without `recursive: true`).
 * @example
 * ```ts
 * import { mkdirSync } from "fs";
 *
 * mkdirSync("dist/assets/images", { recursive: true });
 * ```
 */
export function mkdirSync(path: string, options?: MkdirOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  _fs.mkdirSync(path, recursive);
}

/**
 * Synchronously removes a directory at `path`.
 *
 * @param path - Directory path to remove.
 * @param options - Pass `{ recursive: true }` to remove non-empty directories recursively.
 */
export function rmdirSync(path: string, options?: MkdirOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  _fs.rmdirSync(path, recursive);
}

/**
 * Synchronously removes a file or directory at `path`.
 *
 * Set `{ recursive: true }` to remove directories and all their contents, and `{ force: true }`
 * to suppress errors when `path` does not exist.
 *
 * @param path - Path to remove.
 * @param options - Optional {@link RmOptions} controlling recursive deletion and `force`.
 * @throws {Error} If `path` does not exist (unless `force: true`) or is a non-empty directory without `recursive: true`.
 * @example
 * ```ts
 * import { rmSync } from "fs";
 *
 * rmSync("tmp/build", { recursive: true, force: true });
 * ```
 */
export function rmSync(path: string, options?: RmOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  const force = options !== undefined && options.force === true;
  _fs.rmSync(path, recursive, force);
}

/**
 * Synchronously removes a file or symbolic link at `path`.
 *
 * @param path - Path to unlink.
 */
export function unlinkSync(path: string): void {
  _fs.unlinkSync(path);
}

/**
 * Synchronously renames or moves `oldPath` to `newPath`.
 *
 * @param oldPath - Existing path.
 * @param newPath - Destination path.
 * @throws {Error} If `oldPath` does not exist or the rename fails.
 * @example
 * ```ts
 * import { renameSync } from "fs";
 *
 * renameSync("old-name.txt", "new-name.txt");
 * ```
 */
export function renameSync(oldPath: string, newPath: string): void {
  _fs.renameSync(oldPath, newPath);
}

/**
 * Synchronously copies `src` to `dest`.
 *
 * Overwrites `dest` by default. Pass `constants.COPYFILE_EXCL` as `mode` to fail if
 * `dest` already exists.
 *
 * @param src - Source file path.
 * @param dest - Destination file path.
 * @param mode - Optional copy modifier bitmask (e.g. `constants.COPYFILE_EXCL`).
 * @throws {Error} If `src` cannot be read, or `dest` already exists with `COPYFILE_EXCL`.
 * @example
 * ```ts
 * import { copyFileSync, constants } from "fs";
 *
 * copyFileSync("template.env", ".env", constants.COPYFILE_EXCL);
 * ```
 */
export function copyFileSync(src: string, dest: string, mode?: number): void {
  const excl = mode !== undefined && (Math.trunc(mode) & constants.COPYFILE_EXCL) !== 0;
  _fs.copyFileSync(src, dest, excl);
}

/**
 * Synchronously copies a file or directory tree from `src` to `dest`.
 *
 * Pass `{ recursive: true }` when copying directories. Existing destination files are
 * overwritten unless `{ force: false }` is set.
 *
 * @param src - Source path.
 * @param dest - Destination path.
 * @param options - Optional {@link CpOptions} controlling `recursive` copying and `force` overwriting (default `true`).
 * @throws {Error} If `src` is a directory without `recursive: true` or the copy fails.
 * @example
 * ```ts
 * import { cpSync } from "fs";
 *
 * cpSync("public", "dist/public", { recursive: true });
 * ```
 */
export function cpSync(src: string, dest: string, options?: CpOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  const force = options === undefined || options.force !== false;
  _fs.cpSync(src, dest, recursive, force);
}

/**
 * Synchronously reads the entries of a directory, excluding `"."` and `".."`.
 *
 * Returns `string[]` by default. Pass `{ withFileTypes: true }` to receive {@link Dirent}
 * instances so you can check `isFile()`, `isDirectory()`, or `isSymbolicLink()` without
 * extra `statSync` calls.
 *
 * @param path - Directory path to read.
 * @param options - Optional {@link ReaddirOptions}; set `{ withFileTypes: true }` for {@link Dirent} entries.
 * @returns Array of entry names (`string[]`) or {@link Dirent} instances.
 * @throws {Error} If `path` does not exist or is not a directory.
 * @example
 * ```ts
 * import { readdirSync } from "fs";
 *
 * const entries = readdirSync(".", { withFileTypes: true });
 * for (const entry of entries) {
 *   if (entry.isFile()) console.log(entry.name);
 * }
 * ```
 */
export function readdirSync(path: string, options: { withFileTypes: true }): Dirent[];
export function readdirSync(path: string, options?: { withFileTypes?: false }): string[];
export function readdirSync(path: string, options?: ReaddirOptions): string[] | Dirent[];
export function readdirSync(path: string, options?: ReaddirOptions): string[] | Dirent[] {
  const flat = _fs.readdirSync(path);
  if (options !== undefined && options.withFileTypes === true) {
    const out: Dirent[] = [];
    for (let i = 0; i + 1 < flat.length; i += 2) {
      out.push(new Dirent(flat[i], Number(flat[i + 1])));
    }
    return out;
  }
  const names: string[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) {
    names.push(flat[i]);
  }
  return names;
}

/**
 * Synchronously computes the canonical absolute pathname of `path`, resolving all symbolic links.
 *
 * @param path - Path to canonicalize.
 * @returns Canonical absolute path string.
 */
export function realpathSync(path: string): string {
  return _fs.realpathSync(path);
}

/**
 * Synchronously creates a unique temporary directory prefixed with `prefix`.
 *
 * Appends six random characters to `prefix` to ensure uniqueness.
 *
 * @param prefix - Path prefix for the created temporary directory.
 * @returns Path of the newly created temporary directory.
 * @throws {Error} If the parent directory does not exist or cannot be written.
 * @example
 * ```ts
 * import { mkdtempSync } from "fs";
 * import { tmpdir } from "os";
 * import { join } from "path";
 *
 * const dir = mkdtempSync(join(tmpdir(), "test-"));
 * console.log(dir);
 * ```
 */
export function mkdtempSync(prefix: string): string {
  return _fs.mkdtempSync(prefix);
}

/**
 * Synchronously tests accessibility permissions for `path`.
 *
 * Combine flags from {@link constants} (`F_OK`, `R_OK`, `W_OK`, `X_OK`). Returns
 * `undefined` if all requested checks pass, or throws an `Error` otherwise.
 *
 * @param path - File or directory path to test.
 * @param mode - Optional permission bitmask (defaults to `constants.F_OK`).
 * @throws {Error} If the path does not exist or the requested permission check fails.
 * @example
 * ```ts
 * import { accessSync, constants } from "fs";
 *
 * accessSync("script.sh", constants.R_OK | constants.X_OK);
 * ```
 */
export function accessSync(path: string, mode?: number): void {
  _fs.accessSync(path, i32(mode !== undefined ? Math.trunc(mode) : 0));
}

/**
 * Synchronously truncates or extends the file at `path` to `len` bytes.
 *
 * @param path - File path to truncate.
 * @param len - Target length in bytes (defaults to `0`).
 */
export function truncateSync(path: string, len?: number): void {
  _fs.truncateSync(path, len !== undefined ? len : 0);
}

/**
 * Synchronously reads the target path of a symbolic link.
 *
 * @param path - Path to the symbolic link.
 * @returns Literal target path stored in the link.
 * @throws {Error} If `path` does not exist or is not a symbolic link.
 * @example
 * ```ts
 * import { readlinkSync } from "fs";
 *
 * const target = readlinkSync("latest");
 * ```
 */
export function readlinkSync(path: string): string {
  return _fs.readlinkSync(path);
}

/**
 * Synchronously creates a symbolic link at `path` pointing to `target`.
 *
 * @param target - Target path referenced by the link.
 * @param path - Location where the symbolic link will be created.
 * @param type - Optional Windows symlink type hint (`"file"` or `"dir"`). Ignored on POSIX.
 * @throws {Error} If `path` already exists or symlink creation is not permitted.
 * @example
 * ```ts
 * import { symlinkSync, readlinkSync } from "fs";
 *
 * symlinkSync("release-v1", "current", "dir");
 * console.log(readlinkSync("current"));
 * ```
 */
export function symlinkSync(target: string, path: string, type?: string): void {
  _fs.symlinkSync(target, path, type !== undefined ? type : "");
}

/**
 * Synchronously creates a hard link from `existingPath` to `newPath`.
 *
 * @param existingPath - Existing file path.
 * @param newPath - New hard link path.
 */
export function linkSync(existingPath: string, newPath: string): void {
  _fs.linkSync(existingPath, newPath);
}

/**
 * Synchronously changes the file permission bits of `path`.
 *
 * On Windows, only the write permission bit can be changed.
 *
 * @param path - Target path.
 * @param mode - Numeric POSIX permission mode (e.g. `0o755`, `0o644`).
 * @throws {Error} If `path` does not exist or permission is denied.
 * @example
 * ```ts
 * import { chmodSync } from "fs";
 *
 * chmodSync("run.sh", 0o755);
 * ```
 */
export function chmodSync(path: string, mode: number): void {
  _fs.chmodSync(path, i32(Math.trunc(mode)));
}

/**
 * Synchronously updates the access and modification timestamps of `path`.
 *
 * @param path - Target path.
 * @param atime - New access time as Unix seconds or a `Date`.
 * @param mtime - New modification time as Unix seconds or a `Date`.
 */
export function utimesSync(path: string, atime: number | Date, mtime: number | Date): void {
  _fs.utimesSync(path, timeToSec(atime), timeToSec(mtime));
}

/**
 * Synchronously opens a file and returns its numeric file descriptor.
 *
 * Always close the returned descriptor with {@link closeSync} in a `finally` block.
 *
 * @param path - File path to open.
 * @param flags - Open mode flags (e.g. `"r"`, `"w"`, `"a"`, `"r+"`, `"w+"`; defaults to `"r"`).
 * @returns Numeric file descriptor.
 * @throws {Error} If the file cannot be opened with the requested flags.
 * @example
 * ```ts
 * import { openSync, writeSync, readSync, closeSync } from "fs";
 * import { Buffer } from "buffer";
 *
 * const fd = openSync("temp.bin", "w+");
 * try {
 *   writeSync(fd, Buffer.from("hello"), 0, 5, 0);
 *   const out = Buffer.alloc(5);
 *   readSync(fd, out, 0, 5, 0);
 *   console.log(out.toString("utf8"));
 * } finally {
 *   closeSync(fd);
 * }
 * ```
 */
export function openSync(path: string, flags?: string): number {
  const f = flags !== undefined ? flags : "r";
  return f64(_fs.openSync(path, f));
}

/**
 * Synchronously reads bytes from an open file descriptor into `buffer`.
 *
 * @param fd - Open numeric file descriptor.
 * @param buffer - Destination buffer.
 * @param offset - Byte offset into `buffer` where writing begins (defaults to `0`).
 * @param length - Maximum number of bytes to read (defaults to remaining buffer capacity).
 * @param position - File byte offset to read from, or `null`/`undefined` for the current offset.
 * @returns Number of bytes actually read.
 */
export function readSync(
  fd: number,
  buffer: Buffer,
  offset?: number,
  length?: number,
  position?: number | null
): number {
  const off = offset !== undefined ? Math.trunc(offset) : 0;
  const len =
    length !== undefined ? Math.trunc(length) : Math.max(0, buffer.length - off);
  const pos = position !== undefined && position !== null ? position : -1;
  const data = _fs.readSync(i32(Math.trunc(fd)), i32(len), pos);
  for (let i: i32 = 0; i < data.length && off + f64(i) < buffer.length; i++) {
    buffer._bytes[i32(off) + i] = data[i];
  }
  return f64(data.length);
}

/**
 * Synchronously writes a `Buffer` or UTF-8 string to an open file descriptor.
 *
 * @param fd - Open numeric file descriptor.
 * @param data - Data to write.
 * @param offset - Buffer start offset (for `Buffer`) or file position (for `string`).
 * @param length - Number of bytes to write (for `Buffer`).
 * @param position - File byte offset to write at, or `null`/`undefined` for the current offset.
 * @returns Number of bytes actually written.
 */
export function writeSync(
  fd: number,
  data: Buffer | string,
  offset?: number,
  length?: number,
  position?: number | null
): number {
  if (typeof data === "string") {
    const pos = offset !== undefined ? offset : -1;
    const bytes = Buffer.from(data, "utf8")._bytes;
    return f64(_fs.writeSync(i32(Math.trunc(fd)), bytes, pos));
  }
  const off = offset !== undefined ? Math.trunc(offset) : 0;
  const len =
    length !== undefined ? Math.trunc(length) : Math.max(0, data.length - off);
  const pos = position !== undefined && position !== null ? position : -1;
  const slice = data.subarray(off, off + len)._bytes;
  return f64(_fs.writeSync(i32(Math.trunc(fd)), slice, pos));
}

/**
 * Synchronously retrieves {@link Stats} metadata for an open file descriptor.
 *
 * @param fd - Open numeric file descriptor.
 * @returns A {@link Stats} object.
 */
export function fstatSync(fd: number): Stats {
  return new Stats(_fs.fstatSync(i32(Math.trunc(fd))));
}

/**
 * Synchronously closes an open file descriptor.
 *
 * @param fd - Numeric file descriptor to close.
 */
export function closeSync(fd: number): void {
  _fs.closeSync(i32(Math.trunc(fd)));
}

/**
 * Creates a {@link ReadStream} to stream bytes asynchronously from `path`.
 *
 * Supports optional byte-range reading (`start` to inclusive `end`), custom chunk sizes
 * (`highWaterMark`, default `65536`), and automatic text decoding (`encoding`).
 *
 * @param path - File path to read.
 * @param options - Optional stream settings (`start`, `end`, `encoding`, `highWaterMark`, `flags`).
 * @returns A new {@link ReadStream}.
 * @example
 * ```ts
 * import { createReadStream } from "fs";
 *
 * const stream = createReadStream("large.log", { encoding: "utf8", highWaterMark: 16384 });
 * stream.on("data", (chunk) => console.log(chunk));
 * stream.on("end", () => console.log("done"));
 * ```
 */
export function createReadStream(path: string, options?: ReadStreamOptions): ReadStream {
  return new ReadStream(path, options);
}

/**
 * Creates a {@link WriteStream} to stream bytes asynchronously to `path`.
 *
 * Defaults to `flags: "w"` (truncate or create). Pass `{ flags: "a" }` to append.
 *
 * @param path - Destination file path.
 * @param options - Optional stream settings (`flags`, `encoding`).
 * @returns A new {@link WriteStream}.
 * @throws {Error} If the file cannot be opened with the requested flags.
 * @example
 * ```ts
 * import { createWriteStream } from "fs";
 *
 * const out = createWriteStream("output.txt");
 * out.write("line 1\n");
 * out.end("line 2\n");
 * out.on("finish", () => console.log("write complete"));
 * ```
 */
export function createWriteStream(path: string, options?: WriteStreamOptions): WriteStream {
  return new WriteStream(path, options);
}

/**
 * Watches `filename` (file or directory) for filesystem changes.
 *
 * Emits `"change"` events with `(eventType, filename)` whenever changes are detected.
 * Always call {@link FSWatcher.close} when done so native watcher resources are released.
 *
 * @param filename - File or directory path to watch.
 * @param options - Optional watch configuration (`{ recursive: true }` to watch subdirectories).
 * @param listener - Optional callback attached directly to the `"change"` event.
 * @returns An active {@link FSWatcher}; call {@link FSWatcher.close} when finished.
 * @throws {Error} If `filename` does not exist or cannot be watched.
 * @example
 * ```ts
 * import { watch } from "fs";
 *
 * const watcher = watch("src", { recursive: true }, (eventType, file) => {
 *   console.log(eventType, file);
 * });
 * // Later:
 * watcher.close();
 * ```
 */
export function watch(
  filename: string,
  options?: WatchOptions,
  listener?: (eventType: string, filename: string) => void
): FSWatcher {
  return new FSWatcher(filename, options, listener);
}

// ======================== Async Promise APIs ========================

/** @internal Backing async helper for {@link FsPromises.readFile}. */
export function _readFileAsync(
  path: string,
  options?: string | EncodingOptions | null
): Promise<string> | Promise<Buffer> {
  const enc = resolveEncoding(options);
  return enc !== null ? _readTextAsync(path, enc) : _readBufferAsync(path);
}

async function _readBufferAsync(path: string): Promise<Buffer> {
  return new Buffer(await _fs.readFileAsync(path));
}

async function _readTextAsync(path: string, enc: string): Promise<string> {
  return new Buffer(await _fs.readFileAsync(path)).toString(enc);
}

/** @internal Backing async helper for {@link FsPromises.writeFile}. */
export async function _writeFileAsync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): Promise<void> {
  const enc = resolveEncoding(options);
  await _fs.writeFileAsync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

/** @internal Backing async helper for {@link FsPromises.appendFile}. */
export async function _appendFileAsync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): Promise<void> {
  const enc = resolveEncoding(options);
  await _fs.appendFileAsync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

/** @internal Backing async helper for {@link FsPromises.stat}. */
export async function _statAsync(path: string): Promise<Stats> {
  return new Stats(await _fs.statAsync(path, true));
}

/** @internal Backing async helper for {@link FsPromises.lstat}. */
export async function _lstatAsync(path: string): Promise<Stats> {
  return new Stats(await _fs.statAsync(path, false));
}

/** @internal Backing async helper for {@link FsPromises.mkdir}. */
export async function _mkdirAsync(path: string, options?: MkdirOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  await _fs.mkdirAsync(path, recursive);
}

/** @internal Backing async helper for {@link FsPromises.rmdir}. */
export async function _rmdirAsync(path: string, options?: MkdirOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  await _fs.rmdirAsync(path, recursive);
}

/** @internal Backing async helper for {@link FsPromises.rm}. */
export async function _rmAsync(path: string, options?: RmOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  const force = options !== undefined && options.force === true;
  await _fs.rmAsync(path, recursive, force);
}

/** @internal Backing async helper for {@link FsPromises.unlink}. */
export async function _unlinkAsync(path: string): Promise<void> {
  await _fs.unlinkAsync(path);
}

/** @internal Backing async helper for {@link FsPromises.rename}. */
export async function _renameAsync(oldPath: string, newPath: string): Promise<void> {
  await _fs.renameAsync(oldPath, newPath);
}

/** @internal Backing async helper for {@link FsPromises.copyFile}. */
export async function _copyFileAsync(src: string, dest: string, mode?: number): Promise<void> {
  const excl = mode !== undefined && (Math.trunc(mode) & constants.COPYFILE_EXCL) !== 0;
  await _fs.copyFileAsync(src, dest, excl);
}

/** @internal Backing async helper for {@link FsPromises.cp}. */
export async function _cpAsync(src: string, dest: string, options?: CpOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  const force = options === undefined || options.force !== false;
  await _fs.cpAsync(src, dest, recursive, force);
}

/** @internal Backing async helper for {@link FsPromises.readdir}. */
export function _readdirAsync(
  path: string,
  options?: ReaddirOptions
): Promise<string[]> | Promise<Dirent[]> {
  return options !== undefined && options.withFileTypes === true
    ? _readdirDirentsAsync(path)
    : _readdirNamesAsync(path);
}

async function _readdirDirentsAsync(path: string): Promise<Dirent[]> {
  const flat = await _fs.readdirAsync(path);
  const out: Dirent[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) {
    out.push(new Dirent(flat[i], Number(flat[i + 1])));
  }
  return out;
}

async function _readdirNamesAsync(path: string): Promise<string[]> {
  const flat = await _fs.readdirAsync(path);
  const names: string[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) {
    names.push(flat[i]);
  }
  return names;
}

/** @internal Backing async helper for {@link FsPromises.realpath}. */
export async function _realpathAsync(path: string): Promise<string> {
  return await _fs.realpathAsync(path);
}

/** @internal Backing async helper for {@link FsPromises.mkdtemp}. */
export async function _mkdtempAsync(prefix: string): Promise<string> {
  return await _fs.mkdtempAsync(prefix);
}

/** @internal Backing async helper for {@link FsPromises.access}. */
export async function _accessAsync(path: string, mode?: number): Promise<void> {
  await _fs.accessAsync(path, i32(mode !== undefined ? Math.trunc(mode) : 0));
}

/** @internal Backing async helper for {@link FsPromises.truncate}. */
export async function _truncateAsync(path: string, len?: number): Promise<void> {
  await _fs.truncateAsync(path, len !== undefined ? len : 0);
}

/** @internal Backing async helper for {@link FsPromises.readlink}. */
export async function _readlinkAsync(path: string): Promise<string> {
  return await _fs.readlinkAsync(path);
}

/** @internal Backing async helper for {@link FsPromises.symlink}. */
export async function _symlinkAsync(target: string, path: string, type?: string): Promise<void> {
  await _fs.symlinkAsync(target, path, type !== undefined ? type : "");
}

/** @internal Backing async helper for {@link FsPromises.link}. */
export async function _linkAsync(existingPath: string, newPath: string): Promise<void> {
  await _fs.linkAsync(existingPath, newPath);
}

/** @internal Backing async helper for {@link FsPromises.chmod}. */
export async function _chmodAsync(path: string, mode: number): Promise<void> {
  await _fs.chmodAsync(path, i32(Math.trunc(mode)));
}

/** @internal Backing async helper for {@link FsPromises.utimes}. */
export async function _utimesAsync(
  path: string,
  atime: number | Date,
  mtime: number | Date
): Promise<void> {
  await _fs.utimesAsync(path, timeToSec(atime), timeToSec(mtime));
}

/** @internal Backing async helper for {@link FsPromises.open}. */
export async function _openAsync(path: string, flags?: string): Promise<FileHandle> {
  const fd = await _fs.openAsync(path, flags !== undefined ? flags : "r");
  return new FileHandle(f64(fd));
}

/**
 * Namespace class providing Promise-based asynchronous filesystem operations.
 * Exposed as {@link promises} and as the default export of `fs/promises`.
 */
export class FsPromises {
  /** Filesystem access and copy mode constants. */
  constants: FsConstants = constants;

  /**
   * Asynchronously reads the entire contents of a file.
   *
   * Returns a `Buffer` when no encoding is provided, or a decoded `string` when an
   * encoding string (e.g. `"utf8"`) or `{ encoding }` object is supplied.
   *
   * @param path - Path to the file.
   * @param options - Optional encoding string or {@link EncodingOptions} object.
   * @returns Promise resolving to a `string` (when encoded) or a `Buffer`.
   * @throws {Error} Rejects if the file does not exist or cannot be read.
   * @example
   * ```ts
   * import { promises as fs } from "fs";
   *
   * const json = await fs.readFile("package.json", "utf8");
   * ```
   */
  readFile(path: string, options?: { encoding?: null } | null): Promise<Buffer>;
  readFile(path: string, options: string | { encoding: string }): Promise<string>;
  readFile(path: string, options?: string | EncodingOptions | null): Promise<string> | Promise<Buffer>;
  readFile(path: string, options?: string | EncodingOptions | null): Promise<string> | Promise<Buffer> {
    return _readFileAsync(path, options);
  }
  /**
   * Asynchronously writes data to a file, creating it or replacing it if it exists.
   *
   * @param path - Destination file path.
   * @param data - String or `Buffer` data to write.
   * @param options - Optional encoding (defaults to `"utf8"` for strings).
   * @throws {Error} Rejects if the file cannot be written.
   * @example
   * ```ts
   * import { promises as fs } from "fs";
   *
   * await fs.writeFile("out.txt", "hello\n", "utf8");
   * ```
   */
  writeFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
    return _writeFileAsync(path, data, options);
  }
  /**
   * Asynchronously appends data to a file, creating it if it does not exist.
   *
   * @param path - Target file path.
   * @param data - String or `Buffer` data to append.
   * @param options - Optional encoding (defaults to `"utf8"` for strings).
   */
  appendFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
    return _appendFileAsync(path, data, options);
  }
  /**
   * Asynchronously retrieves {@link Stats} metadata for `path`, following symlinks.
   *
   * @param path - Path to inspect.
   */
  stat(path: string): Promise<Stats> {
    return _statAsync(path);
  }
  /**
   * Asynchronously retrieves {@link Stats} metadata for `path` without following a final symlink.
   *
   * @param path - Path to inspect.
   */
  lstat(path: string): Promise<Stats> {
    return _lstatAsync(path);
  }
  /**
   * Asynchronously creates a directory at `path`.
   *
   * @param path - Directory path to create.
   * @param options - Set `{ recursive: true }` to create parent directories.
   */
  mkdir(path: string, options?: MkdirOptions): Promise<void> {
    return _mkdirAsync(path, options);
  }
  /**
   * Asynchronously removes a directory at `path`.
   *
   * @param path - Directory path to remove.
   * @param options - Set `{ recursive: true }` for recursive removal.
   */
  rmdir(path: string, options?: MkdirOptions): Promise<void> {
    return _rmdirAsync(path, options);
  }
  /**
   * Asynchronously removes a file or directory at `path`.
   *
   * @param path - Path to remove.
   * @param options - Recursive and force options.
   */
  rm(path: string, options?: RmOptions): Promise<void> {
    return _rmAsync(path, options);
  }
  /**
   * Asynchronously removes a file or symbolic link.
   *
   * @param path - Path to unlink.
   */
  unlink(path: string): Promise<void> {
    return _unlinkAsync(path);
  }
  /**
   * Asynchronously renames or moves `oldPath` to `newPath`.
   *
   * @param oldPath - Existing path.
   * @param newPath - New path.
   */
  rename(oldPath: string, newPath: string): Promise<void> {
    return _renameAsync(oldPath, newPath);
  }
  /**
   * Asynchronously copies a file from `src` to `dest`.
   *
   * @param src - Source file path.
   * @param dest - Destination file path.
   * @param mode - Optional copy modifier flags (e.g. `constants.COPYFILE_EXCL`).
   */
  copyFile(src: string, dest: string, mode?: number): Promise<void> {
    return _copyFileAsync(src, dest, mode);
  }
  /**
   * Asynchronously copies a file or directory tree from `src` to `dest`.
   *
   * @param src - Source path.
   * @param dest - Destination path.
   * @param options - Recursive and force options.
   */
  cp(src: string, dest: string, options?: CpOptions): Promise<void> {
    return _cpAsync(src, dest, options);
  }
  /**
   * Asynchronously reads the contents of a directory, excluding `"."` and `".."`.
   *
   * @param path - Directory path to read.
   * @param options - Pass `{ withFileTypes: true }` to return {@link Dirent} entries instead of `string[]`.
   * @returns Promise resolving to `string[]` or `Dirent[]`.
   * @throws {Error} Rejects if `path` does not exist or is not a directory.
   * @example
   * ```ts
   * import { promises as fs } from "fs";
   *
   * const entries = await fs.readdir("src", { withFileTypes: true });
   * ```
   */
  readdir(path: string, options: { withFileTypes: true }): Promise<Dirent[]>;
  readdir(path: string, options?: { withFileTypes?: false }): Promise<string[]>;
  readdir(path: string, options?: ReaddirOptions): Promise<string[]> | Promise<Dirent[]>;
  readdir(path: string, options?: ReaddirOptions): Promise<string[]> | Promise<Dirent[]> {
    return _readdirAsync(path, options);
  }
  /**
   * Asynchronously resolves the canonical absolute path of `path`.
   *
   * @param path - Path to canonicalize.
   */
  realpath(path: string): Promise<string> {
    return _realpathAsync(path);
  }
  /**
   * Asynchronously creates a unique temporary directory with the given prefix.
   *
   * @param prefix - Path prefix for the temporary directory.
   */
  mkdtemp(prefix: string): Promise<string> {
    return _mkdtempAsync(prefix);
  }
  /**
   * Asynchronously tests user permissions for `path`.
   *
   * @param path - Path to test.
   * @param mode - Optional permission bitmask (defaults to `constants.F_OK`).
   */
  access(path: string, mode?: number): Promise<void> {
    return _accessAsync(path, mode);
  }
  /**
   * Asynchronously truncates or extends a file to `len` bytes.
   *
   * @param path - File path to truncate.
   * @param len - Target byte length (defaults to `0`).
   */
  truncate(path: string, len?: number): Promise<void> {
    return _truncateAsync(path, len);
  }
  /**
   * Asynchronously reads the target of a symbolic link.
   *
   * @param path - Symbolic link path.
   */
  readlink(path: string): Promise<string> {
    return _readlinkAsync(path);
  }
  /**
   * Asynchronously creates a symbolic link at `path` pointing to `target`.
   *
   * @param target - Link target path.
   * @param path - Location of the new symlink.
   * @param type - Optional Windows symlink type hint.
   */
  symlink(target: string, path: string, type?: string): Promise<void> {
    return _symlinkAsync(target, path, type);
  }
  /**
   * Asynchronously creates a hard link from `existingPath` to `newPath`.
   *
   * @param existingPath - Existing file path.
   * @param newPath - New hard link path.
   */
  link(existingPath: string, newPath: string): Promise<void> {
    return _linkAsync(existingPath, newPath);
  }
  /**
   * Asynchronously updates the permission bits of `path`.
   *
   * @param path - Target path.
   * @param mode - Numeric POSIX permission mode.
   */
  chmod(path: string, mode: number): Promise<void> {
    return _chmodAsync(path, mode);
  }
  /**
   * Asynchronously updates the access and modification timestamps of `path`.
   *
   * @param path - Target path.
   * @param atime - New access time as Unix seconds or a `Date`.
   * @param mtime - New modification time as Unix seconds or a `Date`.
   */
  utimes(path: string, atime: number | Date, mtime: number | Date): Promise<void> {
    return _utimesAsync(path, atime, mtime);
  }
  /**
   * Asynchronously opens a file and resolves to a {@link FileHandle}.
   *
   * @param path - File path to open.
   * @param flags - Open mode flags (e.g. `"r"`, `"w"`, `"a"`, `"r+"`; defaults to `"r"`).
   * @returns Promise resolving to an open {@link FileHandle}.
   * @throws {Error} Rejects if the file cannot be opened.
   * @example
   * ```ts
   * import { promises as fs } from "fs";
   *
   * const fh = await fs.open("data.txt", "r");
   * try {
   *   console.log(await fh.readFile("utf8"));
   * } finally {
   *   await fh.close();
   * }
   * ```
   */
  open(path: string, flags?: string): Promise<FileHandle> {
    return _openAsync(path, flags);
  }
}

/** Singleton {@link FsPromises} instance exposing Promise-based filesystem APIs. */
export const promises: FsPromises = new FsPromises();

class FsDefault {
  constants: FsConstants = constants;
  Stats = Stats;
  Dirent = Dirent;
  FileHandle = FileHandle;
  FSWatcher = FSWatcher;
  ReadStream = ReadStream;
  WriteStream = WriteStream;
  promises: FsPromises = promises;

  readFileSync(path: string, options?: { encoding?: null } | null): Buffer;
  readFileSync(path: string, options: string | { encoding: string }): string;
  readFileSync(path: string, options?: string | EncodingOptions | null): string | Buffer;
  readFileSync(path: string, options?: string | EncodingOptions | null): string | Buffer {
    return readFileSync(path, options);
  }
  readTextFileSync(path: string, encoding?: string): string {
    return readTextFileSync(path, encoding);
  }
  readBytesSync(path: string): Buffer {
    return readBytesSync(path);
  }
  writeFileSync(path: string, data: string | Buffer, options?: string | EncodingOptions): void {
    writeFileSync(path, data, options);
  }
  appendFileSync(path: string, data: string | Buffer, options?: string | EncodingOptions): void {
    appendFileSync(path, data, options);
  }
  existsSync(path: string): boolean {
    return existsSync(path);
  }
  statSync(path: string): Stats {
    return statSync(path);
  }
  lstatSync(path: string): Stats {
    return lstatSync(path);
  }
  mkdirSync(path: string, options?: MkdirOptions): void {
    mkdirSync(path, options);
  }
  rmdirSync(path: string, options?: MkdirOptions): void {
    rmdirSync(path, options);
  }
  rmSync(path: string, options?: RmOptions): void {
    rmSync(path, options);
  }
  unlinkSync(path: string): void {
    unlinkSync(path);
  }
  renameSync(oldPath: string, newPath: string): void {
    renameSync(oldPath, newPath);
  }
  copyFileSync(src: string, dest: string, mode?: number): void {
    copyFileSync(src, dest, mode);
  }
  cpSync(src: string, dest: string, options?: CpOptions): void {
    cpSync(src, dest, options);
  }
  readdirSync(path: string, options: { withFileTypes: true }): Dirent[];
  readdirSync(path: string, options?: { withFileTypes?: false }): string[];
  readdirSync(path: string, options?: ReaddirOptions): string[] | Dirent[];
  readdirSync(path: string, options?: ReaddirOptions): string[] | Dirent[] {
    return readdirSync(path, options);
  }
  realpathSync(path: string): string {
    return realpathSync(path);
  }
  mkdtempSync(prefix: string): string {
    return mkdtempSync(prefix);
  }
  accessSync(path: string, mode?: number): void {
    accessSync(path, mode);
  }
  truncateSync(path: string, len?: number): void {
    truncateSync(path, len);
  }
  readlinkSync(path: string): string {
    return readlinkSync(path);
  }
  symlinkSync(target: string, path: string, type?: string): void {
    symlinkSync(target, path, type);
  }
  linkSync(existingPath: string, newPath: string): void {
    linkSync(existingPath, newPath);
  }
  chmodSync(path: string, mode: number): void {
    chmodSync(path, mode);
  }
  utimesSync(path: string, atime: number | Date, mtime: number | Date): void {
    utimesSync(path, atime, mtime);
  }
  openSync(path: string, flags?: string): number {
    return openSync(path, flags);
  }
  readSync(fd: number, buffer: Buffer, offset?: number, length?: number, position?: number | null): number {
    return readSync(fd, buffer, offset, length, position);
  }
  writeSync(fd: number, data: Buffer | string, offset?: number, length?: number, position?: number | null): number {
    return writeSync(fd, data, offset, length, position);
  }
  fstatSync(fd: number): Stats {
    return fstatSync(fd);
  }
  closeSync(fd: number): void {
    closeSync(fd);
  }
  createReadStream(path: string, options?: ReadStreamOptions): ReadStream {
    return createReadStream(path, options);
  }
  createWriteStream(path: string, options?: WriteStreamOptions): WriteStream {
    return createWriteStream(path, options);
  }
  watch(
    filename: string,
    options?: WatchOptions,
    listener?: (eventType: string, filename: string) => void
  ): FSWatcher {
    return watch(filename, options, listener);
  }
}

/** Default export exposing all synchronous, streaming, watcher, and Promise filesystem APIs. */
export default new FsDefault();
