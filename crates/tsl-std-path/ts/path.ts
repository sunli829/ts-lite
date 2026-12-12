/**
 * Cross-platform file and directory path manipulation utilities (`path`).
 *
 * Uses host platform semantics (`win32` on Windows, `posix` elsewhere) by
 * default, while also exposing explicit {@link posix} and {@link win32}
 * implementations.
 *
 * @module
 * @example
 * ```ts
 * import * as path from "path";
 *
 * const joined = path.join("src", "lib", "index.ts");
 * const parsed = path.parse(joined);
 * ```
 */

import * as _path from "native:path";

/** Component breakdown of a file path returned by {@link parse}. */
export interface ParsedPath {
  /** Root of the path (e.g. `"/"` on POSIX or `"C:\\"` on Windows), or `""` for relative paths. */
  root: string;
  /** Full directory path including root, without trailing separator (except for root itself). */
  dir: string;
  /** File name including extension (e.g. `"index.ts"`). */
  base: string;
  /** File extension including the leading dot (e.g. `".ts"`), or `""`. */
  ext: string;
  /** File name without extension (e.g. `"index"`). */
  name: string;
}

/** Input component object accepted by {@link format}. */
export interface FormatInputPathObject {
  /** Directory path; takes precedence over `root` when both are provided. */
  dir?: string;
  /** Root prefix used when `dir` is omitted or empty. */
  root?: string;
  /** File name with extension; takes precedence over `name` and `ext` when provided. */
  base?: string;
  /** File name without extension, combined with `ext` when `base` is omitted. */
  name?: string;
  /** File extension (a leading `"."` is prepended automatically if omitted). */
  ext?: string;
}

function normalizeParts(parts: string[], allowAboveRoot: boolean): string[] {
  const res: string[] = [];
  for (let i = 0; i < parts.length; i++) {
    const p = parts[i];
    if (p === "" || p === ".") continue;
    if (p === "..") {
      if (res.length > 0 && res[res.length - 1] !== "..") {
        res.pop();
      } else if (allowAboveRoot) {
        res.push("..");
      }
    } else {
      res.push(p);
    }
  }
  return res;
}

function isWinSep(ch: string): boolean {
  return ch === "\\" || ch === "/";
}

