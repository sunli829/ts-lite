import * as _path from "host:tsl_std_path";

export interface ParsedPath {
  root: string;
  dir: string;
  base: string;
  ext: string;
  name: string;
}

export interface FormatInputPathObject {
  dir?: string;
  root?: string;
  base?: string;
  name?: string;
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

export class PlatformPath {
  _win: boolean;
  sep: string;
  delimiter: string;

  constructor(win: boolean) {
    this._win = win;
    this.sep = win ? "\\" : "/";
    this.delimiter = win ? ";" : ":";
  }

  isAbsolute(p: string): boolean {
    return this._win ? win32IsAbsolute(p) : posixIsAbsolute(p);
  }

  normalize(p: string): string {
    return this._win ? win32Normalize(p) : posixNormalize(p);
  }

  join(...paths: string[]): string {
    return this._win ? win32JoinArr(paths) : posixJoinArr(paths);
  }

  resolve(...paths: string[]): string {
    return this._win ? win32ResolveArr(paths) : posixResolveArr(paths);
  }

  dirname(p: string): string {
    return this._win ? win32Dirname(p) : posixDirname(p);
  }

  basename(p: string, suffix?: string): string {
    return this._win ? win32Basename(p, suffix) : posixBasename(p, suffix);
  }

  extname(p: string): string {
    return this._win ? win32Extname(p) : posixExtname(p);
  }

  parse(p: string): ParsedPath {
    return this._win ? win32Parse(p) : posixParse(p);
  }

  format(obj: FormatInputPathObject | ParsedPath): string {
    return this._win ? win32Format(obj) : posixFormat(obj);
  }

  relative(from: string, to: string): string {
    return this._win ? win32Relative(from, to) : posixRelative(from, to);
  }

  toNamespacedPath(p: string): string {
    return this._win ? win32ToNamespacedPath(p) : p;
  }
}

export const posix: PlatformPath = new PlatformPath(false);
export const win32: PlatformPath = new PlatformPath(true);

const isWin: boolean = _path.isWindows();
const current: PlatformPath = isWin ? win32 : posix;

export const sep: string = current.sep;
export const delimiter: string = current.delimiter;

export function isAbsolute(p: string): boolean {
  return current.isAbsolute(p);
}

export function normalize(p: string): string {
  return current.normalize(p);
}

export function join(...paths: string[]): string {
  return isWin ? win32JoinArr(paths) : posixJoinArr(paths);
}

export function resolve(...paths: string[]): string {
  return isWin ? win32ResolveArr(paths) : posixResolveArr(paths);
}

export function dirname(p: string): string {
  return current.dirname(p);
}

export function basename(p: string, suffix?: string): string {
  return current.basename(p, suffix);
}

export function extname(p: string): string {
  return current.extname(p);
}

export function parse(p: string): ParsedPath {
  return current.parse(p);
}

export function format(obj: FormatInputPathObject | ParsedPath): string {
  return current.format(obj);
}

export function relative(from: string, to: string): string {
  return current.relative(from, to);
}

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

export default new DefaultPath();
