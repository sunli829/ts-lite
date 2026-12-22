/**
 * HTTP/1.1 client and server networking (`http`), compatible with Node.js `http`.
 *
 * Backed by Hyper 1.x with support for keep-alive connections and streaming responses.
 *
 * @example
 * ```ts
 * import { createServer, get } from "http";
 *
 * const server = createServer((req, res) => {
 *   res.writeHead(200, { "content-type": "text/plain" });
 *   res.end("hello");
 * });
 * server.listen(0, "127.0.0.1", () => {
 *   const addr = server.address()!;
 *   get(`http://127.0.0.1:${addr.port}/`, (res) => {
 *     res.setEncoding("utf8");
 *     res.on("data", (chunk) => console.log(chunk));
 *     res.on("end", () => server.close());
 *   });
 * });
 * ```
 *
 * @module
 */

import * as _net from "native:net";
import { EventEmitter } from "events";
import { Buffer } from "buffer";
import { URL } from "url";
import { AddressInfo } from "net";

/**
 * Configuration options for an HTTP {@link Agent}.
 */
export interface AgentOptions {
  /** Whether to keep sockets alive for reuse across requests (defaults to `false`). */
  keepAlive?: boolean;
  /** Maximum number of concurrent sockets per origin (defaults to `256`). */
  maxSockets?: number;
}

/**
 * Configuration options for creating an HTTP or HTTPS {@link Server}.
 */
export interface HttpServerOptions {
  /** PEM-encoded TLS certificate chain (used for HTTPS servers). */
  cert?: string | Buffer;
  /** PEM-encoded TLS private key (used for HTTPS servers). */
  key?: string | Buffer;
}

/** Valid scalar value type for an outgoing HTTP header. */
export type HttpHeaderValue = string | number;
/** Map of outgoing HTTP header names to values. */
export type OutgoingHttpHeaders = Record<string, HttpHeaderValue>;
/** Listener invoked by {@link Server} when an incoming HTTP request arrives. */
export type HttpRequestListener = (req: IncomingMessage, res: ServerResponse) => void;
/** Listener invoked by {@link ClientRequest} when an HTTP response is received. */
export type HttpResponseListener = (res: IncomingMessage) => void;

/**
 * List of standard HTTP request methods recognized by this module.
 */
export const METHODS: string[] = [
  "ACL",
  "BIND",
  "CHECKOUT",
  "CONNECT",
  "COPY",
  "DELETE",
  "GET",
  "HEAD",
  "LINK",
  "LOCK",
  "M-SEARCH",
  "MERGE",
  "MKACTIVITY",
  "MKCALENDAR",
  "MKCOL",
  "MOVE",
  "NOTIFY",
  "OPTIONS",
  "PATCH",
  "POST",
  "PROPFIND",
  "PROPPATCH",
  "PURGE",
  "PUT",
  "REBIND",
  "REPORT",
  "SEARCH",
  "SOURCE",
  "SUBSCRIBE",
  "TRACE",
  "UNBIND",
  "UNLINK",
  "UNLOCK",
  "UNSUBSCRIBE",
];

/**
 * Map of standard HTTP status codes (as decimal strings) to their canonical reason phrases.
 */
export const STATUS_CODES: Record<string, string> = {
  "100": "Continue",
  "101": "Switching Protocols",
  "102": "Processing",
  "103": "Early Hints",
  "200": "OK",
  "201": "Created",
  "202": "Accepted",
  "203": "Non-Authoritative Information",
  "204": "No Content",
  "205": "Reset Content",
  "206": "Partial Content",
  "300": "Multiple Choices",
  "301": "Moved Permanently",
  "302": "Found",
  "303": "See Other",
  "304": "Not Modified",
  "307": "Temporary Redirect",
  "308": "Permanent Redirect",
  "400": "Bad Request",
  "401": "Unauthorized",
  "402": "Payment Required",
  "403": "Forbidden",
  "404": "Not Found",
  "405": "Method Not Allowed",
  "406": "Not Acceptable",
  "408": "Request Timeout",
  "409": "Conflict",
  "410": "Gone",
  "411": "Length Required",
  "412": "Precondition Failed",
  "413": "Payload Too Large",
  "414": "URI Too Long",
  "415": "Unsupported Media Type",
  "416": "Range Not Satisfiable",
  "418": "I'm a Teapot",
  "422": "Unprocessable Entity",
  "426": "Upgrade Required",
  "429": "Too Many Requests",
  "500": "Internal Server Error",
  "501": "Not Implemented",
  "502": "Bad Gateway",
  "503": "Service Unavailable",
  "504": "Gateway Timeout",
  "505": "HTTP Version Not Supported",
};

/** @internal */
/** @internal The metadata of a request or response from the host (JSON). */
export interface _HttpMeta {
  method?: string;
  url?: string;
  scheme?: string;
  authority?: string;
  http_version?: string;
  headers?: string[][];
  req_id?: number;
  status?: number;
  status_message?: string;
}

