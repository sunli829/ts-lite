import * as _net from "host:tsl_std_net";
import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";

export interface RemoteInfo {
  address: string;
  family: string;
  port: number;
  size: number;
}

export interface UdpAddressInfo {
  address: string;
  family: string;
  port: number;
}

export type UdpSendCallback = (err: Error | null, bytes: number) => void;

export class Socket extends EventEmitter {
  _type: string;
  _id: i32 = -1;
  _closed: boolean = false;
  _addr: UdpAddressInfo | null = null;

  constructor(type: string) {
    super();
    this._type = type;
  }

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

  address(): UdpAddressInfo {
    if (this._addr === null) {
      throw new Error("Socket is not bound");
    }
    return this._addr;
  }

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

export default new DgramModule();
