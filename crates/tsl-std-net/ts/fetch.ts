// Strongly-typed Fetch API + AbortController / AbortSignal backed by Hyper + Rustls.

import { Buffer } from "node:buffer";
import { URL } from "node:url";
import {
  fetchAbortClose,
  fetchAbortCreate,
  fetchAbortTrigger,
  httpFetch,
} from "host:tsl_std_net";

export type AbortListener = () => void;

export class AbortError extends Error {
  constructor(message: string = "The operation was aborted") {
    super(message);
    this.name = "AbortError";
  }
}

export class AbortSignal {
  private _aborted: boolean = false;
  private _reason: Error | undefined = undefined;
  private _listeners: AbortListener[] = [];
  onabort: AbortListener | null = null;

  get aborted(): boolean {
    return this._aborted;
  }

  get reason(): Error | undefined {
    return this._reason;
  }

  throwIfAborted(): void {
    if (this._aborted) {
      throw this._reason ?? new AbortError();
    }
  }

  addEventListener(type: "abort", listener: AbortListener): void {
    if (type !== "abort") return;
    if (!this._listeners.includes(listener)) {
      this._listeners.push(listener);
    }
  }

  removeEventListener(type: "abort", listener: AbortListener): void {
    if (type !== "abort") return;
    const idx = this._listeners.indexOf(listener);
    if (idx >= 0) {
      this._listeners.splice(idx, 1);
    }
  }

  /** @internal */
  _trigger(reason?: Error): void {
    if (this._aborted) return;
    this._aborted = true;
    this._reason = reason ?? new AbortError();
    if (this.onabort !== null) {
      this.onabort();
    }
    const copy = this._listeners.slice();
    for (const fn of copy) {
      fn();
    }
  }

  static abort(reason?: Error): AbortSignal {
    const s = new AbortSignal();
    s._trigger(reason ?? new AbortError());
    return s;
  }

  static timeout(ms: number): AbortSignal {
    const s = new AbortSignal();
    setTimeout(() => {
      const err = new AbortError("The operation was aborted due to timeout");
      err.name = "TimeoutError";
      s._trigger(err);
    }, ms);
    return s;
  }

  static any(signals: AbortSignal[]): AbortSignal {
    const out = new AbortSignal();
    for (const sig of signals) {
      if (sig.aborted) {
        out._trigger(sig.reason);
        return out;
      }
    }
    for (const sig of signals) {
      sig.addEventListener("abort", () => {
        out._trigger(sig.reason);
      });
    }
    return out;
  }
}

export class AbortController {
  readonly signal: AbortSignal;

  constructor() {
    this.signal = new AbortSignal();
  }

  abort(reason?: Error): void {
    this.signal._trigger(reason);
  }
}

export type HeadersInit = Headers | Record<string, string> | [string, string][];

export class Headers {
  private _entries: [string, string][] = [];

  constructor(init?: HeadersInit) {
    if (init === undefined) return;
    if (init instanceof Headers) {
      for (const pair of init._entries) {
        this._entries.push([pair[0], pair[1]]);
      }
    } else if (Array.isArray(init)) {
      for (const pair of init) {
        this.append(pair[0], pair[1]);
      }
    } else {
      for (const key of Object.keys(init)) {
        const val = init[key];
        if (val !== undefined) {
          this.append(key, val);
        }
      }
    }
  }

  append(name: string, value: string): void {
    this._entries.push([name.toLowerCase(), value]);
  }

  delete(name: string): void {
    const lower = name.toLowerCase();
    this._entries = this._entries.filter((p) => p[0] !== lower);
  }

  get(name: string): string | null {
    const lower = name.toLowerCase();
    const vals: string[] = [];
    for (const p of this._entries) {
      if (p[0] === lower) {
        vals.push(p[1]);
      }
    }
    return vals.length === 0 ? null : vals.join(", ");
  }

  getSetCookie(): string[] {
    const out: string[] = [];
    for (const p of this._entries) {
      if (p[0] === "set-cookie") {
        out.push(p[1]);
      }
    }
    return out;
  }

  has(name: string): boolean {
    const lower = name.toLowerCase();
    for (const p of this._entries) {
      if (p[0] === lower) return true;
    }
    return false;
  }