/** @internal */
export function _unpackMetaAndBody(packed: u8[]): { meta: _HttpMeta; body: Buffer } {
  const metaLen =
    f64((packed[0])) |
    (f64((packed[1])) << 8) |
    (f64((packed[2])) << 16) |
    (f64((packed[3])) << 24);
  const metaBytes: u8[] = [];
  for (let i: number = 0; i < metaLen; i++) {
    metaBytes.push(packed[4 + i]);
  }
  const bodyBytes: u8[] = [];
  for (let i: number = 4 + metaLen; i < packed.length; i++) {
    bodyBytes.push(packed[i]);
  }
  const metaText = new Buffer(metaBytes).toString("utf8");
  return { meta: JSON.parse<_HttpMeta>(metaText), body: new Buffer(bodyBytes) };
}

/** @internal */
export function _headersArrayToRecord(pairs: string[][] | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  if (pairs === undefined) return out;
  for (let i = 0; i < pairs.length; i++) {
    const pair = pairs[i];
    const k = pair[0].toLowerCase();
    const v = pair[1];
    if (out[k] !== undefined) {
      out[k] = out[k] + ", " + v;
    } else {
      out[k] = v;
    }
  }
  return out;
}

/** @internal */
export function _pemToString(val?: string | Buffer): string {
  if (val === undefined) return "";
  if (val instanceof Buffer) return val.toString("utf8");
  return val;
}

/** @internal */
export function _recordToHeadersJson(hdrs: Record<string, string>): string {
  const ks = Object.keys(hdrs);
  const pairs: string[][] = [];
  for (let i = 0; i < ks.length; i++) {
    const v = hdrs[ks[i]];
    if (v !== undefined) {
      pairs.push([ks[i], v]);
    }
  }
  return JSON.stringify(pairs);
}

/**
 * Manages connection persistence and reuse configuration for HTTP clients.
 */
export class Agent {
  /** Whether keep-alive connection pooling is enabled. */
  keepAlive: boolean;
  /** Maximum number of concurrent sockets allowed per origin. */
  maxSockets: number;

  /**
   * Creates a new HTTP `Agent`.
   *
   * @param options - Optional agent configuration.
   */
  constructor(options?: AgentOptions) {
    this.keepAlive = options !== undefined && options.keepAlive === true;
    this.maxSockets =
      options !== undefined && options.maxSockets !== undefined
        ? options.maxSockets
        : 256;
  }

  /**
   * Destroys any idle sockets managed by this agent.
   */
  destroy(): void {}
}

/** Default global {@link Agent} instance used for HTTP client requests. */
export const globalAgent: Agent = new Agent({ keepAlive: true });

/**
 * Readable representation of an incoming HTTP request (on a {@link Server}) or
 * HTTP response (from a {@link ClientRequest}).
 *
 * On server `"request"` events, {@link method}, {@link url}, {@link httpVersion},
 * {@link headers}, and {@link rawHeaders} are populated. On client `"response"` events,
 * {@link statusCode}, {@link statusMessage}, {@link httpVersion}, and {@link headers}
 * are populated.
 *
 * Lifecycle events:
 * - `"data"`: emitted with a {@link Buffer} (or `string` after {@link setEncoding}) if the body is non-empty.
 * - `"end"`: emitted once the entire body has been delivered and {@link complete} is set to `true`.
 *
 * @example
 * ```ts
 * import { createServer } from "http";
 *
 * const server = createServer((req, res) => {
 *   req.setEncoding("utf8");
 *   let body = "";
 *   req.on("data", (chunk) => {
 *     body += chunk;
 *   });
 *   req.on("end", () => {
 *     res.writeHead(200, { "content-type": "application/json" });
 *     res.end(JSON.stringify({ method: req.method, url: req.url, body }));
 *   });
 * });
 * server.listen(8080);
 * ```
 */
export class IncomingMessage extends EventEmitter {
  /** HTTP request method (e.g. `"GET"`, `"POST"`), populated on server requests. */
  method: string = "";
  /** Request URL path and query string, populated on server requests. */
  url: string = "";
  /** HTTP protocol version string (e.g. `"1.1"`). */
  httpVersion: string = "1.1";
  /** Lowercased map of HTTP headers; duplicate headers are joined with `", "`. */
  headers: Record<string, string> = {};
  /** Flat array of alternating raw header names and values as received. */
  rawHeaders: string[] = [];
  /** HTTP response status code, populated on client responses. */
  statusCode: number = 0;
  /** HTTP response status reason phrase, populated on client responses. */
  statusMessage: string = "";
  /** `true` once the complete message body has been delivered. */
  complete: boolean = false;
  _encoding: string | null = null;
  _body: Buffer = Buffer.alloc(0);
  _delivered: boolean = false;

  /**
   * Sets the character encoding used to decode `"data"` event chunks into strings.
   *
   * Call this inside the `"request"` or `"response"` listener before the body is delivered
   * on the next microtask to receive strings instead of {@link Buffer} chunks.
   *
   * @param encoding - Text encoding name (e.g. `"utf8"`, `"ascii"`, `"hex"`).
   * @returns This `IncomingMessage` instance for chaining.
   *
   * @example
   * ```ts
   * import { get } from "http";
   *
   * get("http://127.0.0.1:8080/hello", (res) => {
   *   res.setEncoding("utf8");
   *   let text = "";
   *   res.on("data", (chunk) => (text += chunk));
   *   res.on("end", () => console.log(text));
   * });
   * ```
   */
  setEncoding(encoding: string): IncomingMessage {
    this._encoding = encoding;
    return this;
  }

