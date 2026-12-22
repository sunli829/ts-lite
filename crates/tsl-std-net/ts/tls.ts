/**
 * Asynchronous TLS/SSL encrypted sockets and servers (`tls`),
 * compatible with Node.js `tls`.
 *
 * Backed by `rustls` and `tokio-rustls` with support for custom CA bundles,
 * SNI (`servername`), and ALPN protocol negotiation.
 *
 * @example
 * ```ts
 * import { createServer, connect } from "tls";
 *
 * const server = createServer({ cert, key }, (socket) => {
 *   socket.write("welcome");
 *   socket.end();
 * });
 * server.listen(0, "127.0.0.1", () => {
 *   const addr = server.address()!;
 *   const client = connect({ port: addr.port, host: "127.0.0.1", ca }, () => {
 *     client.setEncoding("utf8");
 *     client.on("data", (msg) => console.log(msg));
 *     client.on("end", () => server.close());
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

/** Default minimum supported TLS protocol version (`"TLSv1.2"`). */
export const DEFAULT_MIN_VERSION: string = "TLSv1.2";
/** Default maximum supported TLS protocol version (`"TLSv1.3"`). */
export const DEFAULT_MAX_VERSION: string = "TLSv1.3";

/** PEM-encoded certificate or key material as a string, {@link Buffer}, or array thereof. */
export type TlsPem = string | Buffer | (string | Buffer)[];

/**
 * Configuration options for creating a TLS {@link Server}.
 */
export interface TlsServerOptions {
  /** PEM-encoded server certificate chain. */
  cert?: TlsPem;
  /** PEM-encoded server private key. */
  key?: TlsPem;
  /** Ordered list of ALPN protocol identifiers advertised by the server (e.g. `["h2", "http/1.1"]`). */
  ALPNProtocols?: string[];
}

/**
 * Configuration options for initiating an outgoing TLS client connection via {@link connect}.
 */
export interface TlsConnectOptions {
  /** Remote server hostname or IP address (defaults to `"127.0.0.1"`). */
  host?: string;
  /** Remote TCP port (defaults to `443`). */
  port?: number;
  /** Server Name Indication (SNI) hostname sent during the TLS handshake. */
  servername?: string;
  /** Optional PEM-encoded CA certificate(s) to trust in place of system roots. */
  ca?: TlsPem;
  /** Whether to reject servers with untrusted or invalid certificates (defaults to `true`). */
  rejectUnauthorized?: boolean;
  /** Ordered list of ALPN protocol identifiers offered during the handshake. */
  ALPNProtocols?: string[];
}

function pemToString(val?: TlsPem): string {
  if (val === undefined) return "";
  if (val instanceof Buffer) return val.toString("utf8");
  if (typeof val === "string") return val;
  let out = "";
  for (let i = 0; i < val.length; i++) {
    const item = val[i];
    out += (item instanceof Buffer ? item.toString("utf8") : item) + "\n";
  }
  return out;
}

function alpnToCsv(val?: string[]): string {
  if (val === undefined) return "";
  return val.join(",");
}

/**
 * Bidirectional TLS-encrypted stream socket.
 *
 * Wraps an active Rustls session created either by {@link connect} (client side) or
 * accepted by a {@link Server} (server side). Inspect {@link authorized} and
 * {@link alpnProtocol} after the TLS handshake completes.
 *
 * Lifecycle events:
 * - `"secureConnect"`: emitted on client sockets once the TLS handshake succeeds.
 * - `"data"`: emitted with decrypted `Buffer` chunks (or `string` after {@link setEncoding}).
 * - `"end"`: emitted when the peer sends TLS close_notify / EOF.
 * - `"finish"`: emitted after {@link end} shuts down the write half.
 * - `"error"`: emitted on TLS handshake, read, or write errors.
 * - `"close"`: emitted once {@link destroy} closes the connection.
 *
 * @example
 * ```ts
 * import { connect } from "tls";
 *
 * const socket = connect(
 *   { host: "example.com", port: 443, servername: "example.com", ALPNProtocols: ["http/1.1"] },
 *   () => {
 *     console.log("Authorized:", socket.authorized);
 *     console.log("ALPN protocol:", socket.alpnProtocol);
 *     socket.end("GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n");
 *   }
 * );
 * socket.setEncoding("utf8");
 * socket.on("data", (chunk) => console.log(chunk));
 * ```
 */
