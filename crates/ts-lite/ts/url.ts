/**
 * WHATWG- and Node.js-compatible URL parsing, manipulation, and query parameter utilities.
 *
 * Provides {@link URL} and {@link URLSearchParams}, along with IDNA domain conversion
 * ({@link domainToASCII}, {@link domainToUnicode}) and `file://` path helpers
 * ({@link fileURLToPath}, {@link pathToFileURL}).
 *
 * @example
 * ```ts
 * import { URL, URLSearchParams } from "url";
 *
 * const url = new URL("/search?q=ts-lite", "https://example.com");
 * url.searchParams.append("page", "1");
 * console.log(url.href); // "https://example.com/search?q=ts-lite&page=1"
 * ```
 *
 * @module
 */
import * as _core from "native:core";

function encodeFormComponent(str: string): string {
  const bytes = _core.strToBytes(str, "utf8");
  const hex = "0123456789ABCDEF";
  let out = "";
  for (let i: i32 = 0; i < bytes.length; i++) {
    const b = f64(bytes[i]);
    if (b === 0x20) {
      out += "+";
    } else if (
      (b >= 0x41 && b <= 0x5a) ||
      (b >= 0x61 && b <= 0x7a) ||
      (b >= 0x30 && b <= 0x39) ||
      b === 0x2a ||
      b === 0x2d ||
      b === 0x2e ||
      b === 0x5f
    ) {
      out += String.fromCharCode(b);
    } else {
      out += "%" + hex[i32(Math.trunc(b / 16))] + hex[i32(b % 16)];
    }
  }
  return out;
}

function hexDigit(ch: number): number {
  if (ch >= 48 && ch <= 57) return ch - 48;
  if (ch >= 65 && ch <= 70) return ch - 55;
  if (ch >= 97 && ch <= 102) return ch - 87;
  return -1;
}

function decodeFormComponent(str: string): string {
  const bytes: u8[] = [];
  let i = 0;
  while (i < str.length) {
    const ch = str.charCodeAt(i);
    if (ch === 43) {
      bytes.push(u8(32));
      i++;
    } else if (ch === 37 && i + 2 < str.length) {
      const hi = hexDigit(str.charCodeAt(i + 1));
      const lo = hexDigit(str.charCodeAt(i + 2));
      if (hi >= 0 && lo >= 0) {
        bytes.push(u8(hi * 16 + lo));
        i += 3;
        continue;
      }
      bytes.push(u8(37));
      i++;
    } else {
      const sub = _core.strToBytes(str[i], "utf8");
      for (let j: i32 = 0; j < sub.length; j++) {
        bytes.push(sub[j]);
      }
      i++;
    }
  }
  return _core.bytesToStr(bytes, "utf8");
}

/**
 * Mutable collection of URL query string key-value pairs (`application/x-www-form-urlencoded`).
 *
 * Preserves insertion order and supports duplicate keys. When accessed via
 * {@link URL.searchParams}, mutations automatically keep the parent URL's `search`
 * string synchronized.
 *
 * @example
 * ```ts
 * const params = new URLSearchParams("a=1&b=2");
 * params.append("a", "3");
 * params.toString(); // "a=1&b=2&a=3"
 * ```
 */
export class URLSearchParams {
  _pairs: [string, string][];
  _onChange: (() => void) | null;

