/**
 * Asynchronous TCP client/server sockets and IP address utilities (`net`),
 * compatible with Node.js `net`.
 *
 * Backed by Tokio's asynchronous TCP implementation.
 *
 * @example
 * ```ts
 * import { createServer, connect } from "net";
 *
 * const server = createServer((socket) => {
 *   socket.on("data", (data) => socket.end(data));
 * });
 * server.listen(0, "127.0.0.1", () => {
 *   const addr = server.address()!;
 *   const client = connect(addr.port, "127.0.0.1", () => {
 *     client.write("ping");
 *   });
 *   client.setEncoding("utf8");
 *   client.on("data", (msg) => console.log(msg));
 *   client.on("end", () => server.close());
 * });
 * ```
 *
 * @module
 */

import * as _net from "native:net";
import { EventEmitter } from "events";
import { Buffer } from "buffer";

/**
 * Bound local IP address, address family, and port of a socket or server.
 */
export interface AddressInfo {
  /** IP address string (e.g. `"127.0.0.1"` or `"::1"`). */
  address: string;
  /** Address family (`"IPv4"` or `"IPv6"`). */
  family: string;
  /** TCP port number. */
  port: number;
}

/**
 * Tests whether `input` is a valid IP address and returns its version number.
 *
 * Only bare IP literals are accepted — hostnames, port suffixes (`":80"`), and CIDR
 * masks (`"/24"`) return `0`.
 *
 * @param input - String to inspect.
 * @returns `4` for a valid IPv4 address, `6` for a valid IPv6 address, or `0` if invalid.
 *
 * @example
 * ```ts
 * import { isIP } from "net";
 *
 * console.log(isIP("127.0.0.1"));   // 4
 * console.log(isIP("::1"));         // 6
 * console.log(isIP("example.com")); // 0
 * ```
 */
export function isIP(input: string): number {
  return f64(_net.isIP(input));
}

/**
 * Tests whether `input` is a valid IPv4 address in dotted-quad notation.
 *
 * @param input - String to inspect.
 * @returns `true` if `input` is a valid IPv4 address, otherwise `false`.
 *
 * @example
 * ```ts
 * import { isIPv4 } from "net";
 *
 * console.log(isIPv4("192.168.1.1")); // true
 * console.log(isIPv4("::1"));         // false
 * console.log(isIPv4("999.0.0.1"));   // false
 * ```
 */
export function isIPv4(input: string): boolean {
  return _net.isIP(input) === 4;
}

/**
 * Tests whether `input` is a valid IPv6 address (in full or compressed `::` notation).
 *
 * @param input - String to inspect.
 * @returns `true` if `input` is a valid IPv6 address, otherwise `false`.
 *
 * @example
 * ```ts
 * import { isIPv6 } from "net";
 *
 * console.log(isIPv6("2001:db8::1")); // true
 * console.log(isIPv6("::1"));         // true
 * console.log(isIPv6("127.0.0.1"));   // false
 * ```
 */
export function isIPv6(input: string): boolean {
  return _net.isIP(input) === 6;
}

/**
 * Bidirectional asynchronous TCP socket.
 *
 * Created either directly (and connected via {@link connect} / {@link createConnection})
 * or automatically by a {@link Server} when accepting an incoming client connection.
 * Writes are serialized in call order through an internal write queue.
 *
 * Lifecycle events:
 * - `"connect"`: emitted when an outgoing TCP connection succeeds.
 * - `"ready"`: emitted immediately after `"connect"`.
 * - `"data"`: emitted with a `Buffer` (or `string` if {@link setEncoding} was called) for each received chunk.
 * - `"end"`: emitted when the remote peer sends FIN (half-closes its write side).
 * - `"finish"`: emitted after {@link end} flushes queued writes and shuts down the local write half.
 * - `"error"`: emitted on connection, read, or write failures.
 * - `"close"`: emitted with `(hadError: boolean)` once the socket is fully closed.
 */
export class Socket extends EventEmitter {
  _id: number = -1;
  _destroyed: boolean = false;
  _ended: boolean = false;
  _writeFinished: boolean = false;
  _reading: boolean = false;
  /** When `true`, the socket remains open for writing after receiving EOF from the peer. */
  allowHalfOpen: boolean = false;
  _encoding: string | null = null;
  _writeChain: Promise<void> = Promise.resolve(undefined);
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