export class TLSSocket extends EventEmitter {
  _id: number;
  /** Always `true` on `TLSSocket` instances, indicating TLS encryption is active. */
  encrypted: boolean = true;
  /** `true` if the peer certificate was successfully verified against trusted CAs. */
  authorized: boolean = false;
  /** Negotiated ALPN protocol string, or `false` if no ALPN protocol was negotiated. */
  alpnProtocol: string | boolean = false;
  /** Whether the socket has been destroyed. */
  destroyed: boolean = false;
  /** Local IP address bound to this connection. */
  localAddress: string = "";
  /** Local TCP port bound to this connection. */
  localPort: number = 0;
  /** Remote peer IP address. */
  remoteAddress: string = "";
  /** Remote peer TCP port. */
  remotePort: number = 0;
  /** Remote peer address family (`"IPv4"` or `"IPv6"`). */
  remoteFamily: string = "";
  _encoding: string | null = null;
  _reading: boolean = false;

  /**
   * Creates a new `TLSSocket`, optionally wrapping an existing host TLS connection handle.
   *
   * @param id - Optional internal TLS connection handle.
   */
  constructor(id?: number) {
    super();
    this._id = id !== undefined ? id : -1;
    if (this._id > 0) {
      this._refreshInfo();
      this._startReading();
    }
  }

  /** @internal */
  _refreshInfo(): void {
    if (this._id <= 0) return;
    const info = _net.tlsConnInfo(this._id);
    if (info.length >= 8) {
      this.localAddress = info[0];
      this.localPort = Number(info[2]);
      this.remoteAddress = info[3];
      this.remoteFamily = info[4];
      this.remotePort = Number(info[5]);
      this.alpnProtocol = info[6] !== "" ? info[6] : false;
      this.authorized = info[7] === "1";
    }
  }

  /**
   * Sets the character encoding used to decode incoming decrypted `"data"` chunks into strings.
   *
   * By default, `"data"` emits raw {@link Buffer} objects.
   *
   * @param encoding - Text encoding name (e.g. `"utf8"`, `"ascii"`, `"hex"`).
   * @returns This socket instance for chaining.
   *
   * @example
   * ```ts
   * import { connect } from "tls";
   *
   * const client = connect({ host: "example.com", port: 443 });
   * client.setEncoding("utf8");
   * client.on("data", (text) => console.log(text));
   * ```
   */
  setEncoding(encoding: string): TLSSocket {
    this._encoding = encoding;
    return this;
  }

  /** @internal */
  _startReading(): void {
    if (this._reading || this._id <= 0) return;
    this._reading = true;
    this._readLoop();
  }

  private async _readLoop(): Promise<void> {
    while (!this.destroyed && this._id > 0) {
      try {
        const bytes = await _net.tlsRead(this._id);
        if (bytes.length === 0) {
          this.emit("end");
          if (!this.destroyed) {
            this.destroy();
          }
          return;
        }
        const buf = new Buffer(bytes);
        const enc = this._encoding;
        if (enc !== null) {
          this.emit("data", buf.toString(enc));
        } else {
          this.emit("data", buf);
        }
      } catch (e) {
        if (!this.destroyed) {
          this.emit("error", e);
          this.destroy();
        }
        return;
      }
    }
  }