function isAsciiLetter(code: number): boolean {
  return (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
}

function posixIsAbsolute(p: string): boolean {
  return p.length > 0 && p[0] === "/";
}

function posixNormalize(p: string): string {
  if (p.length === 0) return ".";
  const abs = p[0] === "/";
  const trailing = p[p.length - 1] === "/";
  const parts = normalizeParts(p.split("/"), !abs);
  let out = parts.join("/");
  if (out.length === 0 && !abs) out = ".";
  if (out.length > 0 && trailing && out !== ".") out += "/";
  return abs ? "/" + out : out;
}

function posixJoinArr(paths: string[]): string {
  if (paths.length === 0) return ".";
  let joined = "";
  for (let i = 0; i < paths.length; i++) {
    const arg = paths[i];
    if (arg.length > 0) {
      joined = joined.length === 0 ? arg : `${joined}/${arg}`;
    }
  }
  if (joined.length === 0) return ".";
  return posixNormalize(joined);
}

function posixResolveArr(paths: string[]): string {
  let resolvedPath = "";
  let resolvedAbsolute = false;
  for (let i = paths.length - 1; i >= -1 && !resolvedAbsolute; i--) {
    const p = i >= 0 ? paths[i] : _path.cwd().replace(/\\/g, "/");
    if (p.length === 0) continue;
    resolvedPath = resolvedPath.length === 0 ? p : `${p}/${resolvedPath}`;
    resolvedAbsolute = p[0] === "/";
  }
  const norm = normalizeParts(resolvedPath.split("/"), !resolvedAbsolute).join("/");
  if (resolvedAbsolute) {
    return "/" + norm;
  }
  return norm.length > 0 ? norm : ".";
}

function posixDirname(p: string): string {
  if (p.length === 0) return ".";
  let end = p.length - 1;
  while (end > 0 && p[end] === "/") end--;
  let slash = -1;
  for (let i = end; i >= 0; i--) {
    if (p[i] === "/") {
      slash = i;
      break;
    }
  }
  if (slash === -1) return ".";
  if (slash === 0) return "/";
  while (slash > 1 && p[slash - 1] === "/") slash--;
  return p.slice(0, slash);
}

function posixBasename(p: string, suffix?: string): string {
  let end = p.length;
  while (end > 0 && p[end - 1] === "/") end--;
  if (end === 0) return "";
  let start = end - 1;
  while (start > 0 && p[start - 1] !== "/") start--;
  let base = p.slice(start, end);
  if (suffix !== undefined && suffix.length > 0 && suffix.length <= base.length) {
    if (base.endsWith(suffix)) {
      base = base.slice(0, base.length - suffix.length);
    }
  }
  return base;
}

function posixExtname(p: string): string {
  const base = posixBasename(p);
  if (base.length === 0) return "";
  const dot = base.lastIndexOf(".");
  if (dot <= 0) return "";
  if (dot === 1 && base[0] === ".") return "";
  return base.slice(dot);
}

function posixParse(p: string): ParsedPath {
  const root = posixIsAbsolute(p) ? "/" : "";
  const base = posixBasename(p);
  const ext = posixExtname(base);
  const name = ext.length > 0 ? base.slice(0, base.length - ext.length) : base;
  let dir = "";
  if (p.length > 0) {
    let end = p.length - 1;
    while (end >= 0 && p[end] === "/") end--;
    if (end < 0) {
      dir = "/";
    } else {
      let slash = -1;
      for (let i = end; i >= 0; i--) {
        if (p[i] === "/") {
          slash = i;
          break;
        }
      }
      if (slash === 0) dir = "/";
      else if (slash > 0) {
        while (slash > 1 && p[slash - 1] === "/") slash--;
        dir = p.slice(0, slash);
      }
    }
  }
  return { root, dir, base, ext, name };
}

function formatCommon(obj: any, sep: string, win: boolean): string {
  const oDir = typeof obj.dir === "string" ? String(obj.dir) : "";
  const oRoot = typeof obj.root === "string" ? String(obj.root) : "";
  const oExt = typeof obj.ext === "string" ? String(obj.ext) : "";
  const oBase = typeof obj.base === "string" ? String(obj.base) : "";
  const oName = typeof obj.name === "string" ? String(obj.name) : "";
  const dir = oDir !== "" ? oDir : oRoot;
  const ext = oExt.length > 0 && oExt[0] !== "." ? "." + oExt : oExt;
  const base = oBase !== "" ? oBase : oName + ext;
  if (dir === "") return base;
  if (dir === oRoot || dir.endsWith(sep) || (win && dir.endsWith("/"))) {
    return dir + base;
  }
  return dir + sep + base;
}

function posixFormat(obj: FormatInputPathObject | ParsedPath): string {
  return formatCommon(obj, "/", false);
}

function posixRelative(from: string, to: string): string {
  const f = posixResolveArr([from]);
  const t = posixResolveArr([to]);
  if (f === t) return "";
  const fp = f.split("/").filter((s: string) => s.length > 0);
  const tp = t.split("/").filter((s: string) => s.length > 0);
  let common = 0;
  const minLen = Math.min(fp.length, tp.length);
  while (common < minLen && fp[common] === tp[common]) common++;
  const out: string[] = [];
  for (let i = common; i < fp.length; i++) out.push("..");
  for (let i = common; i < tp.length; i++) out.push(tp[i]);
  return out.join("/");
}

function win32SplitDevice(p: string): [string, boolean, string] {
  if (p.length >= 2 && isWinSep(p[0]) && isWinSep(p[1])) {
    let i = 2;
    while (i < p.length && !isWinSep(p[i])) i++;
    if (i < p.length) {
      let j = i + 1;
      while (j < p.length && !isWinSep(p[j])) j++;
      const dev = `\\\\${p.slice(2, i)}\\${p.slice(i + 1, j)}\\`;
      return [dev, true, p.slice(j)];
    }
  }
  if (p.length >= 2 && isAsciiLetter(p.charCodeAt(0)) && p[1] === ":") {
    const abs = p.length >= 3 && isWinSep(p[2]);
    const dev = abs ? p.slice(0, 2) + "\\" : p.slice(0, 2);
    return [dev, abs, p.slice(abs ? 3 : 2)];
  }
  if (p.length >= 1 && isWinSep(p[0])) {
    return ["\\", true, p.slice(1)];
  }
  return ["", false, p];
}

function win32IsAbsolute(p: string): boolean {
  if (p.length === 0) return false;
  if (isWinSep(p[0])) return true;
  if (p.length >= 3 && isAsciiLetter(p.charCodeAt(0)) && p[1] === ":" && isWinSep(p[2])) {
    return true;
  }
  return false;
}

function win32Normalize(p: string): string {
  if (p.length === 0) return ".";
  const [device, abs, tail] = win32SplitDevice(p);
  const trailing = p.length > 0 && isWinSep(p[p.length - 1]);
  const rawParts = tail.replace(/\//g, "\\").split("\\");
  const parts = normalizeParts(rawParts, !abs);
  let out = parts.join("\\");
  if (out.length === 0 && !abs) out = ".";
  if (out.length > 0 && trailing && out !== ".") out += "\\";
  return device + out;
}

function win32JoinArr(paths: string[]): string {
  if (paths.length === 0) return ".";
  let joined = "";
  for (let i = 0; i < paths.length; i++) {
    const arg = paths[i];
    if (arg.length > 0) {
      joined = joined.length === 0 ? arg : `${joined}\\${arg}`;
    }
  }
  if (joined.length === 0) return ".";
  return win32Normalize(joined);
}

function win32ResolveArr(paths: string[]): string {
  let resolvedDevice = "";
  let resolvedTail = "";
  let resolvedAbsolute = false;
  for (let i = paths.length - 1; i >= -1; i--) {
    const p = i >= 0 ? paths[i] : _path.cwd();
    if (p.length === 0) continue;
    const [dev, abs, tail] = win32SplitDevice(p);
    if (resolvedDevice === "" && dev !== "") {
      resolvedDevice = dev;
    } else if (dev !== "" && dev.toLowerCase() !== resolvedDevice.toLowerCase()) {
      continue;
    }
    if (!resolvedAbsolute) {
      resolvedTail = resolvedTail.length === 0 ? tail : `${tail}\\${resolvedTail}`;
      resolvedAbsolute = abs;
    }
    if (resolvedDevice !== "" && resolvedAbsolute) break;
  }
  if (resolvedDevice === "") {
    const [cwdDev] = win32SplitDevice(_path.cwd());
    resolvedDevice = cwdDev;
  }
  const norm = normalizeParts(
    resolvedTail.replace(/\//g, "\\").split("\\"),
    !resolvedAbsolute
  ).join("\\");
  if (resolvedDevice.endsWith("\\")) {
    return resolvedDevice + norm;
  }
  if (resolvedAbsolute) {
    return resolvedDevice + "\\" + norm;
  }
  return (resolvedDevice + norm) || ".";
}

function win32Dirname(p: string): string {
  if (p.length === 0) return ".";
  const [dev, abs, tail] = win32SplitDevice(p);
  const normTail = tail.replace(/\//g, "\\");
  let end = normTail.length - 1;
  while (end >= 0 && normTail[end] === "\\") end--;
  if (end < 0) return dev !== "" ? dev : ".";
  let slash = -1;
  for (let i = end; i >= 0; i--) {
    if (normTail[i] === "\\") {
      slash = i;
      break;
    }
  }
  if (slash === -1) return dev !== "" ? dev : ".";
  while (slash > 0 && normTail[slash - 1] === "\\") slash--;
  if (slash === 0) return dev !== "" ? dev : abs ? "\\" : ".";
  return dev + normTail.slice(0, slash);
}

function win32Basename(p: string, suffix?: string): string {
  const [, , tail] = win32SplitDevice(p);
  const norm = tail.replace(/\//g, "\\");
  let end = norm.length;
  while (end > 0 && norm[end - 1] === "\\") end--;
  if (end === 0) return "";
  let start = end - 1;
  while (start > 0 && norm[start - 1] !== "\\") start--;
  let base = norm.slice(start, end);
  if (suffix !== undefined && suffix.length > 0 && suffix.length <= base.length) {
    if (base.endsWith(suffix)) {
      base = base.slice(0, base.length - suffix.length);
    }
  }
  return base;
}

function win32Extname(p: string): string {
  const base = win32Basename(p);
  if (base.length === 0) return "";
  const dot = base.lastIndexOf(".");
  if (dot <= 0) return "";
  if (dot === 1 && base[0] === ".") return "";
  return base.slice(dot);
}

function win32Parse(p: string): ParsedPath {
  const [dev] = win32SplitDevice(p);
  const base = win32Basename(p);
  const ext = win32Extname(base);
  const name = ext.length > 0 ? base.slice(0, base.length - ext.length) : base;
  const dir = p.length === 0 ? "" : win32Dirname(p);
  return { root: dev, dir: dir === "." && !p.startsWith(".") ? "" : dir, base, ext, name };
}

function win32Format(obj: FormatInputPathObject | ParsedPath): string {
  return formatCommon(obj, "\\", true);
}

function win32Relative(from: string, to: string): string {
  const f = win32ResolveArr([from]);
  const t = win32ResolveArr([to]);
  if (f.toLowerCase() === t.toLowerCase()) return "";
  const [fDev, , fTail] = win32SplitDevice(f);
  const [tDev, , tTail] = win32SplitDevice(t);
  if (fDev.toLowerCase() !== tDev.toLowerCase()) return t;
  const fp = fTail.split("\\").filter((s: string) => s.length > 0);
  const tp = tTail.split("\\").filter((s: string) => s.length > 0);
  let common = 0;
  const minLen = Math.min(fp.length, tp.length);
  while (common < minLen && fp[common].toLowerCase() === tp[common].toLowerCase()) common++;
  const out: string[] = [];
  for (let i = common; i < fp.length; i++) out.push("..");
  for (let i = common; i < tp.length; i++) out.push(tp[i]);
  return out.join("\\");
}

function win32ToNamespacedPath(p: string): string {
  if (p.length === 0) return p;
  const resolved = win32ResolveArr([p]);
  if (resolved.startsWith("\\\\?\\")) return resolved;
  if (resolved.startsWith("\\\\")) {
    return "\\\\?\\UNC\\" + resolved.slice(2);
  }
  if (resolved.length >= 3 && isAsciiLetter(resolved.charCodeAt(0)) && resolved[1] === ":" && resolved[2] === "\\") {
    return "\\\\?\\" + resolved;
  }
  return p;
}

/**
 * Platform-specific path utility implementation supporting either POSIX or Windows path rules.
 */
export class PlatformPath {
  _win: boolean;
  /** Platform-specific path segment separator (`"/"` on POSIX, `"\\"` on Windows). */
  sep: string;
  /** Platform-specific path list delimiter (`":"` on POSIX, `";"` on Windows). */
  delimiter: string;

  /**
   * Creates a new `PlatformPath` instance.
   *
   * @param win - When `true`, uses Windows (`win32`) rules; when `false`, uses POSIX rules.
   */
  constructor(win: boolean) {
    this._win = win;
    this.sep = win ? "\\" : "/";
    this.delimiter = win ? ";" : ":";
  }

  /**
   * Determines whether `p` is an absolute path under this platform's rules.
   *
   * On POSIX, a path is absolute if it begins with `"/"`. On Windows, a path is
   * absolute if it begins with `"/"`, `"\\"`, a UNC prefix (`"\\\\server\\share"`),
   * or a drive letter followed by a separator (e.g. `"C:\\"` or `"C:/"`).
   *
   * @param p - Path string to inspect.
   * @returns `true` if `p` is absolute, otherwise `false` (empty strings return `false`).
   */
  isAbsolute(p: string): boolean {
    return this._win ? win32IsAbsolute(p) : posixIsAbsolute(p);
  }

  /**
   * Normalizes `p`, resolving `"."` and `".."` segments and collapsing redundant separators.
   *
   * Preserves a trailing separator if present on non-empty paths. On Windows, forward
   * slashes are converted to backslashes (`"\\"`).
   *
   * @param p - Path string to normalize.
   * @returns The normalized path string, or `"."` if empty or resolving to the current directory.
   */
  normalize(p: string): string {
    return this._win ? win32Normalize(p) : posixNormalize(p);
  }

  /**
   * Joins path segments with the platform separator and normalizes the resulting path.
   *
   * Zero-length segments are ignored. If the joined result is empty (or no segments are
   * passed), returns `"."`.
   *
   * @param paths - Path segments to join.
   * @returns The joined and normalized path, or `"."` if empty.
   */
  join(...paths: string[]): string {
    return this._win ? win32JoinArr(paths) : posixJoinArr(paths);
  }

  /**
   * Resolves a sequence of paths or path segments into an absolute path.
   *
   * Segments are processed right-to-left, prepending each segment until an absolute
   * path is constructed. If all segments are relative, the current working directory is
   * prepended. Trailing separators are stripped unless the result is the root directory.
   *
   * @param paths - Path segments processed right-to-left until an absolute path is constructed.
   * @returns The resolved absolute path.
   */
  resolve(...paths: string[]): string {
    return this._win ? win32ResolveArr(paths) : posixResolveArr(paths);
  }

  /**
   * Returns the directory name of `p`, excluding trailing separators.
   *
   * Returns `"."` when `p` is empty or contains no path separators, and returns the root
   * (`"/"` or drive root) when `p` is at the filesystem root.
   *
   * @param p - Path string to inspect.
   * @returns The parent directory path, or `"."` if none is present.
   */
  dirname(p: string): string {
    return this._win ? win32Dirname(p) : posixDirname(p);
  }

  /**
   * Returns the last portion of `p`, optionally stripping a matching trailing `suffix`.
   *
   * Trailing directory separators are ignored. Suffix matching is exact and case-sensitive.
   *
   * @param p - Path string to inspect.
   * @param suffix - Optional trailing suffix (e.g. file extension) to remove from the base name.
   * @returns The final path segment, or `""` for empty/root-only paths.
   */
  basename(p: string, suffix?: string): string {
    return this._win ? win32Basename(p, suffix) : posixBasename(p, suffix);
  }

  /**
   * Returns the extension of `p`, from the last occurrence of `"."` in the base name to the end.
   *
   * Returns `""` if there is no `"."` in the base name, or if the only `"."` is the first
   * character of a dotfile (e.g. `".gitignore"`).
   *
   * @param p - Path string to inspect.
   * @returns Extension string including the leading `"."`, or `""` if none exists.
   */
  extname(p: string): string {
    return this._win ? win32Extname(p) : posixExtname(p);
  }

  /**
   * Parses `p` into a {@link ParsedPath} object with `root`, `dir`, `base`, `ext`, and `name`.
   *
   * Trailing directory separators are ignored when extracting `base` and `dir`.
   *
   * @param p - Path string to parse.
   * @returns Parsed path components.
   */
  parse(p: string): ParsedPath {
    return this._win ? win32Parse(p) : posixParse(p);
  }

  /**
   * Formats a path component object back into a path string (the inverse of {@link parse}).
   *
   * Precedence rules:
   * - `obj.dir` is preferred over `obj.root` when both are non-empty.
   * - `obj.base` is preferred over `obj.name` + `obj.ext` when non-empty.
   * - If `obj.ext` lacks a leading `"."`, one is prepended automatically.
   *
   * @param obj - Component object describing the path.
   * @returns Formatted path string.
   */
  format(obj: FormatInputPathObject | ParsedPath): string {
    return this._win ? win32Format(obj) : posixFormat(obj);
  }

  /**
   * Computes the relative path from `from` to `to` based on the current working directory.
   *
   * Both inputs are resolved via {@link resolve} first. On Windows, drive letters and
   * segments are compared case-insensitively, and if `from` and `to` reside on different
   * drives, the resolved `to` path is returned.
   *
   * @param from - Starting path.
   * @param to - Target path.
   * @returns Relative path string, or `""` if both resolve to the same location.
   */
  relative(from: string, to: string): string {
    return this._win ? win32Relative(from, to) : posixRelative(from, to);
  }

  /**
   * On Windows, returns an equivalent namespace-prefixed path (`\\?\...` or `\\?\UNC\...`);
   * on POSIX, returns `p` unchanged.
   *
   * @param p - Path string to convert.
   * @returns Namespace-prefixed path on Windows, or `p` unchanged on POSIX.
   */
  toNamespacedPath(p: string): string {
    return this._win ? win32ToNamespacedPath(p) : p;
  }
}

/** Explicit POSIX {@link PlatformPath} implementation (`sep = "/"`, `delimiter = ":"`). */
export const posix: PlatformPath = new PlatformPath(false);
/** Explicit Windows {@link PlatformPath} implementation (`sep = "\\"`, `delimiter = ";"`). */
export const win32: PlatformPath = new PlatformPath(true);

const isWin: boolean = _path.isWindows();
const current: PlatformPath = isWin ? win32 : posix;

/** Host platform path segment separator (`"\\"` on Windows, `"/"` on POSIX). */
export const sep: string = current.sep;
/** Host platform path list delimiter (`";"` on Windows, `":"` on POSIX). */
export const delimiter: string = current.delimiter;

/**
 * Determines whether `p` is an absolute path using the host platform's rules.
 *
 * Returns `false` for empty strings and relative paths. Use {@link posix.isAbsolute}
 * or {@link win32.isAbsolute} for deterministic cross-platform semantics.
 *
 * @param p - Path string to inspect.
 * @returns `true` if `p` is absolute, otherwise `false`.
 * @example
 * ```ts
 * import { isAbsolute, posix, win32 } from "path";
 *
 * posix.isAbsolute("/usr/bin");     // true
 * win32.isAbsolute("C:\\Windows");  // true
 * isAbsolute("relative/file.ts");   // false
 * ```
 */
export function isAbsolute(p: string): boolean {
  return current.isAbsolute(p);
}

/**
 * Normalizes `p` using the host platform's rules, resolving `"."` and `".."` segments
 * and collapsing repeated separators.
 *
 * Preserves trailing separators. If `p` is empty, returns `"."`.
 *
 * @param p - Path string to normalize.
 * @returns The normalized path string, or `"."` if empty.
 * @example
 * ```ts
 * import { normalize } from "path";
 *
 * normalize("src//lib/../index.ts"); // "src/index.ts" (POSIX) or "src\\index.ts" (Windows)
 * ```
 */
export function normalize(p: string): string {
  return current.normalize(p);
}

/**
 * Joins all given path segments together using the host platform separator and normalizes the result.
 *
 * Empty segments are ignored; returns `"."` if no non-empty segments are provided.
 *
 * @param paths - Path segments to join.
 * @returns The joined and normalized path string.
 * @example
 * ```ts
 * import { join } from "path";
 *
 * join("a", "b", "..", "c.ts"); // "a/c.ts" (POSIX) or "a\\c.ts" (Windows)
 * ```
 */
export function join(...paths: string[]): string {
  return isWin ? win32JoinArr(paths) : posixJoinArr(paths);
}

/**
 * Resolves a sequence of paths or path segments into an absolute path using the current working directory.
 *
 * Processes arguments right-to-left until an absolute path is built; if no argument is
 * absolute, prepends the process's current working directory.
 *
 * @param paths - Path segments to resolve right-to-left.
 * @returns The resolved absolute path string.
 * @example
 * ```ts
 * import { resolve } from "path";
 *
 * const abs = resolve("src", "../dist", "app.js");
 * ```
 */
export function resolve(...paths: string[]): string {
  return isWin ? win32ResolveArr(paths) : posixResolveArr(paths);
}

/**
 * Returns the directory name of `p`, excluding trailing path separators.
 *
 * Returns `"."` if `p` has no directory separator, or the root path if `p` is at the root.
 *
 * @param p - Path string to inspect.
 * @returns The parent directory path, or `"."` if none exists.
 * @example
 * ```ts
 * import { dirname } from "path";
 *
 * dirname("/var/log/app.log"); // "/var/log"
 * dirname("file.txt");         // "."
 * ```
 */
export function dirname(p: string): string {
  return current.dirname(p);
}

/**
 * Returns the last portion of `p`, optionally stripping a matching trailing `suffix`.
 *
 * Trailing separators are ignored, and `suffix` matching is exact and case-sensitive.
 *
 * @param p - Path string to inspect.
 * @param suffix - Optional trailing suffix (e.g. file extension) to strip.
 * @returns The final path segment.
 * @example
 * ```ts
 * import { basename } from "path";
 *
 * basename("/dir/report.pdf");         // "report.pdf"
 * basename("/dir/report.pdf", ".pdf"); // "report"
 * ```
 */
export function basename(p: string, suffix?: string): string {
  return current.basename(p, suffix);
}

/**
 * Returns the extension of `p`, from the last `"."` in the base name to the end of the string.
 *
 * Returns `""` when the base name contains no `"."` or starts with a single leading `"."`
 * (such as `".env"`).
 *
 * @param p - Path string to inspect.
 * @returns The extension including the leading `"."`, or `""` if none exists.
 * @example
 * ```ts
 * import { extname } from "path";
 *
 * extname("archive.tar.gz"); // ".gz"
 * extname(".gitignore");     // ""
 * ```
 */
export function extname(p: string): string {
  return current.extname(p);
}

/**
 * Parses `p` into its component parts (`root`, `dir`, `base`, `ext`, `name`).
 *
 * @param p - Path string to parse.
 * @returns A {@link ParsedPath} object.
 * @example
 * ```ts
 * import { parse } from "path";
 *
 * const info = parse("/home/user/file.txt");
 * // { root: "/", dir: "/home/user", base: "file.txt", ext: ".txt", name: "file" }
 * ```
 */
export function parse(p: string): ParsedPath {
  return current.parse(p);
}

/**
 * Returns a path string constructed from a path component object (the inverse of {@link parse}).
 *
 * `obj.dir` takes precedence over `obj.root`, and `obj.base` takes precedence over
 * `obj.name` + `obj.ext`. A leading `"."` is added to `obj.ext` automatically if omitted.
 *
 * @param obj - Component object describing the path.
 * @returns The formatted path string.
 * @example
 * ```ts
 * import { format } from "path";
 *
 * format({ dir: "/home/user", name: "report", ext: ".md" });
 * // "/home/user/report.md" (POSIX) or "/home/user\\report.md" (Windows)
 * ```
 */
export function format(obj: FormatInputPathObject | ParsedPath): string {
  return current.format(obj);
}

/**
 * Computes the relative path from `from` to `to` based on the current working directory.
 *
 * Both paths are resolved before computing the relative steps. Returns `""` if both
 * arguments resolve to the same path.
 *
 * @param from - Starting path.
 * @param to - Target path.
 * @returns The relative path string, or `""` if both resolve to the same path.
 * @example
 * ```ts
 * import { relative } from "path";
 *
 * relative("/data/project/src", "/data/project/dist/app.js");
 * // "../dist/app.js" (POSIX) or "..\\dist\\app.js" (Windows)
 * ```
 */
export function relative(from: string, to: string): string {
  return current.relative(from, to);
}

/**
 * On Windows, returns an equivalent extended-length namespace-prefixed path
 * (`\\\\?\\...` or `\\\\?\\UNC\\...`); on POSIX, returns `p` without modification.
 *
 * @param p - Path string to convert.
 * @returns Namespace-prefixed path on Windows, or `p` unchanged on POSIX.
 * @example
 * ```ts
 * import { win32 } from "path";
 *
 * win32.toNamespacedPath("C:\\Users\\alice\\file.txt");
 * // "\\\\?\\C:\\Users\\alice\\file.txt"
 * ```
 */
export function toNamespacedPath(p: string): string {
  return current.toNamespacedPath(p);
}

class DefaultPath extends PlatformPath {
  readonly posix: PlatformPath = posix;
  readonly win32: PlatformPath = win32;
  constructor() {
    super(isWin);
  }
}

/** Default export providing host-platform path helpers plus `.posix` and `.win32` namespaces. */
export default new DefaultPath();
