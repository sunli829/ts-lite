import * as _core from "host:tsl_std_core";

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

export class URLSearchParams {
  _pairs: [string, string][];
  _onChange: (() => void) | null;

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

  _notify(): void {
    if (this._onChange !== null) {
      this._onChange();
    }
  }

  get size(): number {
    return f64(this._pairs.length);
  }

  append(name: string, value: string): void {
    this._pairs.push([name, value]);
    this._notify();
  }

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

  get(name: string): string | null {
    for (let i = 0; i < this._pairs.length; i++) {
      if (this._pairs[i][0] === name) {
        return this._pairs[i][1];
      }
    }
    return null;
  }

  getAll(name: string): string[] {
    const out: string[] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      if (this._pairs[i][0] === name) {
        out.push(this._pairs[i][1]);
      }
    }
    return out;
  }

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

  keys(): string[] {
    const out: string[] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      out.push(this._pairs[i][0]);
    }
    return out;
  }

  values(): string[] {
    const out: string[] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      out.push(this._pairs[i][1]);
    }
    return out;
  }

  entries(): [string, string][] {
    const out: [string, string][] = [];
    for (let i = 0; i < this._pairs.length; i++) {
      out.push([this._pairs[i][0], this._pairs[i][1]]);
    }
    return out;
  }

  forEach(cb: (value: string, key: string, parent: URLSearchParams) => void): void {
    for (let i = 0; i < this._pairs.length; i++) {
      cb(this._pairs[i][1], this._pairs[i][0], this);
    }
  }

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
  readonly searchParams: URLSearchParams;

  constructor(input: string, base?: string | URL) {
    this.searchParams = new URLSearchParams();
    this.searchParams._onChange = () => {
      const q = this.searchParams.toString();
      this._search = q.length > 0 ? `?${q}` : "";
    };
    this._parseUrl(input, base);
  }

  static canParse(input: string, base?: string | URL): boolean {
    try {
      new URL(input, base);
      return true;
    } catch {
      return false;
    }
  }

  static parse(input: string, base?: string | URL): URL | null {
    try {
      return new URL(input, base);
    } catch {
      return null;
    }
  }

  _parseUrl(rawInput: string, base?: string | URL): void {
    const input = rawInput.trim();
    let baseUrl: URL | null = null;
    if (base !== undefined) {
      baseUrl = base instanceof URL ? base : new URL(base);
    }

    const schemeEnd = findSchemeEnd(input);
    if (schemeEnd === -1) {
      if (baseUrl === null) {
        throw new TypeError(`Invalid URL: ${rawInput}`);
      }
      this._resolveRelative(input, baseUrl);
      this.searchParams._parse(this._search);
      return;
    }

    this._protocol = input.slice(0, schemeEnd + 1).toLowerCase();
    let rest = input.slice(schemeEnd + 1);

    // Hash
    const hashIdx = rest.indexOf("#");
    if (hashIdx !== -1) {
      const h = rest.slice(hashIdx);
      this._hash = h === "#" ? "" : h;
      rest = rest.slice(0, hashIdx);
    } else {
      this._hash = "";
    }

    // Query
    const queryIdx = rest.indexOf("?");
    if (queryIdx !== -1) {
      const q = rest.slice(queryIdx);
      this._search = q === "?" ? "" : q;
      rest = rest.slice(0, queryIdx);
    } else {
      this._search = "";
    }

    if (rest.startsWith("//")) {
      this._hasAuthority = true;
      rest = rest.slice(2);
      const slashIdx = rest.indexOf("/");
      const authority = slashIdx === -1 ? rest : rest.slice(0, slashIdx);
      const rawPath = slashIdx === -1 ? "" : rest.slice(slashIdx);
      this._parseAuthority(authority);
      if (isSpecialScheme(this._protocol)) {
        this._pathname = rawPath === "" ? "/" : normalizePath(rawPath);
      } else {
        this._pathname = rawPath;
      }
    } else {
      this._hasAuthority = false;
      this._username = "";
      this._password = "";
      this._hostname = "";
      this._port = "";
      this._pathname = rest;
    }

    this.searchParams._parse(this._search);
  }

  _parseAuthority(authority: string): void {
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

  _setPortRaw(p: string): void {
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

  _resolveRelative(input: string, base: URL): void {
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

  get username(): string {
    return this._username;
  }
  set username(v: string) {
    this._username = v;
  }

  get password(): string {
    return this._password;
  }
  set password(v: string) {
    this._password = v;
  }

  get hostname(): string {
    return this._hostname;
  }
  set hostname(v: string) {
    this._hostname = v.toLowerCase();
  }

  get port(): string {
    return this._port;
  }
  set port(v: string) {
    this._setPortRaw(v);
  }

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

  toString(): string {
    return this.href;
  }

  toJSON(): string {
    return this.href;
  }
}

export function fileURLToPath(url: string | URL): string {
  const s = url instanceof URL ? url.href : url;
  return _core.fileUrlToPath(s);
}

export function pathToFileURL(filepath: string): URL {
  return new URL(_core.pathToFileUrl(filepath));
}

export function resolve(from: string, to: string): string {
  return new URL(to, from).href;
}

export function format(urlObject: URL): string {
  return urlObject.href;
}

export default {
  URL,
  URLSearchParams,
  fileURLToPath,
  pathToFileURL,
  resolve,
  format,
};