  /**
   * Creates a new `URLSearchParams` instance.
   *
   * @param init - Optional initial query string (leading `?` allowed), array of `[name, value]`
   *   tuples, plain key-value record, or another `URLSearchParams` instance to copy.
   */
  constructor(
    init?: string | [string, string][] | Record<string, string> | URLSearchParams
  ) {
    this._pairs = [];
    this._onChange = null;
    if (init === undefined) return;
    if (typeof init === "string") {
      this._parse(init);
    } else if (init instanceof URLSearchParams) {
      for (let i = 0; i < init._pairs.length; i++) {
        this._pairs.push([init._pairs[i][0], init._pairs[i][1]]);
      }
    } else if (Array.isArray(init)) {
      for (let i = 0; i < init.length; i++) {
        const pair = init[i];
        this._pairs.push([String(pair[0]), String(pair[1])]);
      }
    } else {
      const rec: any = init;
      const ks = Object.keys(rec);
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i];
        this._pairs.push([k, String(rec[k])]);
      }
    }
  }

  /** @internal */
  _parse(query: string): void {
    this._pairs = [];
    let s = query;
    if (s.startsWith("?")) s = s.slice(1);
    if (s.length === 0) return;
    const parts = s.split("&");
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      if (part.length === 0) continue;
      const eq = part.indexOf("=");
      if (eq === -1) {
        this._pairs.push([decodeFormComponent(part), ""]);
      } else {
        this._pairs.push([
          decodeFormComponent(part.slice(0, eq)),
          decodeFormComponent(part.slice(eq + 1)),
        ]);
      }
    }
  }

  private _notify(): void {
    if (this._onChange !== null) {
      this._onChange();
    }
  }

  /** Total number of query parameter entries (including duplicate keys). */
  get size(): number {
    return f64(this._pairs.length);
  }

  /**
   * Appends a new `name`/`value` pair without replacing existing entries with the same name.
   *
   * @param name - Parameter name.
   * @param value - Parameter value.
   */
  append(name: string, value: string): void {
    this._pairs.push([name, value]);
    this._notify();
  }

  /**
   * Deletes all entries matching `name`, or only those also matching `value` when provided.
   *
   * @param name - Parameter name to remove.
   * @param value - Optional value filter; when given, only pairs with both matching name and value are removed.
   */
  delete(name: string, value?: string): void {
    const next: [string, string][] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      const p = this._pairs[i];
      const matchName = p[0] === name;
      const matchVal = value === undefined || p[1] === value;
      if (!(matchName && matchVal)) {
        next.push(p);
      }
    }
    this._pairs = next;
    this._notify();
  }

  /**
   * Returns the first value associated with `name`, or `null` if not present.
   *
   * @param name - Parameter name to look up.
   * @returns The first matching value, or `null`.
   */
  get(name: string): string | null {
    for (let i = 0; i < this._pairs.length; i++) {
      if (this._pairs[i][0] === name) {
        return this._pairs[i][1];
      }
    }
    return null;
  }

  /**
   * Returns all values associated with `name` in insertion order.
   *
   * @param name - Parameter name to look up.
   * @returns An array of matching values (empty if none exist).
   */
  getAll(name: string): string[] {
    const out: string[] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      if (this._pairs[i][0] === name) {
        out.push(this._pairs[i][1]);
      }
    }
    return out;
  }

  /**
   * Checks whether an entry with `name` (and optionally `value`) exists.
   *
   * @param name - Parameter name to check.
   * @param value - Optional value that must also match.
   * @returns `true` if a matching entry exists; otherwise `false`.
   */
  has(name: string, value?: string): boolean {
    for (let i = 0; i < this._pairs.length; i++) {
      if (this._pairs[i][0] === name) {
        if (value === undefined || this._pairs[i][1] === value) {
          return true;
        }
      }
    }
    return false;
  }

  /**
   * Sets the value associated with `name` to `value`, removing any duplicate entries for `name`.
   *
   * If `name` already exists, the first occurrence is updated in place; otherwise a new pair is appended.
   *
   * @param name - Parameter name.
   * @param value - Parameter value.
   */
  set(name: string, value: string): void {
    let found = false;
    const next: [string, string][] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      const p = this._pairs[i];
      if (p[0] === name) {
        if (!found) {
          next.push([name, value]);
          found = true;
        }
      } else {
        next.push(p);
      }
    }
    if (!found) {
      next.push([name, value]);
    }
    this._pairs = next;
    this._notify();
  }

  /**
   * Sorts all key-value pairs in place stably by parameter name (UTF-16 code unit order).
   */
  sort(): void {
    // Stable sort by UTF-16 code units of key (WHATWG spec).
    const n = this._pairs.length;
    for (let i = 1; i < n; i++) {
      const cur = this._pairs[i];
      let j = i - 1;
      while (j >= 0 && this._pairs[j][0] > cur[0]) {
        this._pairs[j + 1] = this._pairs[j];
        j--;
      }
      this._pairs[j + 1] = cur;
    }
    this._notify();
  }

  /**
   * Returns all parameter names in insertion order.
   *
   * @returns An array of parameter names.
   */
  keys(): string[] {
    const out: string[] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      out.push(this._pairs[i][0]);
    }
    return out;
  }

  /**
   * Returns all parameter values in insertion order.
   *
   * @returns An array of parameter values.
   */
  values(): string[] {
    const out: string[] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      out.push(this._pairs[i][1]);
    }
    return out;
  }

  /**
   * Returns all `[name, value]` pairs in insertion order.
   *
   * @returns An array of `[name, value]` tuples.
   */
  entries(): [string, string][] {
    const out: [string, string][] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      out.push([this._pairs[i][0], this._pairs[i][1]]);
    }
    return out;
  }

  /**
   * Invokes `cb` once for each `(value, key, parent)` entry in insertion order.
   *
   * @param cb - Callback executed for each query parameter.
   */
  forEach(cb: (value: string, key: string, parent: URLSearchParams) => void): void {
    for (let i = 0; i < this._pairs.length; i++) {
      cb(this._pairs[i][1], this._pairs[i][0], this);
    }
  }

  /**
   * Serializes the query parameters to an `application/x-www-form-urlencoded` string
   * (without a leading `?`).
   *
   * @returns The serialized query string.
   */
  toString(): string {
    const out: string[] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      out.push(
        `${encodeFormComponent(this._pairs[i][0])}=${encodeFormComponent(this._pairs[i][1])}`
      );
    }
    return out.join("&");
  }
}