  /** @internal */
  _deliver(body: Buffer): void {
    this._body = body;
    Promise.resolve(undefined).then(() => {
      if (this._delivered) return;
      this._delivered = true;
      if (this._body.length > 0) {
        const enc = this._encoding;
        if (enc !== null) {
          this.emit("data", this._body.toString(enc));
        } else {
          this.emit("data", this._body);
        }
      }
      this.complete = true;
      this.emit("end");
    });
  }
}

/**
 * Writable HTTP response object passed to {@link Server} `"request"` listeners.
 *
 * Configure status and headers using {@link writeHead} or {@link setHeader} before writing
 * the body with {@link write} and {@link end}. Headers are flushed implicitly on the first
 * {@link write} or {@link end} call, at which point {@link headersSent} becomes `true`.
 *
 * Emits a `"finish"` event once {@link end} has been called and the final chunk
 * has been handed to the underlying transport.
 */
export class ServerResponse extends EventEmitter {
  /** HTTP status code to send when headers are flushed (defaults to `200`). */
  statusCode: number = 200;
  /** Optional HTTP status reason phrase. */
  statusMessage: string = "";
  /** `true` once the response status line and headers have been sent. */
  headersSent: boolean = false;
  /** `true` once {@link end} has been called. */
  writableEnded: boolean = false;
  _reqId: number;
  _headers: Record<string, string> = {};

  /**
   * Creates a `ServerResponse` bound to an internal host request identifier.
   *
   * @param reqId - Internal request handle assigned by the host HTTP engine.
   */
  constructor(reqId: number) {
    super();
    this._reqId = reqId;
  }

  /**
   * Sets a single outgoing response header value (case-insensitive).
   *
   * Overwrites any previously queued value for the same header name. Must be called
   * before headers are flushed by {@link write} or {@link end}.
   *
   * @param name - Header field name (normalized to lowercase).
   * @param value - Header field value (string or number).
   * @returns This `ServerResponse` instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "http";
   *
   * const server = createServer((req, res) => {
   *   res.statusCode = 200;
   *   res.setHeader("Content-Type", "application/json");
   *   res.setHeader("Cache-Control", "no-store");
   *   res.end(JSON.stringify({ ok: true }));
   * });
   * ```
   */
  setHeader(name: string, value: HttpHeaderValue): ServerResponse {
    this._headers[name.toLowerCase()] = String(value);
    return this;
  }

  /**
   * Retrieves the value of an outgoing response header.
   *
   * @param name - Header field name (case-insensitive).
   * @returns The header value string, or `undefined` if not set.
   */
  getHeader(name: string): string | undefined {
    return this._headers[name.toLowerCase()];
  }

  /**
   * Returns an array of lowercased names for all currently queued response headers.
   *
   * @returns Array of header names.
   */
  getHeaderNames(): string[] {
    return Object.keys(this._headers);
  }

  /**
   * Returns the record of currently queued response headers.
   *
   * @returns Map of lowercased header names to string values.
   */
  getHeaders(): Record<string, string> {
    return this._headers;
  }

  /**
   * Checks whether an outgoing header with the given name has been set.
   *
   * @param name - Header field name (case-insensitive).
   * @returns `true` if the header is present.
   */
  hasHeader(name: string): boolean {
    return this._headers[name.toLowerCase()] !== undefined;
  }

  /**
   * Removes an outgoing header queued for implicit sending.
   *
   * @param name - Header field name (case-insensitive).
   */
  removeHeader(name: string): void {
    delete this._headers[name.toLowerCase()];
  }

  /**
   * Sets the HTTP status code and optional headers for the response.
   *
   * Merges any provided `headers` into the queued response headers (overwriting existing
   * values of the same name). Headers are actually transmitted on the wire when {@link write}
   * or {@link end} is called.
   *
   * @param statusCode - Three-digit HTTP status code (e.g. `200`, `201`, `404`).
   * @param headers - Optional map of response headers to apply.
   * @returns This `ServerResponse` instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "http";
   *
   * const server = createServer((req, res) => {
   *   res.writeHead(201, {
   *     "content-type": "application/json",
   *     location: "/items/42",
   *   });
   *   res.end(JSON.stringify({ id: 42 }));
   * });
   * ```
   */
  writeHead(statusCode: number, headers?: OutgoingHttpHeaders): ServerResponse;
  /**
   * Sets the HTTP status code, custom status message, and optional headers for the response.
   *
   * @param statusCode - Three-digit HTTP status code.
   * @param statusMessage - Custom HTTP reason phrase.
   * @param headers - Optional map of response headers to apply.
   * @returns This `ServerResponse` instance for chaining.
   */
  writeHead(
    statusCode: number,
    statusMessage: string,
    headers?: OutgoingHttpHeaders
  ): ServerResponse;
  writeHead(
    statusCode: number,
    reasonOrHeaders?: string | OutgoingHttpHeaders,
    maybeHeaders?: OutgoingHttpHeaders
  ): ServerResponse {
    this.statusCode = Math.trunc(statusCode);
    let hdrs: OutgoingHttpHeaders | undefined = undefined;
    if (typeof reasonOrHeaders === "string") {
      this.statusMessage = reasonOrHeaders;
      hdrs = maybeHeaders;
    } else {
      hdrs = reasonOrHeaders;
    }
    if (hdrs !== undefined) {
      const ks = Object.keys(hdrs);
      for (let i = 0; i < ks.length; i++) {
        const val = hdrs[ks[i]];
        if (val !== undefined) {
          this.setHeader(ks[i], val);
        }
      }
    }
    return this;
  }