  /**
   * Encrypts and writes data to the TLS connection.
   *
   * String payloads are encoded using `encodingOrCb` (defaulting to `"utf8"`). If the write
   * fails, an `"error"` event is emitted on the socket.
   *
   * @param data - Payload as a string or {@link Buffer}.
   * @param encodingOrCb - Text encoding for a string payload (defaults to `"utf8"`), or a completion callback.
   * @param maybeCb - Optional callback invoked once the write completes.
   * @returns `true` if queued, or `false` if the socket is destroyed or not yet connected.
   *
   * @example
   * ```ts
   * import { connect } from "tls";
   *
   * const client = connect({ host: "127.0.0.1", port: 8443, rejectUnauthorized: false }, () => {
   *   client.write("PING\n", "utf8", () => {
   *     console.log("Encrypted payload sent");
   *   });
   * });
   * ```
   */
  write(
    data: string | Buffer,
    encodingOrCb?: string | (() => void),
    maybeCb?: () => void
  ): boolean {
    if (this.destroyed || this._id <= 0) return false;
    let enc = "utf8";
    let cb: (() => void) | undefined = undefined;
    if (typeof encodingOrCb === "string") {
      enc = encodingOrCb;
      cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    const bytes = data instanceof Buffer ? data._raw() : Buffer.from(data, enc)._raw();
    const onDone = cb;
    _net
      .tlsWrite(this._id, bytes)
      .then(() => {
        if (onDone !== undefined) onDone!();
      })
      .catch((err: Error) => {
        this.emit("error", err);
      });
    return true;
  }

  /**
   * Half-closes the TLS connection after optionally writing a final payload chunk.
   *
   * Sends a TLS write-half shutdown once any final payload is flushed, emits `"finish"`,
   * and invokes the completion callback if provided.
   *
   * @param data - Optional final payload chunk, or completion callback.
   * @param encodingOrCb - Text encoding for a string payload (defaults to `"utf8"`), or completion callback.
   * @param maybeCb - Optional callback invoked once shutdown finishes.
   * @returns This socket instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "tls";
   *
   * const server = createServer({ cert, key }, (socket) => {
   *   socket.end("TLS hello\n", "utf8", () => {
   *     console.log("Response finished");
   *   });
   * });
   * ```
   */
  end(
    data?: string | Buffer | (() => void),
    encodingOrCb?: string | (() => void),
    maybeCb?: () => void
  ): TLSSocket {
    const id = this._id;
    let cb: (() => void) | undefined = undefined;
    let payload: string | Buffer | undefined = undefined;
    if (typeof data === "function") {
      cb = data;
    } else {
      payload = data;
      if (typeof encodingOrCb === "function") {
        cb = encodingOrCb;
      } else {
        cb = maybeCb;
      }
    }
    const onDone = cb;
    if (payload !== undefined) {
      this.write(payload, typeof encodingOrCb === "string" ? encodingOrCb : "utf8", () => {
        if (id > 0) _net.tlsShutdownWrite(id);
        this.emit("finish");
        if (onDone !== undefined) onDone!();
      });
    } else {
      if (id > 0) _net.tlsShutdownWrite(id);
      this.emit("finish");
      if (onDone !== undefined) onDone();
    }
    return this;
  }

  /**
   * Immediately closes the underlying TLS connection and emits `"close"` with `false`.
   *
   * Calling `destroy()` on an already-destroyed socket is a no-op.
   *
   * @returns This socket instance for chaining.
   *
   * @example
   * ```ts
   * import { connect } from "tls";
   *
   * const client = connect({ host: "127.0.0.1", port: 8443, rejectUnauthorized: false });
   * client.on("close", () => console.log("TLS socket closed"));
   * client.destroy();
   * ```
   */
  destroy(): TLSSocket {
    if (this.destroyed) return this;
    this.destroyed = true;
    const id = this._id;
    this._id = -1;
    if (id > 0) {
      _net.tlsClose(id);
    }
    this.emit("close", false);
    return this;
  }

  /**
   * Returns the bound local IP address, address family, and port of this TLS socket.
   *
   * @returns Local {@link AddressInfo} (`address`, `family`, `port`) for this socket.
   *
   * @example
   * ```ts
   * import { connect } from "tls";
   *
   * const client = connect({ host: "127.0.0.1", port: 8443, rejectUnauthorized: false }, () => {
   *   const local = client.address();
   *   console.log(`Local TLS endpoint: ${local.address}:${local.port}`);
   *   client.end();
   * });
   * ```
   */
  address(): AddressInfo {
    return {
      address: this.localAddress,
      family: this.remoteFamily !== "" ? this.remoteFamily : "IPv4",
      port: this.localPort,
    };
  }
}

/**
 * Asynchronous TLS server accepting encrypted client connections.
 *
 * Performs the Rustls server handshake (including optional ALPN negotiation) for each
 * incoming TCP connection before emitting `"secureConnection"` with a {@link TLSSocket}.
 *
 * Lifecycle events:
 * - `"listening"`: emitted asynchronously once {@link listen} binds the port.
 * - `"secureConnection"`: emitted with `(socket: TLSSocket)` after a client completes the TLS handshake.
 * - `"tlsClientError"`: emitted with `(err: Error)` if a client fails the TLS handshake.
 * - `"close"`: emitted once {@link close} stops accepting connections.
 */
export class Server extends EventEmitter {
  _id: number = -1;
  _closed: boolean = false;
  _cert: string;
  _key: string;
  _alpn: string;
  /** Whether the server is currently bound and accepting incoming TLS connections. */
  listening: boolean = false;

  /**
   * Creates a new TLS `Server`.
   *
   * @param options - TLS configuration containing PEM-encoded `cert`, `key`, and optional `ALPNProtocols`.
   * @param secureConnectionListener - Optional listener attached to the `"secureConnection"` event.
   */
  constructor(
    options?: TlsServerOptions,
    secureConnectionListener?: (socket: TLSSocket) => void
  ) {
    super();
    this._cert = options !== undefined ? pemToString(options.cert) : "";
    this._key = options !== undefined ? pemToString(options.key) : "";
    this._alpn = options !== undefined ? alpnToCsv(options.ALPNProtocols) : "";
    if (secureConnectionListener !== undefined) {
      this.on("secureConnection", secureConnectionListener);
    }
  }

