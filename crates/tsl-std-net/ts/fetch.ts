/**
 * Strongly-typed Fetch API with `AbortController` and `AbortSignal` (`tsl:fetch`),
 * backed by Hyper and Rustls.
 *
 * Provides standard `fetch`, `Request`, `Response`, `Headers`, `AbortController`,
 * `AbortSignal`, and `AbortError` primitives for HTTP/HTTPS requests.
 *
 * @example
 * ```ts
 * import { fetch } from "tsl:fetch";
 *
 * const res = await fetch("https://example.com/api/data");
 * if (res.ok) {
 *   const text = await res.text();
 *   console.log(text);
 * }
 * ```
 *
 * @module
 */

import { Buffer } from "tsl:buffer";
import { URL } from "tsl:url";
import {
  fetchAbortClose,
  fetchAbortCreate,
  fetchAbortTrigger,
  httpFetch,
} from "host:tsl_std_net";

/**
 * Listener function invoked when an {@link AbortSignal} transitions to the aborted state.
 */
export type AbortListener = () => void;

/**
 * Error thrown or recorded as a signal reason when an asynchronous operation is aborted.
 */
export class AbortError extends Error {
  /**
   * Creates a new `AbortError`.
   *
   * @param message - Human-readable error message (defaults to `"The operation was aborted"`).
   */
  constructor(message: string = "The operation was aborted") {
    super(message);
    this.name = "AbortError";
  }
}

/**
 * Signal object used to observe cancellation of an asynchronous operation such as {@link fetch}.
 */
export class AbortSignal {
  private _aborted: boolean = false;
  private _reason: Error | undefined = undefined;
  private _listeners: AbortListener[] = [];
  /** Optional handler invoked when the signal is aborted. */
  onabort: AbortListener | null = null;

  /**
   * Whether this signal has already been aborted.
   *
   * @returns `true` if aborted, otherwise `false`.
   */
  get aborted(): boolean {
    return this._aborted;
  }

  /**
   * The error describing why the signal was aborted, or `undefined` if not aborted.
   *
   * @returns The abort reason error, or `undefined`.
   */
  get reason(): Error | undefined {
    return this._reason;
  }

  /**
   * Throws the signal's abort {@link reason} if the signal has been aborted.
   *
   * @throws {Error} The abort {@link reason}, or a new {@link AbortError} if no custom reason was set.
   */
  throwIfAborted(): void {
    if (this._aborted) {
      throw this._reason ?? new AbortError();
    }
  }

  /**
   * Registers a listener to be invoked when the signal is aborted.
   *
   * @param type - Must be `"abort"`.
   * @param listener - Callback to invoke on abort.
   */
  addEventListener(type: "abort", listener: AbortListener): void {
    if (type !== "abort") return;
    if (!this._listeners.includes(listener)) {
      this._listeners.push(listener);
    }
  }

  /**
   * Removes a previously registered `"abort"` listener.
   *
   * @param type - Must be `"abort"`.
   * @param listener - Callback to remove.
   */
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

  /**
   * Returns an {@link AbortSignal} that is already in the aborted state.
   *
   * @param reason - Optional abort reason (defaults to a new {@link AbortError}).
   * @returns An already-aborted `AbortSignal`.
   */
  static abort(reason?: Error): AbortSignal {
    const s = new AbortSignal();
    s._trigger(reason ?? new AbortError());
    return s;
  }

  /**
   * Returns an {@link AbortSignal} that automatically aborts after `ms` milliseconds
   * with a `"TimeoutError"`.
   *
   * @param ms - Timeout duration in milliseconds.
   * @returns A new `AbortSignal` that aborts after the timeout expires.
   */
  static timeout(ms: number): AbortSignal {
    const s = new AbortSignal();
    setTimeout(() => {
      const err = new AbortError("The operation was aborted due to timeout");
      err.name = "TimeoutError";
      s._trigger(err);
    }, ms);
    return s;
  }