  private _flushHeaders(): void {
    if (this.headersSent) return;
    this.headersSent = true;
    _net.httpRespondHead(
      this._reqId,
      f64(this.statusCode),
      _recordToHeadersJson(this._headers)
    );
  }

  /**
   * Streams a chunk of the response body, implicitly flushing status and headers first
   * if {@link headersSent} is still `false`.
   *
   * May be called multiple times to stream chunked output before finishing with {@link end}.
   *
   * @param chunk - Body chunk as a string or {@link Buffer}.
   * @param encoding - Text encoding when `chunk` is a string (defaults to `"utf8"`).
   * @returns `true` if the chunk was written, or `false` if {@link end} was already called.
   *
   * @example
   * ```ts
   * import { createServer } from "http";
   *
   * const server = createServer((req, res) => {
   *   res.writeHead(200, { "content-type": "text/plain" });
   *   res.write("line 1\n");
   *   res.write("line 2\n");
   *   res.end("line 3\n");
   * });
   * ```
   */
  write(chunk: string | Buffer, encoding?: string): boolean {
    if (this.writableEnded) return false;
    this._flushHeaders();
    const bytes =
      chunk instanceof Buffer
        ? chunk._raw()
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8")._raw();
    _net.httpRespondChunk(this._reqId, bytes);
    return true;
  }

  /**
   * Signals that all response headers and body chunks have been sent and completes the response.
   *
   * Every `"request"` handler must call `res.end()` so the client receives the complete response.
   * Flushes headers implicitly if {@link writeHead} / {@link write} has not already done so,
   * marks {@link writableEnded} as `true`, emits `"finish"`, and invokes `cb` if provided.
   * Subsequent calls after the response has ended are no-ops.
   *
   * @param chunk - Optional final body chunk (`string` or {@link Buffer}), or completion callback.
   * @param encoding - Text encoding for a string `chunk` (defaults to `"utf8"`), or completion callback.
   * @param cb - Optional callback invoked once the response has finished.
   * @returns This `ServerResponse` instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "http";
   *
   * const server = createServer((req, res) => {
   *   res.writeHead(200, { "content-type": "text/plain" });
   *   res.end("done\n", "utf8", () => {
   *     console.log("Response sent");
   *   });
   * });
   * ```
   */
  end(
    chunk?: string | Buffer | (() => void),
    encoding?: string | (() => void),
    cb?: () => void
  ): ServerResponse {
    if (this.writableEnded) return this;
    let payload: string | Buffer | undefined = undefined;
    let enc = "utf8";
    let done: (() => void) | undefined = cb;
    if (typeof chunk === "function") {
      done = chunk;
    } else {
      payload = chunk;
      if (typeof encoding === "function") {
        done = encoding;
      } else if (typeof encoding === "string") {
        enc = encoding;
      }
    }
    this._flushHeaders();
    this.writableEnded = true;
    let finalBytes: u8[] = [];
    if (payload !== undefined) {
      finalBytes =
        payload instanceof Buffer
          ? payload._raw()
          : Buffer.from(payload, enc)._raw();
    }
    _net.httpRespondEnd(this._reqId, finalBytes);
    this.emit("finish");
    if (done !== undefined) {
      done();
    }
    return this;
  }
}

/**
 * Asynchronous HTTP/1.1 server.
 *
 * Emits `"listening"`, `"request"` (`(req: IncomingMessage, res: ServerResponse)`),
 * `"error"`, and `"close"` events.
 */
export class Server extends EventEmitter {
  _id: number = -1;
  _closed: boolean = false;
  _mode: string;
  _cert: string;
  _key: string;
  /** Whether the server is currently bound and accepting incoming requests. */
  listening: boolean = false;

  /**
   * Creates a new HTTP `Server`.
   *
   * @param optionsOrListener - Optional {@link HttpServerOptions} or initial `"request"` listener.
   * @param maybeListener - Optional `"request"` listener when options are provided first.
   * @param mode - Internal transport mode (`"http1"` by default, or `"https"` for TLS subclasses).
   */
  constructor(
    optionsOrListener?: HttpServerOptions | HttpRequestListener,
    maybeListener?: HttpRequestListener,
    mode?: string
  ) {
    super();
    this._mode = mode !== undefined ? mode : "http1";
    this._cert = "";
    this._key = "";
    if (typeof optionsOrListener === "function") {
      this.on("request", optionsOrListener);
    } else if (optionsOrListener !== undefined) {
      if (optionsOrListener.cert !== undefined) {
        this._cert = _pemToString(optionsOrListener.cert);
      }
      if (optionsOrListener.key !== undefined) {
        this._key = _pemToString(optionsOrListener.key);
      }
      if (maybeListener !== undefined) {
        this.on("request", maybeListener);
      }
    }
  }

