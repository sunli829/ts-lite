/**
 * HTTP/2 client and server networking (`http2`), compatible with Node.js `http2`.
 *
 * Supports cleartext HTTP/2 (`h2c`) and HTTP/2 over TLS (`h2` via ALPN),
 * backed by Hyper 1.x, `h2`, and Rustls.
 *
 * @example
 * ```ts
 * import { createServer, connect, constants } from "http2";
 *
 * const server = createServer((stream, headers) => {
 *   stream.respond({ [constants.HTTP2_HEADER_STATUS]: 200 });
 *   stream.end("hello h2");
 * });
 * server.listen(0, "127.0.0.1", () => {
 *   const addr = server.address()!;
 *   const client = connect(`http://127.0.0.1:${addr.port}`);
 *   const req = client.request({ ":path": "/" });
 *   req.setEncoding("utf8");
 *   req.on("data", (chunk) => console.log(chunk));
 *   req.on("end", () => {
 *     client.close();
 *     server.close();
 *   });
 * });
 * ```
 *
 * @module
 */

import * as _net from "native:net";
import { EventEmitter } from "events";
import { Buffer } from "buffer";
import { AddressInfo } from "net";
import {
  OutgoingHttpHeaders,
  _headersArrayToRecord,
  _pemToString,
  _recordToHeadersJson,
  _unpackMetaAndBody,
} from "http";

/**
 * TLS options for creating an HTTP/2 server.
 */
export interface Http2ServerOptions {
  /** PEM-encoded TLS certificate chain (required for {@link createSecureServer}). */
  cert?: string | Buffer;
  /** PEM-encoded TLS private key (required for {@link createSecureServer}). */
  key?: string | Buffer;
}

/**
 * TLS options for establishing a client HTTP/2 session via {@link connect}.
 */
export interface Http2ConnectOptions {
  /** Optional PEM-encoded CA certificate bundle for custom TLS trust. */
  ca?: string | Buffer;
  /** Whether to verify the server TLS certificate (defaults to `true`). */
  rejectUnauthorized?: boolean;
}

/**
 * Per-stream options for {@link ClientHttp2Session.request} and {@link ServerHttp2Stream.respond}.
 */
export interface Http2StreamOptions {
  /** When `true`, immediately ends the writable side of the stream after sending headers. */
  endStream?: boolean;
}

/** Listener invoked by {@link Http2Server} when a new client stream arrives. */
export type Http2StreamListener = (stream: ServerHttp2Stream, headers: any) => void;
/** Listener invoked by {@link ClientHttp2Session} once the HTTP/2 connection is established. */
export type Http2ConnectListener = (session: ClientHttp2Session) => void;

/**
 * Standard HTTP/2 header names, nghttp2 error codes, and common HTTP status codes.
 */
export interface Http2Constants {
  /** Pseudo-header name `":status"`. */
  HTTP2_HEADER_STATUS: string;
  /** Pseudo-header name `":method"`. */
  HTTP2_HEADER_METHOD: string;
  /** Pseudo-header name `":authority"`. */
  HTTP2_HEADER_AUTHORITY: string;
  /** Pseudo-header name `":scheme"`. */
  HTTP2_HEADER_SCHEME: string;
  /** Pseudo-header name `":path"`. */
  HTTP2_HEADER_PATH: string;
  /** Header name `"content-type"`. */
  HTTP2_HEADER_CONTENT_TYPE: string;
  /** Header name `"content-length"`. */
  HTTP2_HEADER_CONTENT_LENGTH: string;
  /** HTTP/2 error code `0` (`NO_ERROR`). */
  NGHTTP2_NO_ERROR: number;
  /** HTTP/2 error code `1` (`PROTOCOL_ERROR`). */
  NGHTTP2_PROTOCOL_ERROR: number;
  /** HTTP/2 error code `2` (`INTERNAL_ERROR`). */
  NGHTTP2_INTERNAL_ERROR: number;
  /** HTTP/2 error code `8` (`CANCEL`). */
  NGHTTP2_CANCEL: number;
  /** HTTP status code `200` (`OK`). */
  HTTP_STATUS_OK: number;
  /** HTTP status code `201` (`Created`). */
  HTTP_STATUS_CREATED: number;
  /** HTTP status code `204` (`No Content`). */
  HTTP_STATUS_NO_CONTENT: number;
  /** HTTP status code `400` (`Bad Request`). */
  HTTP_STATUS_BAD_REQUEST: number;
  /** HTTP status code `404` (`Not Found`). */
  HTTP_STATUS_NOT_FOUND: number;
  /** HTTP status code `500` (`Internal Server Error`). */
  HTTP_STATUS_INTERNAL_SERVER_ERROR: number;
}