  /**
   * Returns a composite {@link AbortSignal} that aborts as soon as any of the
   * input signals aborts.
   *
   * @param signals - Array of signals to monitor.
   * @returns A new `AbortSignal` linked to the first input signal that aborts.
   */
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

/**
 * Controller that owns an {@link AbortSignal} and can abort in-flight operations.
 *
 * @example
 * ```ts
 * import { AbortController, fetch } from "tsl:fetch";
 *
 * const controller = new AbortController();
 * setTimeout(() => controller.abort(), 1000);
 * const res = await fetch("https://example.com", { signal: controller.signal });
 * ```
 */
export class AbortController {
  /** The {@link AbortSignal} associated with this controller. */
  readonly signal: AbortSignal;

  /**
   * Creates a new `AbortController` with an un-aborted {@link signal}.
   */
  constructor() {
    this.signal = new AbortSignal();
  }

  /**
   * Aborts the associated {@link signal}, notifying all registered listeners.
   *
   * @param reason - Optional error explaining why the operation was aborted.
   */
  abort(reason?: Error): void {
    this.signal._trigger(reason);
  }
}

/**
 * Accepted input forms for initializing a {@link Headers} collection.
 */
export type HeadersInit = Headers | Record<string, string> | [string, string][];

/**
 * Case-insensitive collection of HTTP request or response headers.
 */
export class Headers {
  private _entries: [string, string][] = [];

  /**
   * Creates a new `Headers` collection, optionally populated from `init`.
   *
   * @param init - Existing `Headers`, key-value record, or list of `[name, value]` pairs.
   */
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

  /**
   * Appends a new value onto an existing header or adds the header if not present.
   *
   * @param name - Header field name (normalized to lowercase).
   * @param value - Header field value.
   */
  append(name: string, value: string): void {
    this._entries.push([name.toLowerCase(), value]);
  }

  /**
   * Removes all entries matching the given header name.
   *
   * @param name - Header field name (case-insensitive).
   */
  delete(name: string): void {
    const lower = name.toLowerCase();
    this._entries = this._entries.filter((p) => p[0] !== lower);
  }

  /**
   * Returns all values for a header joined by `", "`, or `null` if absent.
   *
   * @param name - Header field name (case-insensitive).
   * @returns Combined header value string, or `null` if not set.
   */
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

  /**
   * Returns all individual `Set-Cookie` header values without joining them.
   *
   * @returns Array of `Set-Cookie` header value strings.
   */
  getSetCookie(): string[] {
    const out: string[] = [];
    for (const p of this._entries) {
      if (p[0] === "set-cookie") {
        out.push(p[1]);
      }
    }
    return out;
  }

  /**
   * Checks whether a header with the given name is present.
   *
   * @param name - Header field name (case-insensitive).
   * @returns `true` if at least one entry exists for `name`.
   */
  has(name: string): boolean {
    const lower = name.toLowerCase();
    for (const p of this._entries) {
      if (p[0] === lower) return true;
    }
    return false;
  }

  /**
   * Replaces any existing values for `name` with a single `value`, or appends it if absent.
   *
   * @param name - Header field name (case-insensitive).
   * @param value - New header field value.
   */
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

  /**
   * Returns an array of unique lowercase header names in insertion order.
   *
   * @returns Array of header names.
   */
  keys(): string[] {
    const seen: string[] = [];
    for (const p of this._entries) {
      if (!seen.includes(p[0])) {
        seen.push(p[0]);
      }
    }
    return seen;
  }

  /**
   * Returns an array of combined header values corresponding to {@link keys}.
   *
   * @returns Array of header values.
   */
  values(): string[] {
    const out: string[] = [];
    for (const k of this.keys()) {
      const v = this.get(k);
      if (v !== null) out.push(v);
    }
    return out;
  }

  /**
   * Returns an array of `[name, value]` pairs with combined values per header name.
   *
   * @returns Array of `[name, value]` tuples.
   */
  entries(): [string, string][] {
    const out: [string, string][] = [];
    for (const k of this.keys()) {
      const v = this.get(k);
      if (v !== null) out.push([k, v]);
    }
    return out;
  }