  /**
   * Starts listening for incoming HTTP connections on the specified port and host.
   *
   * Defaults to port `0` (OS-assigned ephemeral port) and host `"127.0.0.1"`. Sets
   * {@link listening} to `true`, emits `"listening"` asynchronously on the next microtask,
   * and starts the internal request dispatch loop.
   *
   * @param port - TCP port to bind (`0` or omitted selects an ephemeral port).
   * @param hostOrCb - Hostname or IP address to bind (defaults to `"127.0.0.1"`), or a one-time `"listening"` callback.
   * @param maybeCb - Optional one-time `"listening"` callback when a host is provided.
   * @returns This `Server` instance for chaining.
   * @throws {Error} If binding the TCP listener fails (for example, address already in use).
   *
   * @example
   * ```ts
   * import { createServer } from "http";
   *
   * const server = createServer((req, res) => {
   *   res.end("ok");
   * });
   * server.listen(0, "127.0.0.1", () => {
   *   const addr = server.address()!;
   *   console.log(`HTTP server listening at http://${addr.address}:${addr.port}`);
   * });
   * ```
   */
  listen(
    port?: number,
    hostOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Server {
    const p = port !== undefined ? Math.trunc(port) : 0;
    let host = "127.0.0.1";
    let cb: (() => void) | undefined = undefined;
    if (typeof hostOrCb === "string") {
      host = hostOrCb;
      cb = maybeCb;
    } else if (typeof hostOrCb === "function") {
      cb = hostOrCb;
    }
    if (cb !== undefined) {
      this.once("listening", cb);
    }
    this._id = _net.httpServerListen(host, f64(p), this._mode, this._cert, this._key);
    this.listening = true;
    this._closed = false;
    Promise.resolve(undefined).then(() => {
      this.emit("listening");
    });
    this._serveLoop();
    return this;
  }

  private async _serveLoop(): Promise<void> {
    while (!this._closed && this._id > 0) {
      try {
        const packed = await _net.httpServerNextRequest(this._id);
        if (packed.length === 0) return;
        const unpacked = _unpackMetaAndBody(packed);
        const meta = unpacked.meta;
        const req = new IncomingMessage();
        req.method = meta.method ?? "";
        req.url = meta.url ?? "";
        req.httpVersion = meta.http_version ?? "";
        req.headers = _headersArrayToRecord(meta.headers);
        const rawHdrs: string[] = [];
        const hp = meta.headers ?? [];
        for (let i = 0; i < hp.length; i++) {
          rawHdrs.push(hp[i][0]);
          rawHdrs.push(hp[i][1]);
        }
        req.rawHeaders = rawHdrs;
        const res = new ServerResponse(f64(Math.trunc(meta.req_id ?? 0)));
        this.emit("request", req, res);
        req._deliver(unpacked.body);
      } catch (e) {
        if (!this._closed) {
          this.emit("error", e);
        }
        return;
      }
    }
  }

  /**
   * Returns the bound local address, address family, and port of the server, or `null`
   * if the server is not currently listening.
   *
   * @returns The server's {@link AddressInfo}, or `null` when closed or unbound.
   *
   * @example
   * ```ts
   * import { createServer } from "http";
   *
   * const server = createServer();
   * server.listen(0, "127.0.0.1", () => {
   *   const info = server.address()!;
   *   console.log(`Port: ${info.port}`);
   *   server.close();
   * });
   * ```
   */
  address(): AddressInfo | null {
    if (this._id <= 0) return null;
    const info = _net.httpServerAddr(this._id);
    return {
      address: info[0],
      family: info[1],
      port: Number(info[2]),
    };
  }

  /**
   * Stops the server from accepting new connections, sets {@link listening} to `false`,
   * and emits a `"close"` event.
   *
   * Calling `close()` on an already-closed server is a no-op.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
   * @returns This `Server` instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "http";
   *
   * const server = createServer((req, res) => res.end("bye"));
   * server.listen(0, "127.0.0.1", () => {
   *   server.close(() => {
   *     console.log("HTTP server closed");
   *   });
   * });
   * ```
   */
  close(cb?: () => void): Server {
    if (cb !== undefined) {
      this.once("close", cb);
    }
    if (this._closed) return this;
    this._closed = true;
    this.listening = false;
    const id = this._id;
    this._id = -1;
    if (id > 0) {
      _net.httpServerClose(id);
    }
    this.emit("close");
    return this;
  }
}

/**
 * Options describing an outgoing HTTP or HTTPS client request.
 */
export interface RequestOptions {
  /** URL protocol scheme including trailing colon (e.g. `"http:"` or `"https:"`). */
  protocol?: string;
  /** Target server hostname or IP address (takes precedence over {@link host}). */
  hostname?: string;
  /** Target server hostname or IP address (fallback when {@link hostname} is omitted). */
  host?: string;
  /** Destination TCP port (defaults to `80` for HTTP or `443` for HTTPS). */
  port?: number;
  /** Request path and optional query string (defaults to `"/"`). */
  path?: string;
  /** HTTP request method (defaults to `"GET"`). */
  method?: string;
  /** Outgoing request headers. */
  headers?: OutgoingHttpHeaders;
  /** Optional PEM-encoded CA certificate bundle for custom TLS trust. */
  ca?: string | Buffer;
  /** Whether to verify the server TLS certificate (defaults to `true`). */
  rejectUnauthorized?: boolean;
}

/**
 * In-progress outgoing HTTP client request created by {@link request} or {@link get}.
 *
 * Modify headers via {@link setHeader} / {@link removeHeader}, buffer optional request body
 * chunks with {@link write}, and dispatch the request by calling {@link end}.
 *
 * Lifecycle events:
 * - `"response"`: emitted with `(res: IncomingMessage)` once the server responds.
 * - `"error"`: emitted with `(err: Error)` if connecting, writing, or reading the response fails.
 */
export class ClientRequest extends EventEmitter {
  _protocol: string;
  _host: string;
  _port: number;
  _path: string;
  _method: string;
  _headers: Record<string, string> = {};
  _bodyChunks: Buffer[] = [];
  _ca: string = "";
  _rejectUnauthorized: boolean = true;
  _ended: boolean = false;