  /**
   * Creates a new TCP `Socket`, optionally attaching to an existing host connection handle.
   *
   * @param existingId - Optional internal connection identifier for accepted sockets.
   */
  constructor(existingId?: number) {
    super();
    if (existingId !== undefined && existingId >= 0) {
      this._attach(existingId);
    }
  }

  private _attach(id: number): void {
    this._id = id;
    try {
      const info = _net.tcpConnInfo(id);
      this.localAddress = info[0];
      this.localPort = Number(info[2]);
      this.remoteAddress = info[3];
      this.remoteFamily = info[4];
      this.remotePort = Number(info[5]);
    } catch {
      // Ignore if already closed.
    }
    this._startReadLoop();
  }

  private _startReadLoop(): void {
    if (this._reading || this._id < 0) return;
    this._reading = true;
    const pump = (): void => {
      if (this._destroyed || this._id < 0) return;
      _net
        .tcpRead(this._id)
        .then((bytes: u8[]) => {
          if (this._destroyed) return;
          if (bytes.length === 0) {
            if (!this._ended) {
              this._ended = true;
              this.emit("end");
            }
            if (this._writeFinished || !this.allowHalfOpen) {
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
          pump();
        })
        .catch((err: Error) => {
          if (!this._destroyed) {
            this.emit("error", err);
            this.destroy();
          }
        });
    };
    pump();
  }

  /**
   * Sets the character encoding used to decode incoming `"data"` chunks into strings.
   *
   * By default, `"data"` events deliver raw {@link Buffer} instances. Calling `setEncoding`
   * causes subsequent `"data"` events to emit decoded strings instead.
   *
   * @param encoding - Text encoding name (e.g. `"utf8"`, `"ascii"`, `"hex"`, `"base64"`).
   * @returns This socket instance for chaining.
   *
   * @example
   * ```ts
   * import { connect } from "net";
   *
   * const client = connect(9000, "127.0.0.1");
   * client.setEncoding("utf8");
   * client.on("data", (text) => {
   *   console.log("Received text:", text);
   * });
   * ```
   */
  setEncoding(encoding: string): Socket {
    this._encoding = encoding;
    return this;
  }

  /**
   * Initiates an outgoing TCP connection to the specified port and host.
   *
   * Defaults to `"127.0.0.1"` when `hostOrCb` is omitted or is a callback. Upon connection,
   * populates {@link localAddress}, {@link localPort}, {@link remoteAddress}, {@link remotePort},
   * and {@link remoteFamily}, starts the read loop, and emits `"connect"` followed by `"ready"`.
   * On connection failure, emits `"error"` and destroys the socket.
   *
   * @param port - Remote TCP port to connect to.
   * @param hostOrCb - Remote hostname or IP address (defaults to `"127.0.0.1"`), or a one-time `"connect"` callback.
   * @param maybeCb - Optional one-time `"connect"` callback when a host is provided.
   * @returns This socket instance for chaining.
   *
   * @example
   * ```ts
   * import { Socket } from "net";
   *
   * const sock = new Socket();
   * sock.connect(8080, "127.0.0.1", () => {
   *   console.log(`Connected to ${sock.remoteAddress}:${sock.remotePort}`);
   *   sock.end("GET / HTTP/1.0\r\n\r\n");
   * });
   * sock.on("error", (err) => console.error("Connect failed:", err.message));
   * ```
   */
  connect(
    port: number,
    hostOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Socket {
    let host = "127.0.0.1";
    let cb: (() => void) | undefined = undefined;
    if (typeof hostOrCb === "string") {
      host = hostOrCb;
      cb = maybeCb;
    } else if (typeof hostOrCb === "function") {
      cb = hostOrCb;
    }
    if (cb !== undefined) {
      this.once("connect", cb);
    }
    _net
      .tcpConnect(host, f64(Math.trunc(port)))
      .then((id: number) => {
        if (this._destroyed) {
          _net.tcpClose(id);
          return;
        }
        this._attach(id);
        this.emit("connect");
        this.emit("ready");
      })
      .catch((err: Error) => {
        this.emit("error", err);
        this.destroy();
      });
    return this;
  }

  /**
   * Queues data to be written sequentially to the TCP connection.
   *
   * Multiple calls to `write` are strictly ordered via an internal write chain so chunks
   * arrive on the wire in the exact order submitted. String payloads default to `"utf8"` encoding.
   * If a write fails on an open socket, an `"error"` event is emitted.
   *
   * @param data - Payload as a string or {@link Buffer}.
   * @param encodingOrCb - Text encoding for a string payload (defaults to `"utf8"`), or a write-completion callback.
   * @param maybeCb - Optional callback invoked once the write completes.
   * @returns `true` if queued for transmission, or `false` if the socket is already destroyed.
   *
   * @example
   * ```ts
   * import { connect } from "net";
   * import { Buffer } from "buffer";
   *
   * const client = connect(9000, "127.0.0.1", () => {
   *   client.write("header\n", "utf8");
   *   client.write(Buffer.from([0x01, 0x02, 0x03]), () => {
   *     console.log("Binary payload flushed");
   *   });
   * });
   * ```
   */
  write(
    data: string | Buffer,
    encodingOrCb?: string | (() => void),
    maybeCb?: () => void
  ): boolean {
    if (this._destroyed) return false;
    let enc = "utf8";
    let cb: (() => void) | undefined = undefined;
    if (typeof encodingOrCb === "string") {
      enc = encodingOrCb;
      cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    const bytes: u8[] =
      data instanceof Buffer ? data.toBytes() : Buffer.from(data, enc)._raw();
    const onDone = cb;
    this._writeChain = this._writeChain.then(async () => {
      if (this._destroyed || this._id < 0) return;
      try {
        await _net.tcpWrite(this._id, bytes);
        if (onDone !== undefined) onDone!();
      } catch (err) {
        if (!this._destroyed) this.emit("error", err);
      }
    });
    return true;
  }

  /**
   * Half-closes the socket by sending a TCP FIN packet after flushing all queued writes.
   *
   * If a final `dataOrCb` payload is supplied, it is queued via {@link write} before shutting
   * down the write half. Once the write half closes, `"finish"` is emitted and the optional
   * callback is invoked. If the remote peer has already sent FIN (`"end"`), the socket is
   * automatically destroyed.
   *
   * @param dataOrCb - Optional final payload chunk, or completion callback.
   * @param encodingOrCb - Text encoding for a string payload (defaults to `"utf8"`), or completion callback.
   * @param maybeCb - Optional callback invoked after the write half closes.
   * @returns This socket instance for chaining.
   *
   * @example
   * ```ts
   * import { connect } from "net";
   *
   * const client = connect(9000, "127.0.0.1", () => {
   *   client.end("goodbye\n", "utf8", () => {
   *     console.log("Write half closed");
   *   });
   * });
   * ```
   */
  end(
    dataOrCb?: string | Buffer | (() => void),
    encodingOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Socket {
    let cb: (() => void) | undefined = undefined;
    if (typeof dataOrCb === "function") {
      cb = dataOrCb;
    } else if (dataOrCb !== undefined) {
      this.write(dataOrCb, typeof encodingOrCb === "string" ? encodingOrCb : "utf8");
      if (typeof encodingOrCb === "function") cb = encodingOrCb;
      else cb = maybeCb;
    }
    const onDone = cb;
    this._writeChain = this._writeChain.then(() => {
      if (this._id >= 0) {
        _net.tcpShutdownWrite(this._id);
      }
      this._writeFinished = true;
      this.emit("finish");
      if (onDone !== undefined) onDone!();
      if (this._ended) {
        this.destroy();
      }
    });
    return this;
  }

  /**
   * Immediately closes the underlying TCP connection and ensures no further I/O occurs.
   *
   * Calling `destroy()` on an already-destroyed socket is a no-op. If `err` is provided,
   * an `"error"` event is emitted with `err` immediately before `"close"` is emitted with
   * `hadError = true` (otherwise `"close"` is emitted with `hadError = false`).
   *
   * @param err - Optional error to emit as an `"error"` event before `"close"`.
   * @returns This socket instance for chaining.
   *
   * @example
   * ```ts
   * import { connect } from "net";
   *
   * const client = connect(9000, "127.0.0.1");
   * client.on("error", (err) => console.error("Aborted:", err.message));
   * client.on("close", (hadError) => console.log("Closed, hadError =", hadError));
   *
   * // Abort connection with an error
   * client.destroy(new Error("Request timed out"));
   * ```
   */
  destroy(err?: Error): Socket {
    if (this._destroyed) return this;
    this._destroyed = true;
    const id = this._id;
    this._id = -1;
    if (id >= 0) {
      _net.tcpClose(id);
    }
    if (err !== undefined) {
      this.emit("error", err);
    }
    this.emit("close", err !== undefined);
    return this;
  }

  /**
   * Returns the bound local IP address, address family, and port of this socket.
   *
   * Populated once the socket is connected (for client sockets) or accepted (for server sockets).
   *
   * @returns Local {@link AddressInfo} (`address`, `family`, `port`) for this socket.
   *
   * @example
   * ```ts
   * import { connect } from "net";
   *
   * const client = connect(9000, "127.0.0.1", () => {
   *   const local = client.address();
   *   console.log(`Local endpoint: ${local.address}:${local.port} (${local.family})`);
   *   client.end();
   * });
   * ```
   */
  address(): AddressInfo {
    return {
      address: this.localAddress,
      family: this.localAddress.includes(":") ? "IPv6" : "IPv4",
      port: this.localPort,
    };
  }
}

/**
 * Asynchronous TCP server that accepts incoming client connections.
 *
 * Each accepted client is wrapped in a {@link Socket} (inheriting {@link allowHalfOpen})
 * and passed to `"connection"` listeners.
 *
 * Lifecycle events:
 * - `"listening"`: emitted asynchronously once {@link listen} binds the TCP listener.
 * - `"connection"`: emitted with `(socket: Socket)` for each newly accepted client.
 * - `"error"`: emitted if binding or accepting fails.
 * - `"close"`: emitted asynchronously once {@link close} shuts down the listener.
 */
export class Server extends EventEmitter {
  _id: number = -1;
  _closed: boolean = false;
  _listening: boolean = false;
  _addr: AddressInfo | null = null;
  /** Whether accepted sockets inherit `allowHalfOpen = true`. */
  allowHalfOpen: boolean = false;

  /**
   * Creates a new TCP `Server`.
   *
   * @param connectionListener - Optional listener automatically attached to the `"connection"` event.
   */
  constructor(connectionListener?: (socket: Socket) => void) {
    super();
    if (connectionListener !== undefined) {
      this.on("connection", connectionListener);
    }
  }

  /**
   * Binds the server and begins listening for incoming TCP connections.
   *
   * Defaults to port `0` (OS-assigned ephemeral port) and host `"127.0.0.1"`. On success,
   * {@link address} immediately returns the resolved binding, `"listening"` is emitted
   * asynchronously on the next microtask, and the accept loop starts. If binding fails
   * (for example, `EADDRINUSE`), an `"error"` event is emitted asynchronously instead of
   * throwing synchronously.
   *
   * @param port - TCP port to bind (`0` or omitted selects an ephemeral port).
   * @param hostOrCb - Hostname or IP address to bind (defaults to `"127.0.0.1"`), or a one-time `"listening"` callback.
   * @param maybeCb - Optional one-time `"listening"` callback when a host is provided.
   * @returns This server instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "net";
   *
   * const server = createServer((socket) => {
   *   socket.end("hello\n");
   * });
   * server.on("error", (err) => console.error("Listen error:", err.message));
   * server.listen(0, "127.0.0.1", () => {
   *   const addr = server.address()!;
   *   console.log(`Listening on ${addr.address}:${addr.port}`);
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
    try {
      const id = _net.tcpListen(host, f64(p));
      this._id = id;
      this._closed = false;
      this._listening = true;
      const info = _net.tcpListenerAddr(id);
      this._addr = {
        address: info[0],
        family: info[1],
        port: Number(info[2]),
      };
      Promise.resolve(undefined).then(() => {
        this.emit("listening");
      });
      this._acceptLoop();
    } catch (e) {
      Promise.resolve(undefined).then(() => {
        this.emit("error", e);
      });
    }
    return this;
  }

  private _acceptLoop(): void {
    const loop = (): void => {
      if (this._closed || this._id < 0) return;
      _net
        .tcpAccept(this._id)
        .then((cid: number) => {
          if (cid < 0 || this._closed) return;
          const sock = new Socket(cid);
          sock.allowHalfOpen = this.allowHalfOpen;
          this.emit("connection", sock);
          loop();
        })
        .catch((err: Error) => {
          if (!this._closed) {
            this.emit("error", err);
          }
        });
    };
    loop();
  }

  /**
   * Returns the bound local address, address family, and port of the server, or `null`
   * if {@link listen} has not yet succeeded.
   *
   * @returns The server's {@link AddressInfo}, or `null` before listening.
   *
   * @example
   * ```ts
   * import { createServer } from "net";
   *
   * const server = createServer();
   * server.listen(0, "127.0.0.1", () => {
   *   const info = server.address()!;
   *   console.log(`Bound to ${info.family} ${info.address}:${info.port}`);
   *   server.close();
   * });
   * ```
   */
  address(): AddressInfo | null {
    return this._addr;
  }

  /**
   * Stops the server from accepting new TCP connections and emits `"close"` asynchronously.
   *
   * Existing accepted sockets remain open until closed individually. Calling `close()` on
   * an already-closed server is a no-op.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
   * @returns This server instance for chaining.
   *
   * @example
   * ```ts
   * import { createServer } from "net";
   *
   * const server = createServer();
   * server.listen(0, "127.0.0.1", () => {
   *   server.close(() => {
   *     console.log("TCP server stopped");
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
    this._listening = false;
    const id = this._id;
    this._id = -1;
    if (id >= 0) {
      _net.tcpListenerClose(id);
    }
    Promise.resolve(undefined).then(() => {
      this.emit("close");
    });
    return this;
  }
}

/**
 * Creates a new TCP {@link Server}.
 *
 * Call {@link Server.listen} on the returned server to bind a port and accept incoming connections.
 *
 * @param connectionListener - Optional listener automatically attached to the `"connection"` event.
 * @returns The newly created TCP {@link Server}.
 *
 * @example
 * ```ts
 * import { createServer } from "net";
 *
 * const server = createServer((socket) => {
 *   socket.setEncoding("utf8");
 *   socket.on("data", (chunk) => {
 *     socket.write(`echo: ${chunk}`);
 *   });
 *   socket.on("end", () => socket.end());
 * });
 * server.listen(9000, "127.0.0.1");
 * ```
 */
export function createServer(connectionListener?: (socket: Socket) => void): Server {
  return new Server(connectionListener);
}

/**
 * Opens a new TCP client {@link Socket} connected to the given port and host.
 *
 * Allocates a {@link Socket} and immediately invokes {@link Socket.connect}. Defaults to
 * `"127.0.0.1"` when `hostOrCb` is omitted or is a callback. Emits `"connect"` and `"ready"`
 * once connected, or `"error"` if the connection fails.
 *
 * @param port - Remote TCP port to connect to.
 * @param hostOrCb - Remote hostname or IP address (defaults to `"127.0.0.1"`), or a one-time `"connect"` callback.
 * @param maybeCb - Optional one-time `"connect"` callback when a host is provided.
 * @returns The connecting {@link Socket}.
 *
 * @example
 * ```ts
 * import { createConnection } from "net";
 *
 * const client = createConnection(9000, "127.0.0.1", () => {
 *   client.write("hello server\n");
 * });
 * client.setEncoding("utf8");
 * client.on("data", (data) => {
 *   console.log(data);
 *   client.end();
 * });
 * ```
 */
export function createConnection(
  port: number,
  hostOrCb?: string | (() => void),
  maybeCb?: () => void
): Socket {
  const sock = new Socket();
  return sock.connect(port, hostOrCb, maybeCb);
}

/**
 * Alias for {@link createConnection} that opens a new TCP client {@link Socket}.
 *
 * Defaults to `"127.0.0.1"` when `hostOrCb` is omitted or is a callback.
 *
 * @param port - Remote TCP port to connect to.
 * @param hostOrCb - Remote hostname or IP address (defaults to `"127.0.0.1"`), or a one-time `"connect"` callback.
 * @param maybeCb - Optional one-time `"connect"` callback when a host is provided.
 * @returns The connecting {@link Socket}.
 *
 * @example
 * ```ts
 * import { connect } from "net";
 *
 * const socket = connect(9000, "127.0.0.1", () => {
 *   socket.end("ping");
 * });
 * socket.on("error", (err) => console.error(err.message));
 * ```
 */
export function connect(
  port: number,
  hostOrCb?: string | (() => void),
  maybeCb?: () => void
): Socket {
  return createConnection(port, hostOrCb, maybeCb);
}

class NetModule {
  Socket = Socket;
  Server = Server;
  isIP(input: string): number {
    return isIP(input);
  }
  isIPv4(input: string): boolean {
    return isIPv4(input);
  }
  isIPv6(input: string): boolean {
    return isIPv6(input);
  }
  createServer(cb?: (socket: Socket) => void): Server {
    return createServer(cb);
  }
  createConnection(
    port: number,
    hostOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Socket {
    return createConnection(port, hostOrCb, maybeCb);
  }
  connect(
    port: number,
    hostOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Socket {
    return connect(port, hostOrCb, maybeCb);
  }
}

/** Default export providing the `net` namespace object. */
export default new NetModule();