  set(name: string, value: string): void {
    const lower = name.toLowerCase();
    let replaced = false;
    const next: [string, string][] = [];
    for (const p of this._entries) {
      if (p[0] === lower) {
        if (!replaced) {
          next.push([lower, value]);
          replaced = true;
        }
      } else {
        next.push(p);
      }
    }
    if (!replaced) {
      next.push([lower, value]);
    }
    this._entries = next;
  }

  keys(): string[] {
    const seen: string[] = [];
    for (const p of this._entries) {
      if (!seen.includes(p[0])) {
        seen.push(p[0]);
      }
    }
    return seen;
  }

  values(): string[] {
    const out: string[] = [];
    for (const k of this.keys()) {
      const v = this.get(k);
      if (v !== null) out.push(v);
    }
    return out;
  }

  entries(): [string, string][] {
    const out: [string, string][] = [];
    for (const k of this.keys()) {
      const v = this.get(k);
      if (v !== null) out.push([k, v]);
    }
    return out;
  }

  forEach(cb: (value: string, key: string, parent: Headers) => void): void {
    for (const pair of this.entries()) {
      cb(pair[1], pair[0], this);
    }
  }

  *[Symbol.iterator](): Generator<[string, string]> {
    for (const pair of this.entries()) {
      yield pair;
    }
  }

  /** @internal */
  _rawPairs(): [string, string][] {
    return this._entries.slice();
  }
}

export type RedirectMode = "follow" | "manual" | "error";
export type BodyInit = string | Buffer | u8[];

export interface RequestInit {
  method?: string;
  headers?: HeadersInit;
  body?: BodyInit;
  signal?: AbortSignal;
  redirect?: RedirectMode;
  ca?: string;
  rejectUnauthorized?: boolean;
}

export interface ResponseInit {
  status?: number;
  statusText?: string;
  headers?: HeadersInit;
}

function bodyToBytes(body: BodyInit | undefined): u8[] {
  if (body === undefined) return [];
  if (typeof body === "string") {
    return Buffer.from(body, "utf8").toBytes();
  }
  if (body instanceof Buffer) {
    return body.toBytes();
  }
  return body;
}

export class Request {
  readonly url: string;
  readonly method: string;
  readonly headers: Headers;
  readonly signal: AbortSignal | undefined;
  readonly redirect: RedirectMode;
  readonly ca: string;
  readonly rejectUnauthorized: boolean;
  private _body: u8[];
  private _bodyUsed: boolean = false;

  constructor(input: string | URL | Request, init?: RequestInit) {
    this.url =
      input instanceof Request
        ? input.url
        : input instanceof URL
          ? input.toString()
          : input;
    this.method = (
      init?.method ?? (input instanceof Request ? input.method : "GET")
    ).toUpperCase();
    this.headers = new Headers(
      init?.headers ?? (input instanceof Request ? input.headers : undefined),
    );
    this.signal = init?.signal ?? (input instanceof Request ? input.signal : undefined);
    this.redirect =
      init?.redirect ?? (input instanceof Request ? input.redirect : "follow");
    this.ca = init?.ca ?? (input instanceof Request ? input.ca : "");
    this.rejectUnauthorized =
      init?.rejectUnauthorized ??
      (input instanceof Request ? input.rejectUnauthorized : true);
    this._body =
      init?.body !== undefined
        ? bodyToBytes(init?.body)
        : input instanceof Request
          ? input._body.slice()
          : [];
  }

  get bodyUsed(): boolean {
    return this._bodyUsed;
  }

  private _consume(): u8[] {
    if (this._bodyUsed) {
      throw new TypeError("Body has already been consumed");
    }
    this._bodyUsed = true;
    return this._body;
  }

  async bytes(): Promise<Buffer> {
    return Buffer.fromBytes(this._consume());
  }

  async text(): Promise<string> {
    return Buffer.fromBytes(this._consume()).toString("utf8");
  }

  json<T = any>(): Promise<T> {
    return this.text().then((s) => JSON.parse<T>(s));
  }

  clone(): Request {
    if (this._bodyUsed) {
      throw new TypeError("Cannot clone a Request whose body has already been used");
    }
    return new Request(this);
  }

  /** @internal */
  _bodyBytes(): u8[] {
    return this._body;
  }
}

export class Response {
  readonly status: number;
  readonly statusText: string;
  readonly ok: boolean;
  readonly url: string;
  readonly redirected: boolean;
  readonly headers: Headers;
  private _body: u8[];
  private _bodyUsed: boolean = false;