  /**
   * Creates a new `ClientRequest`.
   *
   * @param options - Request destination, method, headers, and TLS options.
   * @param cb - Optional one-time `"response"` listener.
   * @param defaultProtocol - Default URL protocol when `options.protocol` is omitted (`"http:"` by default).
   */
  constructor(
    options: RequestOptions,
    cb?: HttpResponseListener,
    defaultProtocol?: string
  ) {
    super();
    this._protocol =
      options.protocol !== undefined
        ? options.protocol
        : defaultProtocol !== undefined
          ? defaultProtocol
          : "http:";
    this._host =
      options.hostname !== undefined
        ? options.hostname
        : options.host !== undefined
          ? options.host
          : "127.0.0.1";
    const defaultPort = this._protocol === "https:" ? 443 : 80;
    this._port = options.port !== undefined ? Math.trunc(options.port) : defaultPort;
    this._path = options.path !== undefined && options.path !== "" ? options.path : "/";
    this._method = options.method !== undefined ? options.method.toUpperCase() : "GET";
    if (options.ca !== undefined) {
      this._ca = _pemToString(options.ca);
    }
    if (options.rejectUnauthorized === false) {
      this._rejectUnauthorized = false;
    }
    if (options.headers !== undefined) {
      const hdrs = options.headers;
      const ks = Object.keys(hdrs);
      for (let i = 0; i < ks.length; i++) {
        const val = hdrs[ks[i]];
        if (val !== undefined) {
          this._headers[ks[i].toLowerCase()] = String(val);
        }
      }
    }
    if (cb !== undefined) {
      this.once("response", cb);
    }
  }

  /**
   * Sets a single outgoing request header value (case-insensitive).
   *
   * Must be called before {@link end} transmits the request.
   *
   * @param name - Header field name (normalized to lowercase).
   * @param value - Header field value.
   *
   * @example
   * ```ts
   * import { request } from "http";
   *
   * const req = request({ hostname: "127.0.0.1", port: 8080, path: "/api", method: "POST" });
   * req.setHeader("Content-Type", "application/json");
   * req.setHeader("X-Client", "ts-lite");
   * req.end(JSON.stringify({ hello: "world" }));
   * ```
   */
  setHeader(name: string, value: HttpHeaderValue): void {
    this._headers[name.toLowerCase()] = String(value);
  }

  /**
   * Retrieves an outgoing request header value.
   *
   * @param name - Header field name (case-insensitive).
   * @returns The header value string, or `undefined` if not set.
   */
  getHeader(name: string): string | undefined {
    return this._headers[name.toLowerCase()];
  }

  /**
   * Removes a previously set outgoing request header.
   *
   * @param name - Header field name (case-insensitive).
   */
  removeHeader(name: string): void {
    delete this._headers[name.toLowerCase()];
  }

  /**
   * Appends a chunk of data to the outgoing request body buffer.
   *
   * All buffered chunks are concatenated and transmitted when {@link end} is called.
   *
   * @param chunk - Body data as a string or {@link Buffer}.
   * @param encoding - Text encoding when `chunk` is a string (defaults to `"utf8"`).
   * @returns `true` once queued.
   *
   * @example
   * ```ts
   * import { request } from "http";
   *
   * const req = request("http://127.0.0.1:8080/upload", { method: "POST" });
   * req.write("part 1\n");
   * req.write("part 2\n");
   * req.end();
   * ```
   */
  write(chunk: string | Buffer, encoding?: string): boolean {
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8");
    this._bodyChunks.push(buf);
    return true;
  }

