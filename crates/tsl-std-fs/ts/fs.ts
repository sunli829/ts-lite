import * as _fs from "host:tsl_std_fs";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import { Readable, Writable } from "node:stream";

export interface FsConstants {
  F_OK: number;
  R_OK: number;
  W_OK: number;
  X_OK: number;
  COPYFILE_EXCL: number;
  COPYFILE_FICLONE: number;
  COPYFILE_FICLONE_FORCE: number;
}

export interface EncodingOptions {
  encoding?: string | null;
}

export interface MkdirOptions {
  recursive?: boolean;
}

export interface RmOptions {
  recursive?: boolean;
  force?: boolean;
}

export interface CpOptions {
  recursive?: boolean;
  force?: boolean;
}

export interface ReaddirOptions {
  withFileTypes?: boolean;
}

export interface WatchOptions {
  recursive?: boolean;
  persistent?: boolean;
}

export interface ReadStreamOptions {
  flags?: string;
  encoding?: string;
  start?: number;
  end?: number;
  highWaterMark?: number;
}

export interface WriteStreamOptions {
  flags?: string;
  encoding?: string;
}

export interface FileReadResult {
  bytesRead: number;
  buffer: Buffer;
}

export interface FileWriteResult {
  bytesWritten: number;
  buffer: Buffer;
}

export const constants: FsConstants = {
  F_OK: 0,
  R_OK: 4,
  W_OK: 2,
  X_OK: 1,
  COPYFILE_EXCL: 1,
  COPYFILE_FICLONE: 2,
  COPYFILE_FICLONE_FORCE: 4,
};

export class Stats {
  size: number;
  _kind: number;
  mode: number;
  atimeMs: number;
  mtimeMs: number;
  ctimeMs: number;
  birthtimeMs: number;

  constructor(raw: number[]) {
    this.size = raw[0];
    this._kind = raw[1];
    this.mode = raw[2];
    this.atimeMs = raw[3];
    this.mtimeMs = raw[4];
    this.ctimeMs = raw[5];
    this.birthtimeMs = raw[6];
  }

  get atime(): Date {
    return new Date(this.atimeMs);
  }
  get mtime(): Date {
    return new Date(this.mtimeMs);
  }
  get ctime(): Date {
    return new Date(this.ctimeMs);
  }
  get birthtime(): Date {
    return new Date(this.birthtimeMs);
  }

  isFile(): boolean {
    return this._kind === 1;
  }
  isDirectory(): boolean {
    return this._kind === 2;
  }
  isSymbolicLink(): boolean {
    return this._kind === 3;
  }
  isBlockDevice(): boolean {
    return false;
  }
  isCharacterDevice(): boolean {
    return false;
  }
  isFIFO(): boolean {
    return false;
  }
  isSocket(): boolean {
    return false;
  }
}

export class Dirent {
  name: string;
  _kind: number;

  constructor(name: string, kind: number) {
    this.name = name;
    this._kind = kind;
  }

  isFile(): boolean {
    return this._kind === 1;
  }
  isDirectory(): boolean {
    return this._kind === 2;
  }
  isSymbolicLink(): boolean {
    return this._kind === 3;
  }
  isBlockDevice(): boolean {
    return false;
  }
  isCharacterDevice(): boolean {
    return false;
  }
  isFIFO(): boolean {
    return false;
  }
  isSocket(): boolean {
    return false;
  }
}

export class FileHandle {
  fd: number;
  _closed: boolean = false;

  constructor(fd: number) {
    this.fd = fd;
  }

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

  async stat(): Promise<Stats> {
    return new Stats(await _fs.fstatAsync(i32(Math.trunc(this.fd))));
  }

  async readFile(encoding?: string): Promise<Buffer | string> {
    const st = await this.stat();
    const buf = Buffer.alloc(st.size);
    await this.read(buf, 0, st.size, 0);
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  async close(): Promise<void> {
    if (this._closed) return;
    this._closed = true;
    await _fs.closeAsync(i32(Math.trunc(this.fd)));
  }
}

export class FSWatcher extends EventEmitter {
  _id: i32;
  _closed: boolean = false;