  /**
   * Invokes `cb` once for each unique header entry.
   *
   * @param cb - Callback receiving `(value, key, parent)`.
   */
  forEach(cb: (value: string, key: string, parent: Headers) => void): void {
    for (const pair of this.entries()) {
      cb(pair[1], pair[0], this);
    }
  }

  /**
   * Iterates over `[name, value]` pairs in this headers collection.
   *
   * @returns A generator yielding `[name, value]` tuples.
   */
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

/**
 * Policy controlling how {@link fetch} handles HTTP `3xx` redirect responses.
 */
export type RedirectMode = "follow" | "manual" | "error";

/**
 * Supported payload types for HTTP request and response bodies.
 */
export type BodyInit = string | Buffer | u8[];

/**
 * Configuration options passed to {@link Request} or {@link fetch}.
 */
export interface RequestInit {
  /** HTTP method (e.g. `"GET"`, `"POST"`, `"PUT"`, `"DELETE"`). Defaults to `"GET"`. */
  method?: string;
  /** Request headers. */
  headers?: HeadersInit;
  /** Request body payload. */
  body?: BodyInit;
  /** Optional {@link AbortSignal} used to cancel the request. */
  signal?: AbortSignal;
  /** Redirect handling mode (`"follow"`, `"manual"`, or `"error"`). Defaults to `"follow"`. */
  redirect?: RedirectMode;
  /** Optional PEM-encoded CA certificate bundle for custom TLS trust. */
  ca?: string;
  /** Whether to verify the server TLS certificate (defaults to `true`). */
  rejectUnauthorized?: boolean;
}

/**
 * Configuration options passed to the {@link Response} constructor or {@link Response.json}.
 */
export interface ResponseInit {
  /** HTTP status code (defaults to `200`). */
  status?: number;
  /** HTTP status reason phrase (defaults to `""`). */
  statusText?: string;
  /** Response headers. */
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

/**
 * Immutable representation of an outgoing HTTP request for use with {@link fetch}.
 */
export class Request {
  /** Target request URL string. */
  readonly url: string;
  /** Uppercase HTTP request method. */
  readonly method: string;
  /** Request {@link Headers} collection. */
  readonly headers: Headers;
  /** Associated {@link AbortSignal}, if any. */
  readonly signal: AbortSignal | undefined;
  /** Redirect handling policy for this request. */
  readonly redirect: RedirectMode;
  /** Custom PEM-encoded CA certificate string, or `""` to use system roots. */
  readonly ca: string;
  /** Whether server TLS certificate verification is enabled. */
  readonly rejectUnauthorized: boolean;
  private _body: u8[];
  private _bodyUsed: boolean = false;

  /**
   * Creates a new `Request` from a URL string, {@link URL}, or existing `Request`.
   *
   * @param input - Request URL or template `Request` to clone from.
   * @param init - Optional overrides for method, headers, body, signal, redirect, or TLS settings.
   */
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

  /**
   * Whether this request's body has already been consumed.
   *
   * @returns `true` if a body reader method has already been called.
   */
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

  /**
   * Consumes the request body and resolves with its raw bytes as a {@link Buffer}.
   *
   * @returns A promise resolving to the body `Buffer`.
   * @throws {TypeError} If the body has already been consumed.
   */
  async bytes(): Promise<Buffer> {
    return Buffer.fromBytes(this._consume());
  }

  /**
   * Consumes the request body and resolves with its UTF-8 decoded text.
   *
   * @returns A promise resolving to the body string.
   * @throws {TypeError} If the body has already been consumed.
   */
  async text(): Promise<string> {
    return Buffer.fromBytes(this._consume()).toString("utf8");
  }

  /**
   * Consumes the request body and parses it as JSON.
   *
   * @template T - Expected parsed JSON value type.
   * @returns A promise resolving to the parsed JSON value.
   * @throws {TypeError} If the body has already been consumed.
   */
  json<T = any>(): Promise<T> {
    return this.text().then((s) => JSON.parse<T>(s));
  }

