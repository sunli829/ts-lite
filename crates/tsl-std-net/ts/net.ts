import * as _net from "host:tsl_std_net";
import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";

export interface AddressInfo {
  address: string;
  family: string;
  port: number;
}

export function isIP(input: string): number {
  return f64(_net.isIP(input));
}

export function isIPv4(input: string): boolean {
  return _net.isIP(input) === 4;
}

export function isIPv6(input: string): boolean {
  return _net.isIP(input) === 6;
}

export class Socket extends EventEmitter {
  _id: i32 = -1;
  _destroyed: boolean = false;
  _ended: boolean = false;
  _writeFinished: boolean = false;
  _reading: boolean = false;
  allowHalfOpen: boolean = false;
  _encoding: string | null = null;
  _writeChain: Promise<void> = Promise.resolve(undefined);
  localAddress: string = "";
  localPort: number = 0;
  remoteAddress: string = "";
  remotePort: number = 0;
  remoteFamily: string = "";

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

  setEncoding(encoding: string): Socket {
    this._encoding = encoding;
    return this;
  }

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

  address(): AddressInfo {
    return {
      address: this.localAddress,
      family: this.localAddress.includes(":") ? "IPv6" : "IPv4",
      port: this.localPort,
    };
  }
}

export class Server extends EventEmitter {
  _id: i32 = -1;
  _closed: boolean = false;
  _listening: boolean = false;
  _addr: AddressInfo | null = null;
  allowHalfOpen: boolean = false;

  constructor(connectionListener?: (socket: Socket) => void) {
    super();
    if (connectionListener !== undefined) {
      this.on("connection", connectionListener);
    }
  }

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

  address(): AddressInfo | null {
    return this._addr;
  }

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

export function createServer(connectionListener?: (socket: Socket) => void): Server {
  return new Server(connectionListener);
}

export function createConnection(
  port: number,
  hostOrCb?: string | (() => void),
  maybeCb?: () => void
): Socket {
  const sock = new Socket();
  return sock.connect(port, hostOrCb, maybeCb);
}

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

export default new NetModule();