  /**
   * Binds the server and begins listening for incoming TLS connections.
   *
   * Defaults to port `0` (OS-assigned ephemeral port) and host `"127.0.0.1"`. Emits
   * `"listening"` asynchronously on the next microtask and begins accepting TLS clients.
   *
   * @param port - TCP port to bind (`0` or omitted assigns an ephemeral port).
   * @param hostOrCb - Hostname or IP address to bind (defaults to `"127.0.0.1"`), or a one-time `"listening"` callback.
   * @param maybeCb - Optional one-time `"listening"` callback when a host is provided.
   * @returns This server instance for chaining.
   * @throws {Error} If the TLS certificate/key configuration is invalid or the TCP port cannot be bound.
   *
   * @example
   * ```ts
   * import { createServer } from "tls";
   *
   * const server = createServer({ cert, key }, (socket) => {
   *   socket.end("secure greeting\n");
   * });
   * server.listen(0, "127.0.0.1", () => {
   *   const addr = server.address()!;
   *   console.log(`TLS server listening on ${addr.address}:${addr.port}`);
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
    this._id = _net.tlsListen(host, f64(p), this._cert, this._key, this._alpn);
    this.listening = true;
    this._closed = false;
    Promise.resolve(undefined).then(() => {
      this.emit("listening");
    });
    this._acceptLoop();
    return this;
  }

  private async _acceptLoop(): Promise<void> {
    while (!this._closed && this._id > 0) {
      try {
        const cid = await _net.tlsAccept(this._id);
        if (cid <= 0) return;
        const sock = new TLSSocket(cid);
        this.emit("secureConnection", sock);
      } catch (e) {
        if (!this._closed) {
          this.emit("tlsClientError", e);
        }
      }
    }
  }

  /**
   * Returns the bound local address, address family, and port of the server, or `null` if not listening.
   *
   * @returns The server's {@link AddressInfo}, or `null` when closed or not yet bound.
   *
   * @example
   * ```ts
   * import { createServer } from "tls";
   *
   * const server = createServer({ cert, key });
   * server.listen(0, "127.0.0.1", () => {
   *   console.log(server.address());
   *   server.close();
   * });
   * ```
   */
  address(): AddressInfo | null {
    if (this._id <= 0) return null;
    const info = _net.tlsListenerAddr(this._id);
    return {
      address: info[0],
      family: info[1],
      port: Number(info[2]),
    };
  }

