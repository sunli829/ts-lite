/**
 * Asynchronous UDP datagram sockets (`dgram`), compatible with Node.js `dgram`.
 *
 * Provides IPv4 (`"udp4"`) and IPv6 (`"udp6"`) datagram sockets backed by Tokio's
 * asynchronous UDP implementation.
 *
 * @example
 * ```ts
 * import { createSocket } from "dgram";
 *
 * const server = createSocket("udp4", (msg, rinfo) => {
 *   console.log(`Received ${msg.toString("utf8")} from ${rinfo.address}:${rinfo.port}`);
 * });
 * server.bind(41234, "127.0.0.1");
 * ```
 *
 * @module
 */

import * as _net from "native:net";
import { EventEmitter } from "events";
import { Buffer } from "buffer";

/**
 * Metadata describing the remote sender of a received UDP datagram.
 */
export interface RemoteInfo {
  /** Remote IP address of the sender. */
  address: string;
  /** Address family (`"IPv4"` or `"IPv6"`). */
  family: string;
  /** Remote UDP port of the sender. */
  port: number;
  /** Size of the received datagram payload in bytes. */
  size: number;
}

/**
 * Local address information for a bound UDP socket.
 */
export interface UdpAddressInfo {
  /** Local IP address the socket is bound to. */
  address: string;
  /** Address family (`"IPv4"` or `"IPv6"`). */
  family: string;
  /** Local UDP port number the socket is bound to. */
  port: number;
}

/**
 * Callback invoked when a UDP {@link Socket.send} operation completes or fails.
 *
 * @param err - An `Error` if sending failed, or `null` on success.
 * @param bytes - Number of bytes transmitted (`0` on error).
 */
export type UdpSendCallback = (err: Error | null, bytes: number) => void;

/**
 * An asynchronous UDP datagram socket.
 *
 * Supports both connectionless sending and receiving over IPv4 (`"udp4"`) or IPv6 (`"udp6"`).
 *
 * Lifecycle events:
 * - `"listening"`: emitted once the socket has bound to a local address and port via {@link bind}.
 * - `"message"`: emitted with `(msg: Buffer, rinfo: RemoteInfo)` for each incoming datagram.
 * - `"error"`: emitted with `(err: Error)` on receive errors, or on send errors when no callback is passed to {@link send}.
 * - `"close"`: emitted once {@link close} has shut down the socket.
 *
 * @example
 * ```ts
 * import { createSocket } from "dgram";
 *
 * const server = createSocket("udp4");
 * server.on("listening", () => {
 *   const addr = server.address();
 *   console.log(`UDP server listening on ${addr.address}:${addr.port}`);
 * });
 * server.on("message", (msg, rinfo) => {
 *   // Echo the datagram back to the sender
 *   server.send(msg, rinfo.port, rinfo.address);
 * });
 * server.on("error", (err) => {
 *   console.error("UDP error:", err.message);
 *   server.close();
 * });
 * server.bind(0, "127.0.0.1");
 * ```
 */
export class Socket extends EventEmitter {
  _type: string;
  _id: number = -1;
  _closed: boolean = false;
  _addr: UdpAddressInfo | null = null;

  /**
   * Creates a new unbound UDP socket.
   *
   * Prefer {@link createSocket} when you also want to register a `"message"` listener
   * at creation time.
   *
   * @param type - Socket address family, either `"udp4"` (IPv4) or `"udp6"` (IPv6).
   */
  constructor(type: string) {
    super();
    this._type = type;
  }