/**
 * Standard HTTP/2 header names, error codes, and HTTP status code constants.
 */
export const constants: Http2Constants = {
  HTTP2_HEADER_STATUS: ":status",
  HTTP2_HEADER_METHOD: ":method",
  HTTP2_HEADER_AUTHORITY: ":authority",
  HTTP2_HEADER_SCHEME: ":scheme",
  HTTP2_HEADER_PATH: ":path",
  HTTP2_HEADER_CONTENT_TYPE: "content-type",
  HTTP2_HEADER_CONTENT_LENGTH: "content-length",
  NGHTTP2_NO_ERROR: 0,
  NGHTTP2_PROTOCOL_ERROR: 1,
  NGHTTP2_INTERNAL_ERROR: 2,
  NGHTTP2_CANCEL: 8,
  HTTP_STATUS_OK: 200,
  HTTP_STATUS_CREATED: 201,
  HTTP_STATUS_NO_CONTENT: 204,
  HTTP_STATUS_BAD_REQUEST: 400,
  HTTP_STATUS_NOT_FOUND: 404,
  HTTP_STATUS_INTERNAL_SERVER_ERROR: 500,
};

/**
 * Bidirectional server-side HTTP/2 stream passed to {@link Http2Server} `"stream"` listeners.
 *
 * Reads the incoming request body via `"data"` and `"end"` events, and sends response
 * headers and body chunks via {@link respond}, {@link write}, and {@link end}.
 *
 * Lifecycle events:
 * - `"data"`: emitted with a {@link Buffer} (or `string` after {@link setEncoding}) if the request carries a body.
 * - `"end"`: emitted once the incoming request body has been completely delivered.
 * - `"finish"`: emitted when {@link end} completes the outgoing response.
 * - `"close"`: emitted immediately after `"finish"` when the stream closes.
 */
export class ServerHttp2Stream extends EventEmitter {
  _reqId: i32;
  /** Whether response headers have already been sent via {@link respond}. */
  headersSent: boolean = false;
  /** Whether the stream has been closed. */
  closed: boolean = false;
  /** Whether the stream has been destroyed. */
  destroyed: boolean = false;
  _encoding: string | null = null;
  _body: Buffer = Buffer.alloc(0);
  _delivered: boolean = false;

  /**
   * Creates a server HTTP/2 stream bound to an internal host request identifier.
   *
   * @param reqId - Internal request handle assigned by the host HTTP/2 engine.
   */
  constructor(reqId: i32) {
    super();
    this._reqId = reqId;
  }