function defaultPort(protocol: string): string {
  if (protocol === "http:" || protocol === "ws:") return "80";
  if (protocol === "https:" || protocol === "wss:") return "443";
  if (protocol === "ftp:") return "21";
  return "";
}

function isSpecialScheme(protocol: string): boolean {
  return (
    protocol === "http:" ||
    protocol === "https:" ||
    protocol === "ws:" ||
    protocol === "wss:" ||
    protocol === "ftp:" ||
    protocol === "file:"
  );
}

function normalizePath(path: string): string {
  const leadingSlash = path.startsWith("/");
  const trailingSlash = path.endsWith("/") && path.length > 1;
  const segments = path.split("/");
  const stack: string[] = [];
  for (let i = 0; i < segments.length; i++) {
    const seg = segments[i];
    if (seg === "" || seg === ".") {
      continue;
    }
    if (seg === "..") {
      if (stack.length > 0) {
        stack.pop();
      }
    } else {
      stack.push(seg);
    }
  }
  let res = (leadingSlash ? "/" : "") + stack.join("/");
  if (trailingSlash && !res.endsWith("/")) {
    res += "/";
  }
  if (res === "" && leadingSlash) return "/";
  return res;
}

function findSchemeEnd(s: string): number {
  if (s.length === 0) return -1;
  const c0 = s.charCodeAt(0);
  const isAlpha0 = (c0 >= 65 && c0 <= 90) || (c0 >= 97 && c0 <= 122);
  if (!isAlpha0) return -1;
  for (let i = 1; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c === 58) return i; // ':'
    const ok =
      (c >= 65 && c <= 90) ||
      (c >= 97 && c <= 122) ||
      (c >= 48 && c <= 57) ||
      c === 43 ||
      c === 45 ||
      c === 46;
    if (!ok) return -1;
  }
  return -1;
}

/**
 * WHATWG-compatible parsed URL representation with live component getters and setters.
 *
 * Supports parsing absolute URLs as well as resolving relative URLs against a base URL.
 *
 * @example
 * ```ts
 * const u = new URL("https://example.com:8080/api/v1?debug=1#top");
 * u.hostname; // "example.com"
 * u.port;     // "8080"
 * u.pathname; // "/api/v1"
 * ```
 */
