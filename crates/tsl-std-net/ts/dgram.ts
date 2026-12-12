/**
 * Asynchronous UDP datagram sockets (`tsl:dgram`), compatible with Node.js `dgram`.
 *
 * Provides IPv4 (`"udp4"`) and IPv6 (`"udp6"`) datagram sockets backed by Tokio's
 * asynchronous UDP implementation.
 *
 * @example
 * ```ts
 * import { createSocket } from "tsl:dgram";
 *
 * const server = createSocket("udp4", (msg, rinfo) => {
 *   console.log(`Received ${msg.toString("utf8")} from ${rinfo.address}:${rinfo.port}`);
 * });
 * server.bind(41234, "127.0.0.1");
 * ```
 *
 * @module
 */

import * as _net from "host:tsl_std_net";
import { EventEmitter } from "tsl:events";
import { Buffer } from "tsl:buffer";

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
 * Emits `"listening"`, `"message"` (`(msg: Buffer, rinfo: RemoteInfo)`),
 * `"error"`, and `"close"` events.
 */
export class Socket extends EventEmitter {
  _type: string;
  _id: i32 = -1;
  _closed: boolean = false;
  _addr: UdpAddressInfo | null = null;

  /**
   * Creates a new unbound UDP socket.
   *
   * @param type - Socket address family, either `"udp4"` or `"udp6"`.
   */
  constructor(type: string) {
    super();
    this._type = type;
  }

  /**
   * Binds the socket to a local port and address to listen for incoming datagrams.
   *
   * Emits a `"listening"` event once bound and begins receiving datagrams.
   *
   * @param port - Local port to bind (`0` or omitted assigns an ephemeral port).
   * @param addressOrCb - Local IP address to bind, or a `"listening"` callback.
   * @param maybeCb - Optional `"listening"` callback when an address is provided.
   * @returns This socket instance for chaining.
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
    const id = _net.udpBind(host, i32(p));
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

  _recvLoop(): void {
    const loop = (): void => {
      if (this._closed || this._id < 0) return;
      _net
        .udpRecv(this._id)
        .then((packed: u8[]) => {
          if (packed.length === 0 || this._closed) return;
          // Split at first '\n' (byte 10)
          let nl: i32 = -1;
          for (let i: i32 = 0; i < packed.length; i++) {
            if (f64(packed[i]) === 10) {
              nl = i;
              break;
            }
          }
          if (nl < 0) return;
          const hdrBytes: u8[] = [];
          for (let i: i32 = 0; i < nl; i++) hdrBytes.push(packed[i]);
          const hdr = new Buffer(hdrBytes).toString("utf8");
          const parts = hdr.split("|");
          const payload: u8[] = [];
          for (let i: i32 = nl + 1; i < packed.length; i++) {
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
   * If the socket has not been bound yet, it is automatically bound to an ephemeral
   * local port before sending.
   *
   * @param msg - Payload to transmit as a UTF-8 string or {@link Buffer}.
   * @param port - Destination UDP port.
   * @param address - Destination IP address or hostname (defaults to `"127.0.0.1"` for `"udp4"` or `"::1"` for `"udp6"`).
   * @param cb - Optional completion callback receiving `(err, bytes)`.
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
      this._id = _net.udpBind(defaultHost, i32(0));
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
      msg instanceof Buffer ? msg.toBytes() : Buffer.from(msg, "utf8")._bytes;
    const onDone = cb;
    _net
      .udpSend(this._id, bytes, i32(Math.trunc(port)), targetHost)
      .then((n: i32) => {
        if (onDone !== undefined) onDone!(null, f64(n));
      })
      .catch((err: Error) => {
        if (onDone !== undefined) onDone!(err, 0);
        else this.emit("error", err);
      });
  }

  /**
   * Returns the local address information for this socket.
   *
   * @returns The bound local address, family, and port.
   * @throws {Error} If the socket is not yet bound.
   */
  address(): UdpAddressInfo {
    if (this._addr === null) {
      throw new Error("Socket is not bound");
    }
    return this._addr;
  }

  /**
   * Closes the underlying UDP socket and stops listening for datagrams.
   *
   * Emits a `"close"` event asynchronously once closed.
   *
   * @param cb - Optional callback attached as a one-time `"close"` listener.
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
 * Creates a new UDP {@link Socket} of the specified type.
 *
 * @param type - Socket address family (`"udp4"` or `"udp6"`).
 * @param callback - Optional listener automatically attached to the `"message"` event.
 * @returns The newly created UDP socket.
 *
 * @example
 * ```ts
 * import { createSocket } from "tsl:dgram";
 *
 * const client = createSocket("udp4");
 * client.send("ping", 41234, "127.0.0.1", () => client.close());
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

/** Default export providing the `tsl:dgram` namespace object. */
export default new DgramModule();