  /**
   * Binds the socket to a local port and IP address to begin receiving datagrams.
   *
   * Defaults to port `0` (OS-assigned ephemeral port) and address `"127.0.0.1"` for `"udp4"`
   * or `"::"` for `"udp6"`. Once bound, {@link address} immediately returns the resolved local
   * binding, the `"listening"` event is emitted asynchronously on the next microtask, and an
   * internal receive loop begins emitting `"message"` events for incoming datagrams.
   *
   * @param port - Local UDP port to bind (`0` or omitted assigns an ephemeral port).
   * @param addressOrCb - Local IP address to bind, or a one-time `"listening"` callback.
   * @param maybeCb - Optional one-time `"listening"` callback when an address is provided.
   * @returns This socket instance for chaining.
   * @throws {Error} If the OS fails to bind the requested address or port (for example, address already in use).
   *
   * @example
   * ```ts
   * import { createSocket } from "dgram";
   *
   * const sock = createSocket("udp4", (msg, rinfo) => {
   *   console.log(`From ${rinfo.address}:${rinfo.port}: ${msg.toString("utf8")}`);
   * });
   * sock.bind(0, "127.0.0.1", () => {
   *   const { address, port } = sock.address();
   *   console.log(`Bound to ${address}:${port}`);
   * });
   * ```
   */
  bind(
    port?: number,
    addressOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Socket {
    const p = port !== undefined ? Math.trunc(port) : 0;
    let host = this._type === "udp6" ? "::" : "127.0.0.1";
    let cb: (() => void) | undefined = undefined;
    if (typeof addressOrCb === "string") {
      host = addressOrCb;
      cb = maybeCb;
    } else if (typeof addressOrCb === "function") {
      cb = addressOrCb;
    }
    if (cb !== undefined) {
      this.once("listening", cb);
    }
    const id = _net.udpBind(host, f64(p));
    this._id = id;
    const info = _net.udpAddr(id);
    this._addr = {
      address: info[0],
      family: info[1],
      port: Number(info[2]),
    };
    Promise.resolve(undefined).then(() => {
      this.emit("listening");
    });
    this._recvLoop();
    return this;
  }

  private _recvLoop(): void {
    const loop = (): void => {
      if (this._closed || this._id < 0) return;
      _net
        .udpRecv(this._id)
        .then((packed: u8[]) => {
          if (packed.length === 0 || this._closed) return;
          // Split at first '\n' (byte 10)
          let nl: number = -1;
          for (let i: number = 0; i < packed.length; i++) {
            if (f64(packed[i]) === 10) {
              nl = i;
              break;
            }
          }
          if (nl < 0) return;
          const hdrBytes: u8[] = [];
          for (let i: number = 0; i < nl; i++) hdrBytes.push(packed[i]);
          const hdr = new Buffer(hdrBytes).toString("utf8");
          const parts = hdr.split("|");
          const payload: u8[] = [];
          for (let i: number = nl + 1; i < packed.length; i++) {
            payload.push(packed[i]);
          }
          const msg = new Buffer(payload);
          const rinfo: RemoteInfo = {
            address: parts[0],
            family: parts[1],
            port: Number(parts[2]),
            size: msg.length,
          };
          this.emit("message", msg, rinfo);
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
   * Sends a UDP datagram to the specified destination port and address.
   *
   * If the socket has not yet been bound via {@link bind}, it automatically binds to an
   * ephemeral port on `"0.0.0.0"` (`"udp4"`) or `"::"` (`"udp6"`) before transmitting.
   * String payloads are UTF-8 encoded. If transmission fails and `cb` is provided, the error
   * is passed as `(err, 0)` to `cb`; otherwise an `"error"` event is emitted on the socket.
   *
   * @param msg - Payload to transmit as a UTF-8 string or {@link Buffer}.
   * @param port - Destination UDP port.
   * @param address - Destination IP address or hostname (defaults to `"127.0.0.1"` for `"udp4"` or `"::1"` for `"udp6"`).
   * @param cb - Optional completion callback receiving `(err, bytes)`.
   *
   * @example
   * ```ts
   * import { createSocket } from "dgram";
   * import { Buffer } from "buffer";
   *
   * const client = createSocket("udp4");
   * const payload = Buffer.from("hello udp", "utf8");
   * client.send(payload, 41234, "127.0.0.1", (err, bytes) => {
   *   if (err) {
   *     console.error("Send failed:", err.message);
   *   } else {
   *     console.log(`Sent ${bytes} bytes`);
   *   }
   *   client.close();
   * });
   * ```
   */
  send(
    msg: string | Buffer,
    port: number,
    address?: string,
    cb?: UdpSendCallback
  ): void {
    if (this._id < 0) {
      // Auto-bind ephemeral port like Node.js dgram.
      const defaultHost = this._type === "udp6" ? "::" : "0.0.0.0";
      this._id = _net.udpBind(defaultHost, 0);
      const info = _net.udpAddr(this._id);
      this._addr = {
        address: info[0],
        family: info[1],
        port: Number(info[2]),
      };
    }
    const targetHost =
      address !== undefined && address !== ""
        ? address
        : this._type === "udp6"
          ? "::1"
          : "127.0.0.1";
    const bytes: u8[] =
      msg instanceof Buffer ? msg.toBytes() : Buffer.from(msg, "utf8")._raw();
    const onDone = cb;
    _net
      .udpSend(this._id, bytes, f64(Math.trunc(port)), targetHost)
      .then((n: number) => {
        if (onDone !== undefined) onDone!(null, f64(n));
      })
      .catch((err: Error) => {
        if (onDone !== undefined) onDone!(err, 0);
        else this.emit("error", err);
      });
  }

  /**
   * Returns the local address information (`address`, `family`, `port`) for this socket.
   *
   * Must be called after {@link bind} (or after an auto-binding {@link send} call).
   * Particularly useful when binding to port `0` to discover the OS-assigned ephemeral port.
   *
   * @returns The bound local {@link UdpAddressInfo}.
   * @throws {Error} If the socket is not yet bound.
   *
   * @example
   * ```ts
   * import { createSocket } from "dgram";
   *
   * const sock = createSocket("udp4");
   * sock.bind(0, "127.0.0.1", () => {
   *   const info = sock.address();
   *   console.log(`${info.family} ${info.address}:${info.port}`);
   *   sock.close();
   * });
   * ```
   */
  address(): UdpAddressInfo {
    if (this._addr === null) {
      throw new Error("Socket is not bound");
    }
    return this._addr;
  }

  /**
   * Closes the underlying UDP socket and stops listening for incoming datagrams.
   *
   * Releases the underlying OS socket handle immediately and emits a `"close"` event
   * asynchronously on the next microtask. Calling `close()` on an already-closed socket
   * is a no-op.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
   *
   * @example
   * ```ts
   * import { createSocket } from "dgram";
   *
   * const sock = createSocket("udp4");
   * sock.bind(0, "127.0.0.1", () => {
   *   sock.close(() => {
   *     console.log("UDP socket closed");
   *   });
   * });
   * ```
   */
  close(cb?: () => void): void {
    if (cb !== undefined) {
      this.once("close", cb);
    }
    if (this._closed) return;
    this._closed = true;
    const id = this._id;
    this._id = -1;
    if (id >= 0) {
      _net.udpClose(id);
    }
    Promise.resolve(undefined).then(() => {
      this.emit("close");
    });
  }
}

/**
 * Creates a new UDP {@link Socket} of the specified address family.
 *
 * The returned socket is initially unbound; call {@link Socket.bind} to listen for
 * incoming datagrams, or call {@link Socket.send} directly to auto-bind an ephemeral port.
 *
 * @param type - Socket address family (`"udp4"` for IPv4 or `"udp6"` for IPv6).
 * @param callback - Optional listener automatically attached to the `"message"` event.
 * @returns The newly created UDP {@link Socket}.
 *
 * @example
 * ```ts
 * import { createSocket } from "dgram";
 *
 * const server = createSocket("udp4", (msg, rinfo) => {
 *   console.log(`Received ${msg.toString("utf8")} (${rinfo.size}B) from ${rinfo.address}:${rinfo.port}`);
 *   server.close();
 * });
 *
 * server.bind(0, "127.0.0.1", () => {
 *   const { port } = server.address();
 *   const client = createSocket("udp4");
 *   client.send("ping", port, "127.0.0.1", () => client.close());
 * });
 * ```
 */
export function createSocket(
  type: string,
  callback?: (msg: Buffer, rinfo: RemoteInfo) => void
): Socket {
  const s = new Socket(type);
  if (callback !== undefined) {
    s.on("message", callback);
  }
  return s;
}

class DgramModule {
  Socket = Socket;
  createSocket(type: string, cb?: (msg: Buffer, rinfo: RemoteInfo) => void): Socket {
    return createSocket(type, cb);
  }
}

/** Default export providing the `dgram` namespace object. */
export default new DgramModule();