  /**
   * Finishes building the request and transmits it to the server.
   *
   * Optionally writes a final body `chunk` before dispatching. Emits `"response"` with the
   * resulting {@link IncomingMessage} (and then invokes `cb` if supplied), or emits `"error"`
   * if the request fails. Subsequent calls to `end()` are ignored.
   *
   * @param chunk - Optional final body chunk, or completion callback.
   * @param encoding - Text encoding for a string `chunk` (defaults to `"utf8"`), or completion callback.
   * @param cb - Optional callback invoked after the `"response"` event is emitted.
   * @returns This `ClientRequest` instance for chaining.
   *
   * @example
   * ```ts
   * import { request } from "http";
   *
   * const req = request(
   *   { hostname: "127.0.0.1", port: 8080, path: "/echo", method: "POST" },
   *   (res) => {
   *     res.setEncoding("utf8");
   *     res.on("data", (chunk) => console.log("Response:", chunk));
   *   }
   * );
   * req.on("error", (err) => console.error(err.message));
   * req.end("payload body");
   * ```
   */
  end(
    chunk?: string | Buffer | (() => void),
    encoding?: string | (() => void),
    cb?: () => void
  ): ClientRequest {
    if (this._ended) return this;
    let payload: string | Buffer | undefined = undefined;
    let enc: string | undefined = undefined;
    let done: (() => void) | undefined = cb;
    if (typeof chunk === "function") {
      done = chunk;
    } else {
      payload = chunk;
      if (typeof encoding === "function") {
        done = encoding;
      } else {
        enc = encoding;
      }
    }
    if (payload !== undefined) {
      this.write(payload, enc);
    }
    this._ended = true;
    const body = Buffer.concat(this._bodyChunks);
    const scheme = this._protocol === "https:" ? "https" : "http";
    const url = `${scheme}://${this._host}:${this._port}${this._path}`;
    const protoHint = scheme === "https" ? "auto" : "http1";

    const onDone = done;
    _net
      .httpClientRequest(
        this._method,
        url,
        _recordToHeadersJson(this._headers),
        body._raw(),
        protoHint,
        this._ca,
        this._rejectUnauthorized
      )
      .then((packed: u8[]) => {
        const unpacked = _unpackMetaAndBody(packed);
        const meta = unpacked.meta;
        const res = new IncomingMessage();
        res.statusCode = meta.status ?? 0;
        res.statusMessage = meta.status_message ?? "";
        res.httpVersion = meta.http_version ?? "";
        res.headers = _headersArrayToRecord(meta.headers);
        this.emit("response", res);
        res._deliver(unpacked.body);
        if (onDone !== undefined) onDone!();
      })
      .catch((err: Error) => {
        this.emit("error", err);
      });
    return this;
  }
}

/** @internal */
export function _parseRequestArgs(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb: RequestOptions | HttpResponseListener | undefined,
  maybeCb: HttpResponseListener | undefined,
  defaultProtocol: string
): { opts: RequestOptions; cb: HttpResponseListener | undefined } {
  const opts: RequestOptions = { protocol: defaultProtocol };
  let cb: HttpResponseListener | undefined = undefined;
  const applyExtra = (o?: RequestOptions): void => {
    if (o === undefined) return;
    if (o.protocol !== undefined) opts.protocol = o.protocol;
    if (o.hostname !== undefined) opts.hostname = o.hostname;
    if (o.host !== undefined) opts.host = o.host;
    if (o.port !== undefined) opts.port = o.port;
    if (o.path !== undefined) opts.path = o.path;
    if (o.method !== undefined) opts.method = o.method;
    if (o.headers !== undefined) opts.headers = o.headers;
    if (o.ca !== undefined) opts.ca = o.ca;
    if (o.rejectUnauthorized === false) opts.rejectUnauthorized = false;
  };
  if (typeof urlOrOpts === "string") {
    const u = new URL(urlOrOpts);
    opts.protocol = u.protocol;
    opts.hostname = u.hostname;
    opts.port = u.port !== "" ? Number(u.port) : u.protocol === "https:" ? 443 : 80;
    opts.path = u.pathname + u.search;
    if (typeof optsOrCb === "function") {
      cb = optsOrCb;
    } else {
      applyExtra(optsOrCb);
      cb = maybeCb;
    }
  } else if (urlOrOpts instanceof URL) {
    opts.protocol = urlOrOpts.protocol;
    opts.hostname = urlOrOpts.hostname;
    opts.port =
      urlOrOpts.port !== "" ? Number(urlOrOpts.port) : urlOrOpts.protocol === "https:" ? 443 : 80;
    opts.path = urlOrOpts.pathname + urlOrOpts.search;
    if (typeof optsOrCb === "function") {
      cb = optsOrCb;
    } else {
      applyExtra(optsOrCb);
      cb = maybeCb;
    }
  } else {
    applyExtra(urlOrOpts);
    if (typeof optsOrCb === "function") cb = optsOrCb;
  }
  return { opts, cb };
}

/**
 * Creates a new HTTP/1.1 {@link Server}.
 *
 * Call {@link Server.listen} on the returned server to bind a TCP port and begin serving
 * incoming HTTP requests.
 *
 * @param optionsOrListener - Optional {@link HttpServerOptions} or initial `"request"` listener.
 * @param maybeListener - Optional `"request"` listener when options are provided first.
 * @returns The newly created HTTP {@link Server}.
 *
 * @example
 * ```ts
 * import { createServer } from "http";
 *
 * const server = createServer((req, res) => {
 *   if (req.method === "GET" && req.url === "/health") {
 *     res.writeHead(200, { "content-type": "application/json" });
 *     res.end(JSON.stringify({ status: "ok" }));
 *     return;
 *   }
 *   res.writeHead(404, { "content-type": "text/plain" });
 *   res.end("Not Found");
 * });
 * server.listen(8080, "127.0.0.1");
 * ```
 */
export function createServer(
  optionsOrListener?: HttpServerOptions | HttpRequestListener,
  maybeListener?: HttpRequestListener
): Server {
  return new Server(optionsOrListener, maybeListener, "http1");
}

/**
 * Initiates an HTTP client request and returns a writable {@link ClientRequest}.
 *
 * Accepts a URL string, a {@link URL} instance, or a {@link RequestOptions} object, optionally
 * followed by override options and/or a one-time `"response"` listener. Defaults to
 * `protocol: "http:"`, `hostname: "127.0.0.1"`, `port: 80`, `path: "/"`, and `method: "GET"`.
 * You MUST call {@link ClientRequest.end} to actually send the request.
 *
 * @param urlOrOpts - Target URL string, {@link URL}, or {@link RequestOptions}.
 * @param optsOrCb - Additional {@link RequestOptions} or a one-time `"response"` listener.
 * @param maybeCb - Optional one-time `"response"` listener when options are supplied as the second argument.
 * @returns The created {@link ClientRequest}.
 *
 * @example
 * ```ts
 * import { request } from "http";
 *
 * const payload = JSON.stringify({ title: "hello" });
 * const req = request(
 *   "http://127.0.0.1:8080/posts",
 *   {
 *     method: "POST",
 *     headers: {
 *       "content-type": "application/json",
 *       "content-length": payload.length,
 *     },
 *   },
 *   (res) => {
 *     res.setEncoding("utf8");
 *     let body = "";
 *     res.on("data", (chunk) => (body += chunk));
 *     res.on("end", () => console.log(res.statusCode, body));
 *   }
 * );
 * req.on("error", (err) => console.error("Request error:", err.message));
 * req.write(payload);
 * req.end();
 * ```
 */
export function request(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb?: RequestOptions | HttpResponseListener,
  maybeCb?: HttpResponseListener
): ClientRequest {
  const parsed = _parseRequestArgs(urlOrOpts, optsOrCb, maybeCb, "http:");
  return new ClientRequest(parsed.opts, parsed.cb, "http:");
}

/**
 * Convenience wrapper around {@link request} that performs an HTTP `GET` request
 * and immediately calls {@link ClientRequest.end}.
 *
 * Because `GET` requests normally carry no body, this removes the need to call `req.end()`.
 * Attach an `"error"` listener to the returned {@link ClientRequest} to handle transport failures.
 *
 * @param urlOrOpts - Target URL string, {@link URL}, or {@link RequestOptions}.
 * @param optsOrCb - Additional {@link RequestOptions} or a one-time `"response"` listener.
 * @param maybeCb - Optional one-time `"response"` listener when options are supplied as the second argument.
 * @returns The dispatched {@link ClientRequest}.
 *
 * @example
 * ```ts
 * import { get } from "http";
 *
 * const req = get("http://127.0.0.1:8080/health", (res) => {
 *   res.setEncoding("utf8");
 *   let body = "";
 *   res.on("data", (chunk) => (body += chunk));
 *   res.on("end", () => {
 *     console.log(`Status ${res.statusCode}: ${body}`);
 *   });
 * });
 * req.on("error", (err) => console.error("GET failed:", err.message));
 * ```
 */
export function get(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb?: RequestOptions | HttpResponseListener,
  maybeCb?: HttpResponseListener
): ClientRequest {
  const req = request(urlOrOpts, optsOrCb, maybeCb);
  req.end();
  return req;
}

class HttpModule {
  METHODS: string[] = METHODS;
  STATUS_CODES: Record<string, string> = STATUS_CODES;
  Agent = Agent;
  globalAgent: Agent = globalAgent;
  IncomingMessage = IncomingMessage;
  ServerResponse = ServerResponse;
  Server = Server;
  ClientRequest = ClientRequest;

  createServer(
    a?: HttpServerOptions | HttpRequestListener,
    b?: HttpRequestListener
  ): Server {
    return createServer(a, b);
  }
  request(
    urlOrOpts: string | URL | RequestOptions,
    optsOrCb?: RequestOptions | HttpResponseListener,
    maybeCb?: HttpResponseListener
  ): ClientRequest {
    return request(urlOrOpts, optsOrCb, maybeCb);
  }
  get(
    urlOrOpts: string | URL | RequestOptions,
    optsOrCb?: RequestOptions | HttpResponseListener,
    maybeCb?: HttpResponseListener
  ): ClientRequest {
    return get(urlOrOpts, optsOrCb, maybeCb);
  }
}

/** Default export providing the `http` namespace object. */
export default new HttpModule();
