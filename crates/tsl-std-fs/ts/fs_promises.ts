import { Buffer } from "node:buffer";
import {
  constants,
  Stats,
  Dirent,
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
  _readdirAsync,
  _realpathAsync,
  _mkdtempAsync,
  _accessAsync,
  _truncateAsync,
  _readlinkAsync,
} from "node:fs";

export { constants, Stats, Dirent };
export function readFile(path: string, options?: string | { encoding?: string | null }): Promise<any> {
  return _readFileAsync(path, options);
}
export function writeFile(path: string, data: string | Buffer, options?: string | { encoding?: string | null }): Promise<void> {
  return _writeFileAsync(path, data, options);
}
export function appendFile(path: string, data: string | Buffer, options?: string | { encoding?: string | null }): Promise<void> {
  return _appendFileAsync(path, data, options);
}
export function stat(path: string): Promise<Stats> {
  return _statAsync(path);
}
export function lstat(path: string): Promise<Stats> {
  return _lstatAsync(path);
}
export function mkdir(path: string, options?: { recursive?: boolean }): Promise<void> {
  return _mkdirAsync(path, options);
}
export function rmdir(path: string, options?: { recursive?: boolean }): Promise<void> {
  return _rmdirAsync(path, options);
}
export function rm(path: string, options?: { recursive?: boolean; force?: boolean }): Promise<void> {
  return _rmAsync(path, options);
}
export function unlink(path: string): Promise<void> {
  return _unlinkAsync(path);
}
export function rename(oldPath: string, newPath: string): Promise<void> {
  return _renameAsync(oldPath, newPath);
}
export function copyFile(src: string, dest: string, mode?: number): Promise<void> {
  return _copyFileAsync(src, dest, mode);
}
export function readdir(path: string, options?: { withFileTypes?: boolean }): Promise<any> {
  return _readdirAsync(path, options);
}
export function realpath(path: string): Promise<string> {
  return _realpathAsync(path);
}
export function mkdtemp(prefix: string): Promise<string> {
  return _mkdtempAsync(prefix);
}
export function access(path: string, mode?: number): Promise<void> {
  return _accessAsync(path, mode);
}
export function truncate(path: string, len?: number): Promise<void> {
  return _truncateAsync(path, len);
}
export function readlink(path: string): Promise<string> {
  return _readlinkAsync(path);
}

export default promises;
