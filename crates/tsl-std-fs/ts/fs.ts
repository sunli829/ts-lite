import * as _fs from "host:tsl_std_fs";
import { Buffer } from "node:buffer";

export interface FsConstants {
  F_OK: number;
  R_OK: number;
  W_OK: number;
  X_OK: number;
  COPYFILE_EXCL: number;
  COPYFILE_FICLONE: number;
  COPYFILE_FICLONE_FORCE: number;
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

function resolveEncoding(options?: string | { encoding?: string | null }): string | null {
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

export function readFileSync(
  path: string,
  options?: string | { encoding?: string | null }
): any {
  const bytes = _fs.readFileSync(path);
  const buf = new Buffer(bytes);
  const enc = resolveEncoding(options);
  return enc !== null ? buf.toString(enc) : buf;
}

export function writeFileSync(
  path: string,
  data: string | Buffer,
  options?: string | { encoding?: string | null }
): void {
  const enc = resolveEncoding(options);
  _fs.writeFileSync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

export function appendFileSync(
  path: string,
  data: string | Buffer,
  options?: string | { encoding?: string | null }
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

export function mkdirSync(
  path: string,
  options?: { recursive?: boolean }
): void {
  const recursive = options !== undefined && options.recursive === true;
  _fs.mkdirSync(path, recursive);
}

export function rmdirSync(
  path: string,
  options?: { recursive?: boolean }
): void {
  const recursive = options !== undefined && options.recursive === true;
  _fs.rmdirSync(path, recursive);
}

export function rmSync(
  path: string,
  options?: { recursive?: boolean; force?: boolean }
): void {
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

export function readdirSync(
  path: string,
  options?: { withFileTypes?: boolean }
): any {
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
    length !== undefined
      ? Math.trunc(length)
      : Math.max(0, buffer.length - off);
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
    length !== undefined
      ? Math.trunc(length)
      : Math.max(0, data.length - off);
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

// ======================== Async Promise APIs ========================

export async function _readFileAsync(
  path: string,
  options?: string | { encoding?: string | null }
): Promise<any> {
  const bytes = await _fs.readFileAsync(path);
  const buf = new Buffer(bytes);
  const enc = resolveEncoding(options);
  return enc !== null ? buf.toString(enc) : buf;
}

export async function _writeFileAsync(
  path: string,
  data: string | Buffer,
  options?: string | { encoding?: string | null }
): Promise<void> {
  const enc = resolveEncoding(options);
  await _fs.writeFileAsync(path, toBytes(data, enc !== null ? enc : "utf8"));
}

export async function _appendFileAsync(
  path: string,
  data: string | Buffer,
  options?: string | { encoding?: string | null }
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

export async function _mkdirAsync(
  path: string,
  options?: { recursive?: boolean }
): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  await _fs.mkdirAsync(path, recursive);
}

export async function _rmdirAsync(
  path: string,
  options?: { recursive?: boolean }
): Promise<void> {
  const recursive = options !== undefined && options.recursive === true;
  await _fs.rmdirAsync(path, recursive);
}

export async function _rmAsync(
  path: string,
  options?: { recursive?: boolean; force?: boolean }
): Promise<void> {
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

export async function _copyFileAsync(
  src: string,
  dest: string,
  mode?: number
): Promise<void> {
  const excl = mode !== undefined && (Math.trunc(mode) & constants.COPYFILE_EXCL) !== 0;
  await _fs.copyFileAsync(src, dest, excl);
}

export async function _readdirAsync(
  path: string,
  options?: { withFileTypes?: boolean }
): Promise<any> {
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

export class FsPromises {
  constants: FsConstants = constants;

  readFile(path: string, options?: string | { encoding?: string | null }): Promise<any> {
    return _readFileAsync(path, options);
  }
  writeFile(path: string, data: string | Buffer, options?: string | { encoding?: string | null }): Promise<void> {
    return _writeFileAsync(path, data, options);
  }
  appendFile(path: string, data: string | Buffer, options?: string | { encoding?: string | null }): Promise<void> {
    return _appendFileAsync(path, data, options);
  }
  stat(path: string): Promise<Stats> {
    return _statAsync(path);
  }
  lstat(path: string): Promise<Stats> {
    return _lstatAsync(path);
  }
  mkdir(path: string, options?: { recursive?: boolean }): Promise<void> {
    return _mkdirAsync(path, options);
  }
  rmdir(path: string, options?: { recursive?: boolean }): Promise<void> {
    return _rmdirAsync(path, options);
  }
  rm(path: string, options?: { recursive?: boolean; force?: boolean }): Promise<void> {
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
  readdir(path: string, options?: { withFileTypes?: boolean }): Promise<any> {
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
}

export const promises: FsPromises = new FsPromises();

class FsDefault {
  constants: FsConstants = constants;
  Stats = Stats;
  Dirent = Dirent;
  promises: FsPromises = promises;

  readFileSync(path: string, options?: string | { encoding?: string | null }): any {
    return readFileSync(path, options);
  }
  writeFileSync(path: string, data: string | Buffer, options?: string | { encoding?: string | null }): void {
    writeFileSync(path, data, options);
  }
  appendFileSync(path: string, data: string | Buffer, options?: string | { encoding?: string | null }): void {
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
  mkdirSync(path: string, options?: { recursive?: boolean }): void {
    mkdirSync(path, options);
  }
  rmdirSync(path: string, options?: { recursive?: boolean }): void {
    rmdirSync(path, options);
  }
  rmSync(path: string, options?: { recursive?: boolean; force?: boolean }): void {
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
  readdirSync(path: string, options?: { withFileTypes?: boolean }): any {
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
}

export default new FsDefault();