export class URL {
  _protocol: string = "";
  _username: string = "";
  _password: string = "";
  _hostname: string = "";
  _port: string = "";
  _pathname: string = "";
  _search: string = "";
  _hash: string = "";
  _hasAuthority: boolean = false;
  /** Live {@link URLSearchParams} view synchronized with this URL's query string. */
  readonly searchParams: URLSearchParams;

  /**
   * Parses `input` as a URL, optionally resolving it against `base`.
   *
   * @param input - Absolute or relative URL string.
   * @param base - Optional base URL string or `URL` instance used when `input` is relative.
   * @throws {TypeError} If `input` (or `base`) cannot be parsed as a valid URL.
   */
  constructor(input: string, base?: string | URL) {
    this.searchParams = new URLSearchParams();
    this.searchParams._onChange = () => {
      const q = this.searchParams.toString();
      this._search = q.length > 0 ? `?${q}` : "";
    };
    this._parseUrl(input, base);
  }

  /**
   * Returns `true` if `input` (with optional `base`) is a valid URL.
   *
   * @param input - URL string to validate.
   * @param base - Optional base URL string or `URL` instance.
   * @returns `true` if parsing succeeds; otherwise `false`.
   */
  static canParse(input: string, base?: string | URL): boolean {
    try {
      new URL(input, base);
      return true;
    } catch {
      return false;
    }
  }

  /**
   * Parses `input` (with optional `base`) into a `URL`, returning `null` instead of throwing on failure.
   *
   * @param input - URL string to parse.
   * @param base - Optional base URL string or `URL` instance.
   * @returns The parsed `URL`, or `null` if invalid.
   */
  static parse(input: string, base?: string | URL): URL | null {
    try {
      return new URL(input, base);
    } catch {
      return null;
    }
  }

  private _parseUrl(rawInput: string, base?: string | URL): void {
    const baseStr =
      base === undefined ? "" : base instanceof URL ? base.href : base;
    const parts = _core.parseUrl(rawInput.trim(), baseStr);
    this._protocol = parts[0];
    this._username = parts[1];
    this._password = parts[2];
    this._hostname = parts[3];
    this._port = parts[4];
    this._pathname = parts[5];
    this._search = parts[6];
    this._hash = parts[7];
    this._hasAuthority = parts[8] === "1";
    this.searchParams._parse(this._search);
  }

  private _parseAuthority(authority: string): void {
    this._username = "";
    this._password = "";
    let hostport = authority;
    const atIdx = authority.lastIndexOf("@");
    if (atIdx !== -1) {
      const userinfo = authority.slice(0, atIdx);
      hostport = authority.slice(atIdx + 1);
      const colonIdx = userinfo.indexOf(":");
      if (colonIdx === -1) {
        this._username = userinfo;
      } else {
        this._username = userinfo.slice(0, colonIdx);
        this._password = userinfo.slice(colonIdx + 1);
      }
    }
    if (hostport.startsWith("[")) {
      const close = hostport.indexOf("]");
      if (close === -1) {
        throw new TypeError(`Invalid URL authority: ${authority}`);
      }
      this._hostname = hostport.slice(0, close + 1).toLowerCase();
      const after = hostport.slice(close + 1);
      if (after.startsWith(":")) {
        this._setPortRaw(after.slice(1));
      } else if (after.length > 0) {
        throw new TypeError(`Invalid URL authority: ${authority}`);
      } else {
        this._port = "";
      }
    } else {
      const colonIdx = hostport.lastIndexOf(":");
      if (colonIdx !== -1) {
        this._hostname = hostport.slice(0, colonIdx).toLowerCase();
        this._setPortRaw(hostport.slice(colonIdx + 1));
      } else {
        this._hostname = hostport.toLowerCase();
        this._port = "";
      }
    }
  }