  constructor(path: string, options?: WatchOptions, listener?: (eventType: string, filename: string) => void) {
    super();
    const recursive = options !== undefined && options.recursive === true;
    if (listener !== undefined) {
      this.on("change", listener);
    }
    this._id = _fs.watchStart(path, recursive);
    this._pollLoop();
  }

  async _pollLoop(): Promise<void> {
    while (!this._closed && this._id > 0) {
      const pair = await _fs.watchNext(this._id);
      if (pair.length < 2) return;
      if (!this._closed) {
        this.emit("change", pair[0], pair[1]);
      }
    }
  }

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

export class ReadStream extends Readable {
  path: string;
  bytesRead: number = 0;
  _fd: i32 = i32(-1);
  _chunkSize: i32;
  _pos: number;
  _end: number;
  _started: boolean = false;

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

  async _start(flags: string): Promise<void> {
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

export class WriteStream extends Writable {
  path: string;
  bytesWritten: number = 0;
  _fd: i32;
  _closed: boolean = false;

  constructor(path: string, options?: WriteStreamOptions) {
    super();
    this.path = path;
    const flags = options !== undefined && options.flags !== undefined ? options.flags : "w";
    this._fd = _fs.openSync(path, flags);
    Promise.resolve(undefined).then(() => {
      this.emit("open", f64(this._fd));
    });
  }

  _write(chunk: any, encoding: string, callback: (err?: Error | null) => void): void {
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

function resolveEncoding(options?: string | EncodingOptions): string | null {
  if (options === undefined) return null;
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

export function readFileSync(
  path: string,
  options?: string | EncodingOptions
): any {
  const bytes = _fs.readFileSync(path);
  const buf = new Buffer(bytes);
  const enc = resolveEncoding(options);
  return enc !== null ? buf.toString(enc) : buf;
}

export function readTextFileSync(path: string, encoding?: string): string {
  const buf = new Buffer(_fs.readFileSync(path));
  return buf.toString(encoding !== undefined ? encoding : "utf8");
}

export function readBytesSync(path: string): Buffer {
  return new Buffer(_fs.readFileSync(path));
}

export function writeFileSync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): void {
  const enc = resolveEncoding(options);
  _fs.writeFileSync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

export function appendFileSync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): void {
  const enc = resolveEncoding(options);
  _fs.appendFileSync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

export function existsSync(path: string): boolean {
  return _fs.existsSync(path);
}

export function statSync(path: string): Stats {
  return new Stats(_fs.statSync(path, true));
}

export function lstatSync(path: string): Stats {
  return new Stats(_fs.statSync(path, false));
}

export function mkdirSync(path: string, options?: MkdirOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  _fs.mkdirSync(path, recursive);
}

export function rmdirSync(path: string, options?: MkdirOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  _fs.rmdirSync(path, recursive);
}

export function rmSync(path: string, options?: RmOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  const force = options !== undefined && options.force === true;
  _fs.rmSync(path, recursive, force);
}

export function unlinkSync(path: string): void {
  _fs.unlinkSync(path);
}

export function renameSync(oldPath: string, newPath: string): void {
  _fs.renameSync(oldPath, newPath);
}

export function copyFileSync(src: string, dest: string, mode?: number): void {
  const excl = mode !== undefined && (Math.trunc(mode) & constants.COPYFILE_EXCL) !== 0;
  _fs.copyFileSync(src, dest, excl);
}

export function cpSync(src: string, dest: string, options?: CpOptions): void {
  const recursive = options !== undefined && options.recursive === true;
  const force = options === undefined || options.force !== false;
  _fs.cpSync(src, dest, recursive, force);
}

export function readdirSync(path: string, options?: ReaddirOptions): any {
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

export function realpathSync(path: string): string {
  return _fs.realpathSync(path);
}

export function mkdtempSync(prefix: string): string {
  return _fs.mkdtempSync(prefix);
}

export function accessSync(path: string, mode?: number): void {
  _fs.accessSync(path, i32(mode !== undefined ? Math.trunc(mode) : 0));
}

export function truncateSync(path: string, len?: number): void {
  _fs.truncateSync(path, len !== undefined ? len : 0);
}

export function readlinkSync(path: string): string {
  return _fs.readlinkSync(path);
}

export function symlinkSync(target: string, path: string, type?: string): void {
  _fs.symlinkSync(target, path, type !== undefined ? type : "");
}

export function linkSync(existingPath: string, newPath: string): void {
  _fs.linkSync(existingPath, newPath);
}

export function chmodSync(path: string, mode: number): void {
  _fs.chmodSync(path, i32(Math.trunc(mode)));
}

export function utimesSync(path: string, atime: number | Date, mtime: number | Date): void {
  _fs.utimesSync(path, timeToSec(atime), timeToSec(mtime));
}

export function openSync(path: string, flags?: string): number {
  const f = flags !== undefined ? flags : "r";
  return f64(_fs.openSync(path, f));
}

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

export function fstatSync(fd: number): Stats {
  return new Stats(_fs.fstatSync(i32(Math.trunc(fd))));
}

export function closeSync(fd: number): void {
  _fs.closeSync(i32(Math.trunc(fd)));
}

export function createReadStream(path: string, options?: ReadStreamOptions): ReadStream {
  return new ReadStream(path, options);
}

export function createWriteStream(path: string, options?: WriteStreamOptions): WriteStream {
  return new WriteStream(path, options);
}

export function watch(
  filename: string,
  options?: WatchOptions,
  listener?: (eventType: string, filename: string) => void
): FSWatcher {
  return new FSWatcher(filename, options, listener);
}

// ======================== Async Promise APIs ========================

export async function _readFileAsync(
  path: string,
  options?: string | EncodingOptions
): Promise<any> {
  const bytes = await _fs.readFileAsync(path);
  const buf = new Buffer(bytes);
  const enc = resolveEncoding(options);
  return enc !== null ? buf.toString(enc) : buf;
}

export async function _writeFileAsync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): Promise<void> {
  const enc = resolveEncoding(options);
  await _fs.writeFileAsync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

export async function _appendFileAsync(
  path: string,
  data: string | Buffer,
  options?: string | EncodingOptions
): Promise<void> {
  const enc = resolveEncoding(options);
  await _fs.appendFileAsync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

export async function _statAsync(path: string): Promise<Stats> {
  return new Stats(await _fs.statAsync(path, true));
}

export async function _lstatAsync(path: string): Promise<Stats> {
  return new Stats(await _fs.statAsync(path, false));
}

export async function _mkdirAsync(path: string, options?: MkdirOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  await _fs.mkdirAsync(path, recursive);
}

export async function _rmdirAsync(path: string, options?: MkdirOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  await _fs.rmdirAsync(path, recursive);
}

export async function _rmAsync(path: string, options?: RmOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  const force = options !== undefined && options.force === true;
  await _fs.rmAsync(path, recursive, force);
}

export async function _unlinkAsync(path: string): Promise<void> {
  await _fs.unlinkAsync(path);
}

export async function _renameAsync(oldPath: string, newPath: string): Promise<void> {
  await _fs.renameAsync(oldPath, newPath);
}

export async function _copyFileAsync(src: string, dest: string, mode?: number): Promise<void> {
  const excl = mode !== undefined && (Math.trunc(mode) & constants.COPYFILE_EXCL) !== 0;
  await _fs.copyFileAsync(src, dest, excl);
}

export async function _cpAsync(src: string, dest: string, options?: CpOptions): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  const force = options === undefined || options.force !== false;
  await _fs.cpAsync(src, dest, recursive, force);
}

export async function _readdirAsync(path: string, options?: ReaddirOptions): Promise<any> {
  const flat = await _fs.readdirAsync(path);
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

export async function _realpathAsync(path: string): Promise<string> {
  return await _fs.realpathAsync(path);
}

export async function _mkdtempAsync(prefix: string): Promise<string> {
  return await _fs.mkdtempAsync(prefix);
}

export async function _accessAsync(path: string, mode?: number): Promise<void> {
  await _fs.accessAsync(path, i32(mode !== undefined ? Math.trunc(mode) : 0));
}

export async function _truncateAsync(path: string, len?: number): Promise<void> {
  await _fs.truncateAsync(path, len !== undefined ? len : 0);
}

export async function _readlinkAsync(path: string): Promise<string> {
  return await _fs.readlinkAsync(path);
}

export async function _symlinkAsync(target: string, path: string, type?: string): Promise<void> {
  await _fs.symlinkAsync(target, path, type !== undefined ? type : "");
}

export async function _linkAsync(existingPath: string, newPath: string): Promise<void> {
  await _fs.linkAsync(existingPath, newPath);
}

export async function _chmodAsync(path: string, mode: number): Promise<void> {
  await _fs.chmodAsync(path, i32(Math.trunc(mode)));
}

export async function _utimesAsync(
  path: string,
  atime: number | Date,
  mtime: number | Date
): Promise<void> {
  await _fs.utimesAsync(path, timeToSec(atime), timeToSec(mtime));
}

export async function _openAsync(path: string, flags?: string): Promise<FileHandle> {
  const fd = await _fs.openAsync(path, flags !== undefined ? flags : "r");
  return new FileHandle(f64(fd));
}

export class FsPromises {
  constants: FsConstants = constants;

  readFile(path: string, options?: string | EncodingOptions): Promise<any> {
    return _readFileAsync(path, options);
  }
  writeFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
    return _writeFileAsync(path, data, options);
  }
  appendFile(path: string, data: string | Buffer, options?: string | EncodingOptions): Promise<void> {
    return _appendFileAsync(path, data, options);
  }
  stat(path: string): Promise<Stats> {
    return _statAsync(path);
  }
  lstat(path: string): Promise<Stats> {
    return _lstatAsync(path);
  }
  mkdir(path: string, options?: MkdirOptions): Promise<void> {
    return _mkdirAsync(path, options);
  }
  rmdir(path: string, options?: MkdirOptions): Promise<void> {
    return _rmdirAsync(path, options);
  }
  rm(path: string, options?: RmOptions): Promise<void> {
    return _rmAsync(path, options);
  }
  unlink(path: string): Promise<void> {
    return _unlinkAsync(path);
  }
  rename(oldPath: string, newPath: string): Promise<void> {
    return _renameAsync(oldPath, newPath);
  }
  copyFile(src: string, dest: string, mode?: number): Promise<void> {
    return _copyFileAsync(src, dest, mode);
  }
  cp(src: string, dest: string, options?: CpOptions): Promise<void> {
    return _cpAsync(src, dest, options);
  }
  readdir(path: string, options?: ReaddirOptions): Promise<any> {
    return _readdirAsync(path, options);
  }
  realpath(path: string): Promise<string> {
    return _realpathAsync(path);
  }
  mkdtemp(prefix: string): Promise<string> {
    return _mkdtempAsync(prefix);
  }
  access(path: string, mode?: number): Promise<void> {
    return _accessAsync(path, mode);
  }
  truncate(path: string, len?: number): Promise<void> {
    return _truncateAsync(path, len);
  }
  readlink(path: string): Promise<string> {
    return _readlinkAsync(path);
  }
  symlink(target: string, path: string, type?: string): Promise<void> {
    return _symlinkAsync(target, path, type);
  }
  link(existingPath: string, newPath: string): Promise<void> {
    return _linkAsync(existingPath, newPath);
  }
  chmod(path: string, mode: number): Promise<void> {
    return _chmodAsync(path, mode);
  }
  utimes(path: string, atime: number | Date, mtime: number | Date): Promise<void> {
    return _utimesAsync(path, atime, mtime);
  }
  open(path: string, flags?: string): Promise<FileHandle> {
    return _openAsync(path, flags);
  }
}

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

  readFileSync(path: string, options?: string | EncodingOptions): any {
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
  readdirSync(path: string, options?: ReaddirOptions): any {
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

export default new FsDefault();
