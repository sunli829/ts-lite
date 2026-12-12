/**
 * Asynchronous TCP client/server sockets and IP address utilities (`tsl:net`),
 * compatible with Node.js `net`.
 *
 * Backed by Tokio's asynchronous TCP implementation.
 *
 * @example
 * ```ts
 * import { createServer, connect } from "tsl:net";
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

import * as _net from "host:tsl_std_net";
import { EventEmitter } from "tsl:events";
import { Buffer } from "tsl:buffer";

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
 * Tests whether `input` is a valid IP address and returns its version.
 *
 * @param input - String to inspect.
 * @returns `4` for a valid IPv4 address, `6` for a valid IPv6 address, or `0` if invalid.
 */
export function isIP(input: string): number {
  return f64(_net.isIP(input));
}

/**
 * Tests whether `input` is a valid IPv4 address.
 *
 * @param input - String to inspect.
 * @returns `true` if `input` is a valid IPv4 address.
 */
export function isIPv4(input: string): boolean {
  return _net.isIP(input) === 4;
}

/**
 * Tests whether `input` is a valid IPv6 address.
 *
 * @param input - String to inspect.
 * @returns `true` if `input` is a valid IPv6 address.
 */
export function isIPv6(input: string): boolean {
  return _net.isIP(input) === 6;
}

/**
 * Bidirectional asynchronous TCP socket.
 *
 * Emits `"connect"`, `"ready"`, `"data"` (`Buffer`, or `string` after {@link setEncoding}),
 * `"end"`, `"finish"`, `"error"`, and `"close"` (`(hadError: boolean)`) events.
 */
export class Socket extends EventEmitter {
  _id: i32 = -1;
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
  constructor(existingId?: i32) {
    super();
    if (existingId !== undefined && existingId >= 0) {
      this._attach(existingId);
    }
  }

  _attach(id: i32): void {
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

  _startReadLoop(): void {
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
   * @param encoding - Text encoding name (e.g. `"utf8"`).
   * @returns This socket instance for chaining.
   */
  setEncoding(encoding: string): Socket {
    this._encoding = encoding;
    return this;
  }

  /**
   * Initiates a TCP connection to the specified port and host.
   *
   * Emits `"connect"` and `"ready"` upon connection, or `"error"` on failure.
   *
   * @param port - Remote TCP port to connect to.
   * @param hostOrCb - Remote hostname/IP (defaults to `"127.0.0.1"`), or a `"connect"` callback.
   * @param maybeCb - Optional `"connect"` callback when a host is provided.
   * @returns This socket instance for chaining.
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
      .tcpConnect(host, i32(Math.trunc(port)))
      .then((id: i32) => {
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
   * @param data - Payload as a string or {@link Buffer}.
   * @param encodingOrCb - Text encoding for a string payload (defaults to `"utf8"`), or a write-completion callback.
   * @param maybeCb - Optional callback invoked once the write completes.
   * @returns `true` if queued, or `false` if the socket is already destroyed.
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
      data instanceof Buffer ? data.toBytes() : Buffer.from(data, enc)._bytes;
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
   * Half-closes the socket by sending a FIN packet after flushing queued writes.
   *
   * Emits `"finish"` once the write half is shut down and destroys the socket if
   * the remote peer has already ended its side.
   *
   * @param dataOrCb - Optional final payload chunk, or completion callback.
   * @param encodingOrCb - Text encoding for a string payload, or completion callback.
   * @param maybeCb - Optional callback invoked after the write half closes.
   * @returns This socket instance for chaining.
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
   * Immediately closes the underlying TCP connection and emits `"close"`.
   *
   * @param err - Optional error to emit as an `"error"` event before `"close"`.
   * @returns This socket instance for chaining.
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
   * @returns Local {@link AddressInfo} for this socket.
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
 * Emits `"listening"`, `"connection"` (`(socket: Socket)`), `"error"`, and `"close"` events.
 */
export class Server extends EventEmitter {
  _id: i32 = -1;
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
   * Emits `"listening"` asynchronously once bound, or `"error"` if binding fails.
   *
   * @param port - TCP port to bind (`0` or omitted selects an ephemeral port).
   * @param hostOrCb - Hostname/IP to bind (defaults to `"127.0.0.1"`), or a `"listening"` callback.
   * @param maybeCb - Optional `"listening"` callback when a host is provided.
   * @returns This server instance for chaining.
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
      const id = _net.tcpListen(host, i32(p));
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

  _acceptLoop(): void {
    const loop = (): void => {
      if (this._closed || this._id < 0) return;
      _net
        .tcpAccept(this._id)
        .then((cid: i32) => {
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
   * Returns the bound local address, family, and port of the server, or `null` if not listening.
   *
   * @returns The server's {@link AddressInfo}, or `null` before listening.
   */
  address(): AddressInfo | null {
    return this._addr;
  }

  /**
   * Stops the server from accepting new connections and emits `"close"` asynchronously.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
   * @returns This server instance for chaining.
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
 * @param connectionListener - Optional listener automatically attached to the `"connection"` event.
 * @returns The newly created TCP server.
 */
export function createServer(connectionListener?: (socket: Socket) => void): Server {
  return new Server(connectionListener);
}

/**
 * Opens a new TCP client {@link Socket} connected to the given port and host.
 *
 * @param port - Remote TCP port to connect to.
 * @param hostOrCb - Remote hostname/IP (defaults to `"127.0.0.1"`), or a `"connect"` callback.
 * @param maybeCb - Optional `"connect"` callback when a host is provided.
 * @returns The connecting {@link Socket}.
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
 * @param port - Remote TCP port to connect to.
 * @param hostOrCb - Remote hostname/IP (defaults to `"127.0.0.1"`), or a `"connect"` callback.
 * @param maybeCb - Optional `"connect"` callback when a host is provided.
 * @returns The connecting {@link Socket}.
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

/** Default export providing the `tsl:net` namespace object. */
export default new NetModule();