  /**
   * Creates a deep copy of this request with an unconsumed copy of its body.
   *
   * @returns A cloned `Request` instance.
   * @throws {TypeError} If the request body has already been consumed.
   */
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

/**
 * Represents an HTTP response returned by {@link fetch} or constructed directly.
 */
export class Response {
  /** HTTP status code (e.g. `200`, `404`). */
  readonly status: number;
  /** HTTP status reason phrase (e.g. `"OK"`). */
  readonly statusText: string;
  /** `true` if {@link status} is in the `200`-`299` range. */
  readonly ok: boolean;
  /** Final URL of the response (after any redirects). */
  readonly url: string;
  /** Whether the response was obtained after following at least one redirect. */
  readonly redirected: boolean;
  /** Response {@link Headers} collection. */
  readonly headers: Headers;
  private _body: u8[];
  private _bodyUsed: boolean = false;

  /**
   * Creates a new `Response`.
   *
   * @param body - Optional response body payload.
   * @param init - Optional status code, status text, and headers.
   * @param url - Optional response URL string.
   * @param redirected - Whether this response resulted from a redirect.
   */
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

  /**
   * Whether this response's body has already been consumed.
   *
   * @returns `true` if a body reader method has already been called.
   */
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

  /**
   * Consumes the response body and resolves with its raw bytes as a {@link Buffer}.
   *
   * @returns A promise resolving to the body `Buffer`.
   * @throws {TypeError} If the body has already been consumed.
   */
  async bytes(): Promise<Buffer> {
    return Buffer.fromBytes(this._consume());
  }

  /**
   * Consumes the response body and resolves with its raw bytes as a {@link Buffer}.
   *
   * @returns A promise resolving to the body `Buffer`.
   * @throws {TypeError} If the body has already been consumed.
   */
  async arrayBuffer(): Promise<Buffer> {
    return Buffer.fromBytes(this._consume());
  }

  /**
   * Consumes the response body and resolves with its UTF-8 decoded text.
   *
   * @returns A promise resolving to the body string.
   * @throws {TypeError} If the body has already been consumed.
   */
  async text(): Promise<string> {
    return Buffer.fromBytes(this._consume()).toString("utf8");
  }

  /**
   * Consumes the response body and parses it as JSON.
   *
   * @template T - Expected parsed JSON value type.
   * @returns A promise resolving to the parsed JSON value.
   * @throws {TypeError} If the body has already been consumed.
   */
  json<T = any>(): Promise<T> {
    return this.text().then((s) => JSON.parse<T>(s));
  }

  /**
   * Creates a copy of this response with an unconsumed copy of its body.
   *
   * @returns A cloned `Response` instance.
   * @throws {TypeError} If the response body has already been consumed.
   */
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

  /**
   * Creates a JSON {@link Response} by serializing `data` and setting `content-type: application/json`
   * if not already present.
   *
   * @template T - Type of the value to serialize.
   * @param data - Value to serialize with `JSON.stringify`.
   * @param init - Optional status code, status text, and headers.
   * @returns A new `Response` containing the JSON payload.
   */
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

  /**
   * Creates a redirect {@link Response} with a `Location` header pointing to `url`.
   *
   * @param url - Destination URL for the `Location` header.
   * @param status - HTTP redirect status code (defaults to `302`).
   * @returns A new redirect `Response`.
   */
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

/**
 * Sends an asynchronous HTTP or HTTPS request and resolves with a {@link Response}.
 *
 * Supports cancellation via {@link RequestInit.signal}, redirect policies, custom
 * headers and bodies, and custom TLS CA certificates.
 *
 * @param input - Request URL string, {@link URL}, or {@link Request} object.
 * @param init - Optional request settings overriding defaults or `input`.
 * @returns A promise resolving to the received {@link Response}.
 * @throws {AbortError} If the associated {@link AbortSignal} is aborted before or during the request.
 * @throws {Error} If a network, TLS, or redirect error occurs.
 *
 * @example
 * ```ts
 * import { fetch } from "tsl:fetch";
 *
 * const res = await fetch("https://example.com/items", {
 *   method: "POST",
 *   headers: { "content-type": "application/json" },
 *   body: JSON.stringify({ name: "widget" }),
 * });
 * console.log(res.status, await res.text());
 * ```
 */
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

/** Default export referencing {@link fetch}. */
export default fetch;