  private _setPortRaw(p: string): void {
    if (p === "") {
      this._port = "";
      return;
    }
    for (let i = 0; i < p.length; i++) {
      const c = p.charCodeAt(i);
      if (c < 48 || c > 57) {
        throw new TypeError(`Invalid URL port: ${p}`);
      }
    }
    const n = Number(p);
    if (n > 65535) {
      throw new TypeError(`Invalid URL port: ${p}`);
    }
    const clean = String(n);
    this._port = clean === defaultPort(this._protocol) ? "" : clean;
  }

  private _resolveRelative(input: string, base: URL): void {
    this._protocol = base._protocol;
    this._hasAuthority = base._hasAuthority;
    this._username = base._username;
    this._password = base._password;
    this._hostname = base._hostname;
    this._port = base._port;

    if (input === "") {
      this._pathname = base._pathname;
      this._search = base._search;
      this._hash = "";
      return;
    }
    if (input.startsWith("//")) {
      this._parseUrl(`${base._protocol}${input}`);
      return;
    }
    if (input.startsWith("#")) {
      this._pathname = base._pathname;
      this._search = base._search;
      this._hash = input === "#" ? "" : input;
      return;
    }

    let rest = input;
    const hashIdx = rest.indexOf("#");
    if (hashIdx !== -1) {
      const h = rest.slice(hashIdx);
      this._hash = h === "#" ? "" : h;
      rest = rest.slice(0, hashIdx);
    } else {
      this._hash = "";
    }

    const queryIdx = rest.indexOf("?");
    if (queryIdx !== -1) {
      const q = rest.slice(queryIdx);
      this._search = q === "?" ? "" : q;
      rest = rest.slice(0, queryIdx);
    } else {
      this._search = "";
    }

    if (rest === "") {
      this._pathname = base._pathname;
      return;
    }
    if (rest.startsWith("/")) {
      this._pathname = normalizePath(rest);
    } else {
      const lastSlash = base._pathname.lastIndexOf("/");
      const baseDir =
        lastSlash === -1 ? "/" : base._pathname.slice(0, lastSlash + 1);
      this._pathname = normalizePath(baseDir + rest);
    }
  }

  /** Scheme portion of the URL including the trailing colon (e.g. `"https:"`). */
  get protocol(): string {
    return this._protocol;
  }
  set protocol(v: string) {
    const clean = v.endsWith(":") ? v.toLowerCase() : `${v.toLowerCase()}:`;
    this._protocol = clean;
    if (this._port === defaultPort(this._protocol)) {
      this._port = "";
    }
  }

  /** Username component of the URL authority, or `""` if none is present. */
  get username(): string {
    return this._username;
  }
  set username(v: string) {
    this._username = v;
  }

  /** Password component of the URL authority, or `""` if none is present. */
  get password(): string {
    return this._password;
  }
  set password(v: string) {
    this._password = v;
  }

  /** Lowercased host name without port (e.g. `"example.com"` or `"[::1]"`). */
  get hostname(): string {
    return this._hostname;
  }
  set hostname(v: string) {
    this._hostname = v.toLowerCase();
  }

  /** Explicit port number as a decimal string, or `""` when using the protocol default. */
  get port(): string {
    return this._port;
  }
  set port(v: string) {
    this._setPortRaw(v);
  }

  /** Host name combined with `:port` when an explicit port is set. */
  get host(): string {
    return this._port !== ""
      ? `${this._hostname}:${this._port}`
      : this._hostname;
  }
  set host(v: string) {
    const colon = v.lastIndexOf(":");
    if (colon !== -1 && !v.endsWith("]")) {
      this._hostname = v.slice(0, colon).toLowerCase();
      this._setPortRaw(v.slice(colon + 1));
    } else {
      this._hostname = v.toLowerCase();
      this._port = "";
    }
  }

  /**
   * Read-only serialized origin of the URL (`"protocol//host"` for HTTP/WS/FTP schemes,
   * or `"null"` for opaque origins).
   */
  get origin(): string {
    if (
      this._protocol === "http:" ||
      this._protocol === "https:" ||
      this._protocol === "ws:" ||
      this._protocol === "wss:" ||
      this._protocol === "ftp:"
    ) {
      return `${this._protocol}//${this.host}`;
    }
    return "null";
  }