  /**
   * Sets the character encoding used to decode incoming `"data"` chunks into strings.
   *
   * Call inside the `"stream"` handler before the request body is delivered to receive
   * strings instead of {@link Buffer} objects.
   *
   * @param encoding - Text encoding name (e.g. `"utf8"`).
   * @returns This stream instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "http2";
   *
   * const server = createServer((stream, headers) => {
   *   stream.setEncoding("utf8");
   *   let body = "";
   *   stream.on("data", (chunk) => (body += chunk));
   *   stream.on("end", () => {
   *     stream.respond({ ":status": 200, "content-type": "text/plain" });
   *     stream.end(`Echo (${headers[":path"]}): ${body}`);
   *   });
   * });
   * ```
   */
  setEncoding(encoding: string): ServerHttp2Stream {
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
      this.emit("end");
    });
  }

  /**
   * Sends the initial HTTP/2 response headers for this stream.
   *
   * Reads `":status"` (defaulting to `200`) for the HTTP status code and ignores any other
   * pseudo-headers. Subsequent calls after {@link headersSent} is `true` are no-ops.
   * Pass `{ endStream: true }` in `options` to immediately close the stream with no body
   * (for example, `204 No Content`).
   *
   * @param headers - Optional map of response headers including `":status"`.
   * @param options - Optional stream options (`endStream: true` closes the stream immediately).
   *
   * @example
   * ```ts
   * import { createServer, constants } from "http2";
   *
   * const server = createServer((stream, headers) => {
   *   if (headers[":method"] === "DELETE") {
   *     stream.respond({ [constants.HTTP2_HEADER_STATUS]: 204 }, { endStream: true });
   *     return;
   *   }
   *   stream.respond({
   *     [constants.HTTP2_HEADER_STATUS]: 200,
   *     "content-type": "application/json",
   *   });
   *   stream.end(JSON.stringify({ ok: true }));
   * });
   * ```
   */
  respond(headers?: OutgoingHttpHeaders, options?: Http2StreamOptions): void {
    if (this.headersSent) return;
    this.headersSent = true;
    let status = 200;
    const rec: Record<string, string> = {};
    if (headers !== undefined) {
      const ks = Object.keys(headers);
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i].toLowerCase();
        const v = headers[ks[i]];
        if (k === ":status" && v !== undefined) {
          status = Math.trunc(Number(v));
        } else if (!k.startsWith(":") && v !== undefined) {
          rec[k] = String(v);
        }
      }
    }
    _net.httpRespondHead(this._reqId, i32(status), _recordToHeadersJson(rec));
    if (options !== undefined && options.endStream === true) {
      this.end();
    }
  }

  /**
   * Writes a response body chunk to the stream, implicitly sending `{ ":status": 200 }`
   * headers if {@link respond} has not been called yet.
   *
   * @param chunk - Body chunk as a string or {@link Buffer}.
   * @param encoding - Text encoding when `chunk` is a string (defaults to `"utf8"`).
   * @returns `true` if written, or `false` if the stream is already closed.
   *
   * @example
   * ```ts
   * import { createServer } from "http2";
   *
   * const server = createServer((stream) => {
   *   stream.respond({ ":status": 200, "content-type": "text/plain" });
   *   stream.write("chunk 1\n");
   *   stream.write("chunk 2\n");
   *   stream.end();
   * });
   * ```
   */
  write(chunk: string | Buffer, encoding?: string): boolean {
    if (this.closed) return false;
    if (!this.headersSent) {
      this.respond({ ":status": 200 });
    }
    const bytes =
      chunk instanceof Buffer
        ? chunk._bytes
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8")._bytes;
    _net.httpRespondChunk(this._reqId, bytes);
    return true;
  }

  /**
   * Ends the response stream, optionally writing a final body chunk.
   *
   * Implicitly sends `{ ":status": 200 }` headers if {@link respond} was not called,
   * sets {@link closed} to `true`, emits `"finish"` and `"close"`, and invokes `cb` if
   * provided. Calling `end()` on an already-closed stream is a no-op.
   *
   * @param chunk - Optional final body chunk, or completion callback.
   * @param encoding - Text encoding for a string `chunk` (defaults to `"utf8"`), or completion callback.
   * @param cb - Optional callback invoked once the stream finishes.
   * @returns This stream instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "http2";
   *
   * const server = createServer((stream) => {
   *   stream.respond({ ":status": 200, "content-type": "text/plain" });
   *   stream.end("hello from http2\n", "utf8", () => {
   *     console.log("Stream response completed");
   *   });
   * });
   * ```
   */
  end(
    chunk?: string | Buffer | (() => void),
    encoding?: string | (() => void),
    cb?: () => void
  ): ServerHttp2Stream {
    if (this.closed) return this;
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
    if (!this.headersSent) {
      this.respond({ ":status": 200 });
    }
    this.closed = true;
    let finalBytes: u8[] = [];
    if (payload !== undefined) {
      finalBytes =
        payload instanceof Buffer
          ? payload._bytes
          : Buffer.from(payload, enc)._bytes;
    }
    _net.httpRespondEnd(this._reqId, finalBytes);
    this.emit("finish");
    this.emit("close");
    if (done !== undefined) done();
    return this;
  }

  /**
   * Closes the stream if it has not already been closed.
   */
  close(): void {
    if (!this.closed) {
      this.end();
    }
  }
}