  /**
   * Stops the server from accepting new TLS connections and emits `"close"`.
   *
   * Calling `close()` on an already-closed server is a no-op.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
   * @returns This server instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "tls";
   *
   * const server = createServer({ cert, key });
   * server.listen(0, "127.0.0.1", () => {
   *   server.close(() => console.log("TLS server closed"));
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
      _net.tlsListenerClose(id);
    }
    this.emit("close");
    return this;
  }
}

/**
 * Creates a new TLS {@link Server} configured with PEM-encoded certificate and key material.
 *
 * Optionally advertises ALPN protocols via `options.ALPNProtocols`. Call {@link Server.listen}
 * to start accepting incoming TLS connections.
 *
 * @param options - TLS configuration containing PEM-encoded `cert`, `key`, and optional `ALPNProtocols`.
 * @param secureConnectionListener - Optional `"secureConnection"` listener receiving `(socket: TLSSocket)`.
 * @returns The newly created TLS {@link Server}.
 *
 * @example
 * ```ts
 * import { createServer } from "tls";
 * import { readFileSync } from "fs";
 *
 * const server = createServer(
 *   {
 *     cert: readFileSync("server-cert.pem"),
 *     key: readFileSync("server-key.pem"),
 *     ALPNProtocols: ["h2", "http/1.1"],
 *   },
 *   (socket) => {
 *     console.log("Client negotiated ALPN:", socket.alpnProtocol);
 *     socket.end("welcome\n");
 *   }
 * );
 * server.listen(8443, "127.0.0.1");
 * ```
 */
export function createServer(
  options: TlsServerOptions,
  secureConnectionListener?: (socket: TLSSocket) => void
): Server {
  return new Server(options, secureConnectionListener);
}

/**
 * Initiates an encrypted TLS client connection and returns a {@link TLSSocket}.
 *
 * Accepts either a {@link TlsConnectOptions} object or positional `(port, host?, options?, cb?)`
 * arguments. Defaults to `port: 443`, `host: "127.0.0.1"`, and `rejectUnauthorized: true`.
 * Use `servername` to specify the SNI hostname, `ca` to trust a custom PEM CA bundle, and
 * `ALPNProtocols` to negotiate an application protocol.
 *
 * Emits `"secureConnect"` once the TLS handshake succeeds (with `socket.authorized` and
 * `socket.alpnProtocol` populated), or `"error"` if TCP connection or certificate verification fails.
 *
 * @param portOrOptions - Destination TCP port or a {@link TlsConnectOptions} object.
 * @param hostOrOptionsOrCb - Hostname, {@link TlsConnectOptions}, or one-time `"secureConnect"` callback.
 * @param optionsOrCb - Additional {@link TlsConnectOptions} or one-time `"secureConnect"` callback.
 * @param maybeCb - Optional `"secureConnect"` callback when port, host, and options are all provided.
 * @returns The connecting {@link TLSSocket}.
 *
 * @example
 * ```ts
 * import { connect } from "tls";
 * import { readFileSync } from "fs";
 *
 * const socket = connect(
 *   {
 *     host: "127.0.0.1",
 *     port: 8443,
 *     servername: "localhost",
 *     ca: readFileSync("ca-cert.pem"),
 *     ALPNProtocols: ["http/1.1"],
 *   },
 *   () => {
 *     console.log("Connected! authorized =", socket.authorized, "alpn =", socket.alpnProtocol);
 *     socket.write("hello\n");
 *   }
 * );
 * socket.setEncoding("utf8");
 * socket.on("data", (chunk) => console.log("Server:", chunk));
 * socket.on("error", (err) => console.error("TLS error:", err.message));
 * ```
 */
export function connect(
  portOrOptions: number | TlsConnectOptions,
  hostOrOptionsOrCb?: string | TlsConnectOptions | (() => void),
  optionsOrCb?: TlsConnectOptions | (() => void),
  maybeCb?: () => void
): TLSSocket {
  let port = 443;
  let host = "127.0.0.1";
  let servername = "";
  let ca = "";
  let rejectUnauthorized = true;
  let alpn = "";
  let cb: (() => void) | undefined = undefined;

  const applyOpts = (o: TlsConnectOptions): void => {
    if (o.port !== undefined) port = Math.trunc(o.port);
    if (o.host !== undefined) host = o.host;
    if (o.servername !== undefined) servername = o.servername;
    if (o.ca !== undefined) ca = pemToString(o.ca);
    if (o.rejectUnauthorized === false) rejectUnauthorized = false;
    if (o.ALPNProtocols !== undefined) alpn = alpnToCsv(o.ALPNProtocols);
  };

  if (typeof portOrOptions === "number") {
    port = Math.trunc(portOrOptions);
    if (typeof hostOrOptionsOrCb === "string") {
      host = hostOrOptionsOrCb;
      if (typeof optionsOrCb === "function") {
        cb = optionsOrCb;
      } else if (optionsOrCb !== undefined) {
        applyOpts(optionsOrCb);
        cb = maybeCb;
      }
    } else if (typeof hostOrOptionsOrCb === "function") {
      cb = hostOrOptionsOrCb;
    } else if (hostOrOptionsOrCb !== undefined) {
      applyOpts(hostOrOptionsOrCb);
      if (typeof optionsOrCb === "function") cb = optionsOrCb;
    }
  } else {
    applyOpts(portOrOptions);
    if (typeof hostOrOptionsOrCb === "function") cb = hostOrOptionsOrCb;
  }

  const sock = new TLSSocket(-1);
  if (cb !== undefined) {
    sock.once("secureConnect", cb);
  }
  _net
    .tlsConnect(host, f64(port), servername, ca, rejectUnauthorized, alpn)
    .then((cid: number) => {
      sock._id = cid;
      sock._refreshInfo();
      sock._startReading();
      sock.emit("secureConnect");
    })
    .catch((err: Error) => {
      sock.emit("error", err);
    });
  return sock;
}

class TlsModule {
  DEFAULT_MIN_VERSION: string = DEFAULT_MIN_VERSION;
  DEFAULT_MAX_VERSION: string = DEFAULT_MAX_VERSION;
  TLSSocket = TLSSocket;
  Server = Server;

  createServer(
    options: TlsServerOptions,
    cb?: (socket: TLSSocket) => void
  ): Server {
    return createServer(options, cb);
  }
  connect(
    portOrOptions: number | TlsConnectOptions,
    hostOrOptionsOrCb?: string | TlsConnectOptions | (() => void),
    optionsOrCb?: TlsConnectOptions | (() => void),
    maybeCb?: () => void
  ): TLSSocket {
    return connect(portOrOptions, hostOrOptionsOrCb, optionsOrCb, maybeCb);
  }
}

/** Default export providing the `tls` namespace object. */
export default new TlsModule();