  constructor(
    body?: BodyInit,
    init?: ResponseInit,
    url: string = "",
    redirected: boolean = false,
  ) {
    const status = init?.status ?? 200;
    this.status = status;
    this.statusText = init?.statusText ?? "";
    this.ok = status >= 200 && status < 300;
    this.url = url;
    this.redirected = redirected;
    this.headers = new Headers(init?.headers);
    this._body = bodyToBytes(body);
  }

  get bodyUsed(): boolean {
    return this._bodyUsed;
  }

  private _consume(): u8[] {
    if (this._bodyUsed) {
      throw new TypeError("Body has already been consumed");
    }
    this._bodyUsed = true;
    return this._body;
  }

  async bytes(): Promise<Buffer> {
    return Buffer.fromBytes(this._consume());
  }

  async arrayBuffer(): Promise<Buffer> {
    return Buffer.fromBytes(this._consume());
  }

  async text(): Promise<string> {
    return Buffer.fromBytes(this._consume()).toString("utf8");
  }

  json<T = any>(): Promise<T> {
    return this.text().then((s) => JSON.parse<T>(s));
  }

  clone(): Response {
    if (this._bodyUsed) {
      throw new TypeError("Cannot clone a Response whose body has already been used");
    }
    return new Response(
      this._body.slice(),
      { status: this.status, statusText: this.statusText, headers: this.headers },
      this.url,
      this.redirected,
    );
  }

  static json<T>(data: T, init?: ResponseInit): Response {
    const headers = new Headers(init?.headers);
    if (!headers.has("content-type")) {
      headers.set("content-type", "application/json");
    }
    return new Response(JSON.stringify(data), {
      status: init?.status ?? 200,
      statusText: init?.statusText ?? "OK",
      headers,
    });
  }

  static redirect(url: string, status: number = 302): Response {
    const headers = new Headers();
    headers.set("location", url);
    return new Response("", {
      status,
      headers,
    });
  }
}

interface WireFetchMeta {
  status: number;
  status_text: string;
  url: string;
  redirected: boolean;
  headers: string[][];
}

function unpackFetchResponse(packed: u8[]): Response {
  const mlen =
    (i32(packed[0]) & 0xff) |
    ((i32(packed[1]) & 0xff) << 8) |
    ((i32(packed[2]) & 0xff) << 16) |
    ((i32(packed[3]) & 0xff) << 24);
  const metaBuf = Buffer.fromBytes(packed.slice(4, 4 + mlen));
  const meta = JSON.parse<WireFetchMeta>(metaBuf.toString("utf8"));
  const bodyBytes = packed.slice(4 + mlen);
  const headers = new Headers();
  for (const pair of meta.headers) {
    headers.append(pair[0], pair[1]);
  }
  return new Response(
    bodyBytes,
    {
      status: meta.status,
      statusText: meta.status_text,
      headers,
    },
    meta.url,
    meta.redirected,
  );
}

export async function fetch(
  input: string | URL | Request,
  init?: RequestInit,
): Promise<Response> {
  const req = input instanceof Request && init === undefined ? input : new Request(input, init);
  const signal = req.signal;
  if (signal !== undefined && signal.aborted) {
    throw signal.reason ?? new AbortError();
  }

  let abortId: i32 = i32(0);
  let onAbort: AbortListener | null = null;
  if (signal !== undefined) {
    abortId = fetchAbortCreate();
    const capturedId: i32 = abortId;
    onAbort = () => {
      fetchAbortTrigger(capturedId);
    };
    signal.addEventListener("abort", onAbort);
  }

  const headersJson = JSON.stringify(req.headers._rawPairs());
  try {
    const packed = await httpFetch(
      req.method,
      req.url,
      headersJson,
      req._bodyBytes(),
      abortId,
      req.redirect,
      req.ca,
      req.rejectUnauthorized,
    );
    return unpackFetchResponse(packed);
  } catch (e) {
    if (signal !== undefined && signal.aborted) {
      throw signal.reason ?? new AbortError();
    }
    throw e;
  } finally {
    if (signal !== undefined && onAbort !== null) {
      signal.removeEventListener("abort", onAbort);
    }
    if (abortId > 0) {
      fetchAbortClose(abortId);
    }
  }
}

export default fetch;