/**
 * Asynchronous HTTP/2 server supporting cleartext (`h2c`) or TLS (`h2` via ALPN) modes.
 *
 * For each incoming HTTP/2 request, emits `"stream"` with `(stream: ServerHttp2Stream, headers)`
 * where `headers` contains the lowercased regular headers plus `":method"`, `":path"`,
 * `":scheme"`, and `":authority"` pseudo-headers.
 *
 * Lifecycle events:
 * - `"listening"`: emitted asynchronously once {@link listen} binds the port.
 * - `"stream"`: emitted for each incoming client stream.
 * - `"error"`: emitted on server transport errors.
 * - `"close"`: emitted once {@link close} stops accepting connections.
 */
export class Http2Server extends EventEmitter {
  _id: i32 = -1;
  _closed: boolean = false;
  _mode: string;
  _cert: string;
  _key: string;
  /** Whether the server is currently bound and accepting incoming streams. */
  listening: boolean = false;

  /**
   * Creates a new `Http2Server`.
   *
   * @param mode - Transport mode (`"h2c"` for cleartext or `"h2"` for TLS).
   * @param options - Optional {@link Http2ServerOptions} or initial `"stream"` listener.
   * @param onStreamListener - Optional `"stream"` listener when options are provided first.
   */
  constructor(
    mode: string,
    options?: Http2ServerOptions | Http2StreamListener,
    onStreamListener?: Http2StreamListener
  ) {
    super();
    this._mode = mode;
    this._cert = "";
    this._key = "";
    if (typeof options === "function") {
      this.on("stream", options);
    } else if (options !== undefined) {
      if (options.cert !== undefined) {
        this._cert = _pemToString(options.cert);
      }
      if (options.key !== undefined) {
        this._key = _pemToString(options.key);
      }
      if (onStreamListener !== undefined) {
        this.on("stream", onStreamListener);
      }
    }
  }