  /** Path component of the URL (normalized for special schemes). */
  get pathname(): string {
    return this._pathname;
  }
  set pathname(v: string) {
    if (isSpecialScheme(this._protocol)) {
      this._pathname = v.startsWith("/") ? normalizePath(v) : normalizePath("/" + v);
    } else {
      this._pathname = v;
    }
  }

  /** Query string including leading `?`, or `""` when empty. Updating re-parses {@link searchParams}. */
  get search(): string {
    return this._search;
  }
  set search(v: string) {
    if (v === "" || v === "?") {
      this._search = "";
      this.searchParams._parse("");
    } else {
      this._search = v.startsWith("?") ? v : `?${v}`;
      this.searchParams._parse(this._search);
    }
  }

  /** Fragment identifier including leading `#`, or `""` when empty. */
  get hash(): string {
    return this._hash;
  }
  set hash(v: string) {
    if (v === "" || v === "#") {
      this._hash = "";
    } else {
      this._hash = v.startsWith("#") ? v : `#${v}`;
    }
  }

  /** Complete serialized URL string. Setting `href` re-parses the entire URL. */
  get href(): string {
    let out = this._protocol;
    if (this._hasAuthority) {
      out += "//";
      if (this._username !== "" || this._password !== "") {
        out += this._username;
        if (this._password !== "") {
          out += `:${this._password}`;
        }
        out += "@";
      }
      out += this.host;
    }
    out += this._pathname;
    out += this._search;
    out += this._hash;
    return out;
  }
  set href(v: string) {
    this._parseUrl(v);
  }

  /**
   * Returns the serialized URL string (equivalent to {@link href}).
   *
   * @returns The full URL string.
   */
  toString(): string {
    return this.href;
  }

  /**
   * Returns the serialized URL string for `JSON.stringify` (equivalent to {@link href}).
   *
   * @returns The full URL string.
   */
  toJSON(): string {
    return this.href;
  }
}

/**
 * Converts an internationalized Unicode domain name to its ASCII (Punycode) representation.
 *
 * @param domain - Unicode domain name to convert.
 * @returns The ASCII representation of `domain`.
 */
export function domainToASCII(domain: string): string {
  return _core.domainToAscii(domain);
}

/**
 * Converts an ASCII (Punycode) domain name to its Unicode representation.
 *
 * @param domain - ASCII domain name to convert.
 * @returns The Unicode representation of `domain`.
 */
export function domainToUnicode(domain: string): string {
  return _core.domainToUnicode(domain);
}

/**
 * Converts a `file://` URL string or {@link URL} instance into a platform filesystem path.
 *
 * @param url - File URL string or `URL` object.
 * @returns The resolved local filesystem path.
 */
export function fileURLToPath(url: string | URL): string {
  const s = url instanceof URL ? url.href : url;
  return _core.fileUrlToPath(s);
}

/**
 * Converts a local filesystem path into a `file://` {@link URL} instance.
 *
 * @param filepath - Local filesystem path.
 * @returns A `URL` representing the file path.
 */
export function pathToFileURL(filepath: string): URL {
  return new URL(_core.pathToFileUrl(filepath));
}

/**
 * Resolves a target URL `to` relative to a base URL `from`.
 *
 * @param from - Base URL string.
 * @param to - Target (possibly relative) URL string.
 * @returns The resolved absolute URL string.
 */
export function resolve(from: string, to: string): string {
  return new URL(to, from).href;
}

/**
 * Formats a {@link URL} object as its serialized string representation.
 *
 * @param urlObject - `URL` instance to serialize.
 * @returns The serialized URL string.
 */
export function format(urlObject: URL): string {
  return urlObject.href;
}

/** Default export exposing {@link URL}, {@link URLSearchParams}, and URL helper functions. */
export default {
  URL,
  URLSearchParams,
  domainToASCII,
  domainToUnicode,
  fileURLToPath,
  pathToFileURL,
  resolve,
  format,
};