  /**
   * Binds the server and begins accepting HTTP/2 connections.
   *
   * Defaults to port `0` (OS-assigned ephemeral port) and host `"127.0.0.1"`. Emits
   * `"listening"` asynchronously on the next microtask and begins dispatching `"stream"` events.
   *
   * @param port - TCP port to bind (`0` or omitted assigns an ephemeral port).
   * @param hostOrCb - Hostname or IP address to bind (defaults to `"127.0.0.1"`), or a one-time `"listening"` callback.
   * @param maybeCb - Optional one-time `"listening"` callback when a host is provided.
   * @returns This server instance for chaining.
   * @throws {Error} If TLS configuration is invalid or the TCP port cannot be bound.
   *
   * @example
   * ```ts
   * import { createServer } from "http2";
   *
   * const server = createServer((stream) => {
   *   stream.respond({ ":status": 200 });
   *   stream.end("ok");
   * });
   * server.listen(0, "127.0.0.1", () => {
   *   const addr = server.address()!;
   *   console.log(`HTTP/2 server listening on ${addr.address}:${addr.port}`);
   * });
   * ```
   */
  listen(
    port?: number,
    hostOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Http2Server {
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
    this._id = _net.httpServerListen(host, i32(p), this._mode, this._cert, this._key);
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
        const meta: any = unpacked.meta;
        const rec = _headersArrayToRecord(meta.headers);
        const headers: any = {};
        const rks = Object.keys(rec);
        for (let i = 0; i < rks.length; i++) {
          headers[rks[i]] = rec[rks[i]];
        }
        headers[":method"] = String(meta.method);
        headers[":path"] = String(meta.url);
        headers[":scheme"] = String(meta.scheme);
        headers[":authority"] = String(meta.authority);
        const stream = new ServerHttp2Stream(i32(Math.trunc(Number(meta.req_id))));
        this.emit("stream", stream, headers);
        stream._deliver(unpacked.body);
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
   * if not currently listening.
   *
   * @returns The server's {@link AddressInfo}, or `null` when closed or unbound.
   *
   * @example
   * ```ts
   * import { createServer } from "http2";
   *
   * const server = createServer();
   * server.listen(0, "127.0.0.1", () => {
   *   console.log(server.address());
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
   * Stops the server from accepting new connections and emits a `"close"` event.
   *
   * Calling `close()` on an already-closed server is a no-op.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
   * @returns This server instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "http2";
   *
   * const server = createServer();
   * server.listen(0, "127.0.0.1", () => {
   *   server.close(() => console.log("HTTP/2 server closed"));
   * });
   * ```
   */
  close(cb?: () => void): Http2Server {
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
 * Client-side HTTP/2 request/response stream returned by {@link ClientHttp2Session.request}.
 *
 * For bodyless methods (`GET`, `HEAD`, `DELETE`), the request is automatically ended on the
 * next microtask unless `{ endStream: false }` is passed. For methods with a body (`POST`,
 * `PUT`, `PATCH`), write chunks via {@link write} and dispatch with {@link end}.
 *
 * Lifecycle events:
 * - `"response"`: emitted with response headers object including numeric `":status"`.
 * - `"data"`: emitted with response body `Buffer` (or `string` after {@link setEncoding}).
 * - `"end"`: emitted once the full response body has been delivered.
 * - `"close"`: emitted after `"end"` or `"error"` once the stream terminates.
 * - `"error"`: emitted if the request fails.
 *
 * @example
 * ```ts
 * import { connect } from "http2";
 *
 * const client = connect("http://127.0.0.1:8080");
 * const req = client.request({ ":method": "POST", ":path": "/submit", "content-type": "application/json" });
 * req.setEncoding("utf8");
 * req.on("response", (headers) => {
 *   console.log("Status:", headers[":status"]);
 * });
 * let body = "";
 * req.on("data", (chunk) => (body += chunk));
 * req.on("end", () => {
 *   console.log("Body:", body);
 *   client.close();
 * });
 * req.end(JSON.stringify({ message: "hello h2" }));
 * ```
 */
export class ClientHttp2Stream extends EventEmitter {
  _session: ClientHttp2Session;
  _method: string;
  _path: string;
  _headers: Record<string, string>;
  _bodyChunks: Buffer[] = [];
  _encoding: string | null = null;
  _ended: boolean = false;
  /** Whether the stream has completed and closed. */
  closed: boolean = false;

  /**
   * Creates a client HTTP/2 stream associated with `session`.
   *
   * @param session - Parent {@link ClientHttp2Session}.
   * @param method - HTTP request method (e.g. `"GET"`, `"POST"`).
   * @param path - Request path and query string.
   * @param headers - Lowercased outgoing request headers.
   * @param endStream - When `true`, automatically calls {@link end} on the next microtask.
   */
  constructor(
    session: ClientHttp2Session,
    method: string,
    path: string,
    headers: Record<string, string>,
    endStream: boolean
  ) {
    super();
    this._session = session;
    this._method = method;
    this._path = path;
    this._headers = headers;
    if (endStream) {
      Promise.resolve(undefined).then(() => {
        if (!this._ended) {
          this.end();
        }
      });
    }
  }

  /**
   * Sets the character encoding used to decode incoming response `"data"` chunks into strings.
   *
   * Call before the response body is delivered to receive decoded strings instead of
   * {@link Buffer} objects.
   *
   * @param encoding - Text encoding name (e.g. `"utf8"`).
   * @returns This stream instance for chaining.
   *
   * @example
   * ```ts
   * import { connect } from "http2";
   *
   * const client = connect("http://127.0.0.1:8080");
   * const req = client.request({ ":path": "/hello" });
   * req.setEncoding("utf8");
   * req.on("data", (text) => console.log(text));
   * req.on("end", () => client.close());
   * ```
   */
  setEncoding(encoding: string): ClientHttp2Stream {
    this._encoding = encoding;
    return this;
  }

  /**
   * Appends a chunk of data to the outgoing HTTP/2 request body buffer.
   *
   * Buffered chunks are sent together when {@link end} is called.
   *
   * @param chunk - Body chunk as a string or {@link Buffer}.
   * @param encoding - Text encoding when `chunk` is a string (defaults to `"utf8"`).
   * @returns `true` if buffered, or `false` if {@link end} was already called.
   *
   * @example
   * ```ts
   * import { connect } from "http2";
   *
   * const client = connect("http://127.0.0.1:8080");
   * const req = client.request({ ":method": "POST", ":path": "/upload" });
   * req.write("first line\n");
   * req.write("second line\n");
   * req.end();
   * ```
   */
  write(chunk: string | Buffer, encoding?: string): boolean {
    if (this._ended) return false;
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8");
    this._bodyChunks.push(buf);
    return true;
  }

  /**
   * Finishes the outgoing request body and dispatches the HTTP/2 request over the parent
   * {@link ClientHttp2Session}.
   *
   * Waits for the session's connection handshake if still in progress, sends the request,
   * and emits `"response"`, `"data"`, `"end"`, and `"close"` (or `"error"` and `"close"`
   * on failure). Subsequent calls after the stream has ended are no-ops.
   *
   * @param chunk - Optional final body chunk, or completion callback.
   * @param encoding - Text encoding for a string `chunk` (defaults to `"utf8"`), or completion callback.
   * @param cb - Optional callback invoked once the response completes.
   * @returns This stream instance for chaining.
   *
   * @example
   * ```ts
   * import { connect } from "http2";
   *
   * const client = connect("http://127.0.0.1:8080");
   * const req = client.request({ ":method": "POST", ":path": "/items" });
   * req.on("response", (headers) => console.log("Status:", headers[":status"]));
   * req.end(JSON.stringify({ name: "item-1" }), "utf8", () => {
   *   client.close();
   * });
   * ```
   */
  end(
    chunk?: string | Buffer | (() => void),
    encoding?: string | (() => void),
    cb?: () => void
  ): ClientHttp2Stream {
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
    this._dispatch(body, done);
    return this;
  }

  private async _dispatch(body: Buffer, cb?: () => void): Promise<void> {
    try {
      const sid = await this._session._ensureConnected();
      const packed = await _net.h2Request(
        sid,
        this._method,
        this._path,
        _recordToHeadersJson(this._headers),
        body._bytes
      );
      const unpacked = _unpackMetaAndBody(packed);
      const meta: any = unpacked.meta;
      const rec = _headersArrayToRecord(meta.headers);
      const respHeaders: any = {};
      const rks = Object.keys(rec);
      for (let i = 0; i < rks.length; i++) {
        respHeaders[rks[i]] = rec[rks[i]];
      }
      respHeaders[":status"] = Number(meta.status);
      this.emit("response", respHeaders);
      if (unpacked.body.length > 0) {
        const enc = this._encoding;
        if (enc !== null) {
          this.emit("data", unpacked.body.toString(enc));
        } else {
          this.emit("data", unpacked.body);
        }
      }
      this.closed = true;
      this.emit("end");
      this.emit("close");
      if (cb !== undefined) cb();
    } catch (e) {
      this.closed = true;
      this.emit("error", e);
      this.emit("close");
    }
  }
}

/**
 * Multiplexed HTTP/2 client session connected to a remote authority.
 *
 * Emits `"connect"` (`(session: ClientHttp2Session)`), `"error"`, and `"close"` events.
 */
export class ClientHttp2Session extends EventEmitter {
  _url: string;
  _ca: string;
  _rejectUnauthorized: boolean;
  _connectPromise: Promise<i32>;
  _id: i32 = -1;
  /** Negotiated TLS ALPN protocol (e.g. `"h2"`), or `""` for cleartext connections. */
  alpnProtocol: string = "";
  /** Whether the session has been closed. */
  closed: boolean = false;
  /** Whether the session has been destroyed. */
  destroyed: boolean = false;

  /**
   * Establishes a new `ClientHttp2Session` to `authority`.
   *
   * @param authority - Remote HTTP/2 origin URL (e.g. `"https://127.0.0.1:8443"` or `"http://127.0.0.1:8080"`).
   * @param options - Optional TLS configuration.
   * @param listener - Optional one-time `"connect"` listener.
   */
  constructor(
    authority: string,
    options?: Http2ConnectOptions,
    listener?: Http2ConnectListener
  ) {
    super();
    this._url = authority;
    this._ca = "";
    this._rejectUnauthorized = true;
    if (options !== undefined) {
      if (options.ca !== undefined) {
        this._ca = _pemToString(options.ca);
      }
      if (options.rejectUnauthorized === false) {
        this._rejectUnauthorized = false;
      }
    }
    if (listener !== undefined) {
      this.once("connect", listener);
    }
    this._connectPromise = _net.h2Connect(this._url, this._ca, this._rejectUnauthorized);
    this._connectPromise
      .then((sid: i32) => {
        this._id = sid;
        this.alpnProtocol = _net.h2SessionAlpn(sid);
        this.emit("connect", this);
      })
      .catch((err: Error) => {
        this.emit("error", err);
      });
  }

  /** @internal */
  async _ensureConnected(): Promise<i32> {
    if (this._id > 0) return this._id;
    const sid = await this._connectPromise;
    this._id = sid;
    return sid;
  }

  /**
   * Opens a new HTTP/2 request stream multiplexed over this session.
   *
   * Reads `":method"` (default `"GET"`) and `":path"` (default `"/"`) from `headers`, and
   * forwards all non-pseudo headers lowercased. Automatically sets `endStream: true` for
   * `GET`, `HEAD`, and `DELETE` requests so they dispatch automatically on the next microtask;
   * for `POST`/`PUT`/`PATCH` (or when `options.endStream` is `false`), call
   * {@link ClientHttp2Stream.end} to transmit the request.
   *
   * @param headers - Request pseudo-headers (`":method"`, `":path"`) and regular headers.
   * @param options - Optional stream configuration (`endStream`).
   * @returns The newly created {@link ClientHttp2Stream}.
   *
   * @example
   * ```ts
   * import { connect, constants } from "http2";
   *
   * const client = connect("http://127.0.0.1:8080");
   * const req = client.request({
   *   [constants.HTTP2_HEADER_METHOD]: "GET",
   *   [constants.HTTP2_HEADER_PATH]: "/api/version",
   *   accept: "application/json",
   * });
   * req.setEncoding("utf8");
   * req.on("response", (headers) => console.log("HTTP/2 status:", headers[":status"]));
   * req.on("data", (chunk) => console.log(chunk));
   * req.on("end", () => client.close());
   * ```
   */
  request(
    headers?: OutgoingHttpHeaders,
    options?: Http2StreamOptions
  ): ClientHttp2Stream {
    let method = "GET";
    let path = "/";
    const rec: Record<string, string> = {};
    if (headers !== undefined) {
      const ks = Object.keys(headers);
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i].toLowerCase();
        const v = headers[ks[i]];
        if (k === ":method" && v !== undefined) {
          method = String(v).toUpperCase();
        } else if (k === ":path" && v !== undefined) {
          path = String(v);
        } else if (!k.startsWith(":") && v !== undefined) {
          rec[k] = String(v);
        }
      }
    }
    let endStream = method === "GET" || method === "HEAD" || method === "DELETE";
    if (options !== undefined && options.endStream !== undefined) {
      endStream = options.endStream === true;
    }
    return new ClientHttp2Stream(this, method, path, rec, endStream);
  }

  /**
   * Closes the HTTP/2 session, releases its underlying connection, and emits `"close"`.
   *
   * Calling `close()` on an already-closed session is a no-op.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
   *
   * @example
   * ```ts
   * import { connect } from "http2";
   *
   * const client = connect("http://127.0.0.1:8080");
   * client.on("connect", () => {
   *   client.close(() => console.log("HTTP/2 session closed"));
   * });
   * ```
   */
  close(cb?: () => void): void {
    if (cb !== undefined) {
      this.once("close", cb);
    }
    if (this.closed) return;
    this.closed = true;
    this.destroyed = true;
    const sid = this._id;
    this._id = -1;
    if (sid > 0) {
      _net.h2Close(sid);
    }
    this.emit("close");
  }

  /**
   * Immediately terminates the HTTP/2 session (alias for {@link close}).
   */
  destroy(): void {
    this.close();
  }
}

/**
 * Creates a cleartext HTTP/2 (`h2c`) {@link Http2Server}.
 *
 * Use for local services or behind a TLS-terminating proxy; for TLS-encrypted HTTP/2 with
 * ALPN `"h2"`, use {@link createSecureServer}. Call {@link Http2Server.listen} to start
 * accepting incoming streams.
 *
 * @param options - Optional {@link Http2ServerOptions} or initial `"stream"` listener.
 * @param onStreamListener - Optional `"stream"` listener when options are provided first.
 * @returns The newly created cleartext {@link Http2Server}.
 *
 * @example
 * ```ts
 * import { createServer, constants } from "http2";
 *
 * const server = createServer((stream, headers) => {
 *   stream.respond({
 *     [constants.HTTP2_HEADER_STATUS]: constants.HTTP_STATUS_OK,
 *     "content-type": "text/plain",
 *   });
 *   stream.end(`Hello ${headers[":path"]}`);
 * });
 * server.listen(8080, "127.0.0.1");
 * ```
 */
export function createServer(
  options?: Http2ServerOptions | Http2StreamListener,
  onStreamListener?: Http2StreamListener
): Http2Server {
  return new Http2Server("h2c", options, onStreamListener);
}

/**
 * Creates a TLS-encrypted HTTP/2 (`h2` ALPN) {@link Http2Server}.
 *
 * Requires PEM-encoded `cert` and `key` in `options`. Advertises `"h2"` via TLS ALPN and
 * emits `"stream"` for each incoming HTTP/2 request stream.
 *
 * @param options - TLS options containing PEM-encoded `cert` and `key`.
 * @param onStreamListener - Optional `"stream"` listener receiving `(stream, headers)`.
 * @returns The newly created secure {@link Http2Server}.
 *
 * @example
 * ```ts
 * import { createSecureServer, constants } from "http2";
 * import { readFileSync } from "fs";
 *
 * const server = createSecureServer(
 *   {
 *     cert: readFileSync("server-cert.pem"),
 *     key: readFileSync("server-key.pem"),
 *   },
 *   (stream, headers) => {
 *     stream.respond({
 *       [constants.HTTP2_HEADER_STATUS]: 200,
 *       "content-type": "application/json",
 *     });
 *     stream.end(JSON.stringify({ path: headers[":path"] }));
 *   }
 * );
 * server.listen(8443, "127.0.0.1");
 * ```
 */
export function createSecureServer(
  options: Http2ServerOptions,
  onStreamListener?: Http2StreamListener
): Http2Server {
  return new Http2Server("h2", options, onStreamListener);
}

/**
 * Connects to a remote HTTP/2 server and returns a multiplexed {@link ClientHttp2Session}.
 *
 * Use `"http://..."` for cleartext `h2c` servers or `"https://..."` for TLS `h2` servers.
 * You can call {@link ClientHttp2Session.request} immediately on the returned session; requests
 * automatically wait for the underlying connection handshake to complete.
 *
 * @param authority - Remote HTTP/2 origin URL (e.g. `"https://127.0.0.1:8443"` or `"http://127.0.0.1:8080"`).
 * @param optionsOrListener - Optional {@link Http2ConnectOptions} (`ca`, `rejectUnauthorized`) or a `"connect"` listener.
 * @param maybeListener - Optional `"connect"` listener when options are provided as the second argument.
 * @returns The newly created {@link ClientHttp2Session}.
 *
 * @example
 * ```ts
 * import { connect } from "http2";
 * import { readFileSync } from "fs";
 *
 * const session = connect(
 *   "https://127.0.0.1:8443",
 *   { ca: readFileSync("ca-cert.pem") },
 *   (s) => {
 *     console.log("Connected with ALPN:", s.alpnProtocol);
 *   }
 * );
 * session.on("error", (err) => console.error("Session error:", err.message));
 *
 * const req = session.request({ ":path": "/status" });
 * req.setEncoding("utf8");
 * req.on("data", (chunk) => console.log(chunk));
 * req.on("end", () => session.close());
 * ```
 */
export function connect(
  authority: string,
  optionsOrListener?: Http2ConnectOptions | Http2ConnectListener,
  maybeListener?: Http2ConnectListener
): ClientHttp2Session {
  let opts: Http2ConnectOptions | undefined = undefined;
  let listener: Http2ConnectListener | undefined = undefined;
  if (typeof optionsOrListener === "function") {
    listener = optionsOrListener;
  } else {
    opts = optionsOrListener;
    listener = maybeListener;
  }
  return new ClientHttp2Session(authority, opts, listener);
}

class Http2Module {
  constants: Http2Constants = constants;
  Http2Server = Http2Server;
  ServerHttp2Stream = ServerHttp2Stream;
  ClientHttp2Session = ClientHttp2Session;
  ClientHttp2Stream = ClientHttp2Stream;

  createServer(
    options?: Http2ServerOptions | Http2StreamListener,
    listener?: Http2StreamListener
  ): Http2Server {
    return createServer(options, listener);
  }
  createSecureServer(
    options: Http2ServerOptions,
    listener?: Http2StreamListener
  ): Http2Server {
    return createSecureServer(options, listener);
  }
  connect(
    authority: string,
    opts?: Http2ConnectOptions | Http2ConnectListener,
    listener?: Http2ConnectListener
  ): ClientHttp2Session {
    return connect(authority, opts, listener);
  }
}

/** Default export providing the `http2` namespace object. */
export default new Http2Module();
