import * as _net from "host:tsl_std_net";
import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";
import { AddressInfo } from "node:net";

export const DEFAULT_MIN_VERSION: string = "TLSv1.2";
export const DEFAULT_MAX_VERSION: string = "TLSv1.3";

function pemToString(val: any): string {
  if (val === undefined || val === null) return "";
  if (val instanceof Buffer) return val.toString("utf8");
  if (Array.isArray(val)) {
    let out = "";
    for (let i = 0; i < val.length; i++) {
      out += pemToString(val[i]) + "\n";
    }
    return out;
  }
  return String(val);
}

function alpnToCsv(val: any): string {
  if (val === undefined || val === null) return "";
  if (Array.isArray(val)) {
    const parts: string[] = [];
    for (let i = 0; i < val.length; i++) {
      const item: any = val[i];
      parts.push(item instanceof Buffer ? item.toString("utf8") : String(item));
    }
    return parts.join(",");
  }
  return String(val);
}

export class TLSSocket extends EventEmitter {
  _id: i32;
  encrypted: boolean = true;
  authorized: boolean = false;
  alpnProtocol: string | boolean = false;
  destroyed: boolean = false;
  localAddress: string = "";
  localPort: number = 0;
  remoteAddress: string = "";
  remotePort: number = 0;
  remoteFamily: string = "";
  _encoding: string | null = null;
  _reading: boolean = false;

  constructor(id?: i32) {
    super();
    this._id = id !== undefined ? id : -1;
    if (this._id > 0) {
      this._refreshInfo();
      this._startReading();
    }
  }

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

  setEncoding(encoding: string): TLSSocket {
    this._encoding = encoding;
    return this;
  }

  _startReading(): void {
    if (this._reading || this._id <= 0) return;
    this._reading = true;
    this._readLoop();
  }

  async _readLoop(): Promise<void> {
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

  write(data: any, encodingOrCb?: any, maybeCb?: any): boolean {
    if (this.destroyed || this._id <= 0) return false;
    let enc = "utf8";
    let cb: any = null;
    if (typeof encodingOrCb === "string") {
      enc = encodingOrCb;
      if (typeof maybeCb === "function") cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    const bytes = data instanceof Buffer ? data._bytes : Buffer.from(String(data), enc)._bytes;
    _net
      .tlsWrite(this._id, bytes)
      .then(() => {
        if (cb !== null) cb();
      })
      .catch((err: Error) => {
        this.emit("error", err);
      });
    return true;
  }

  end(data?: any, encodingOrCb?: any, maybeCb?: any): TLSSocket {
    const id = this._id;
    let cb: any = null;
    if (typeof data === "function") {
      cb = data;
      data = undefined;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    } else if (typeof maybeCb === "function") {
      cb = maybeCb;
    }
    if (data !== undefined) {
      this.write(data, typeof encodingOrCb === "string" ? encodingOrCb : "utf8", () => {
        if (id > 0) _net.tlsShutdownWrite(id);
        this.emit("finish");
        if (cb !== null) cb();
      });
    } else {
      if (id > 0) _net.tlsShutdownWrite(id);
      this.emit("finish");
      if (cb !== null) cb();
    }
    return this;
  }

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

  address(): AddressInfo {
    return {
      address: this.localAddress,
      family: this.remoteFamily !== "" ? this.remoteFamily : "IPv4",
      port: this.localPort,
    };
  }
}

export class Server extends EventEmitter {
  _id: i32 = -1;
  _closed: boolean = false;
  _cert: string;
  _key: string;
  _alpn: string;
  listening: boolean = false;

  constructor(options?: any, secureConnectionListener?: (socket: TLSSocket) => void) {
    super();
    this._cert = options !== undefined && options !== null ? pemToString(options.cert) : "";
    this._key = options !== undefined && options !== null ? pemToString(options.key) : "";
    this._alpn = options !== undefined && options !== null ? alpnToCsv(options.ALPNProtocols) : "";
    if (secureConnectionListener !== undefined) {
      this.on("secureConnection", secureConnectionListener);
    }
  }

  listen(port?: number, hostOrCb?: any, maybeCb?: any): Server {
    const p = port !== undefined ? Math.trunc(port) : 0;
    let host = "127.0.0.1";
    let cb: any = null;
    if (typeof hostOrCb === "string") {
      host = hostOrCb;
      if (typeof maybeCb === "function") cb = maybeCb;
    } else if (typeof hostOrCb === "function") {
      cb = hostOrCb;
    }
    if (cb !== null) {
      this.once("listening", cb);
    }
    this._id = _net.tlsListen(host, i32(p), this._cert, this._key, this._alpn);
    this.listening = true;
    this._closed = false;
    Promise.resolve(undefined).then(() => {
      this.emit("listening");
    });
    this._acceptLoop();
    return this;
  }

  async _acceptLoop(): Promise<void> {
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

  address(): AddressInfo | null {
    if (this._id <= 0) return null;
    const info = _net.tlsListenerAddr(this._id);
    return {
      address: info[0],
      family: info[1],
      port: Number(info[2]),
    };
  }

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

export function createServer(
  options: any,
  secureConnectionListener?: (socket: TLSSocket) => void
): Server {
  return new Server(options, secureConnectionListener);
}

export function connect(
  portOrOptions: any,
  hostOrCb?: any,
  optionsOrCb?: any,
  maybeCb?: any
): TLSSocket {
  let port = 443;
  let host = "127.0.0.1";
  let servername = "";
  let ca = "";
  let rejectUnauthorized = true;
  let alpn = "";
  let cb: any = null;

  if (typeof portOrOptions === "number") {
    port = Math.trunc(portOrOptions);
    if (typeof hostOrCb === "string") {
      host = hostOrCb;
      if (typeof optionsOrCb === "function") {
        cb = optionsOrCb;
      } else if (optionsOrCb !== undefined && optionsOrCb !== null) {
        if (optionsOrCb.servername !== undefined) servername = String(optionsOrCb.servername);
        if (optionsOrCb.ca !== undefined) ca = pemToString(optionsOrCb.ca);
        if (optionsOrCb.rejectUnauthorized === false) rejectUnauthorized = false;
        if (optionsOrCb.ALPNProtocols !== undefined) alpn = alpnToCsv(optionsOrCb.ALPNProtocols);
        if (typeof maybeCb === "function") cb = maybeCb;
      }
    } else if (typeof hostOrCb === "function") {
      cb = hostOrCb;
    } else if (hostOrCb !== undefined && hostOrCb !== null) {
      if (hostOrCb.host !== undefined) host = String(hostOrCb.host);
      if (hostOrCb.servername !== undefined) servername = String(hostOrCb.servername);
      if (hostOrCb.ca !== undefined) ca = pemToString(hostOrCb.ca);
      if (hostOrCb.rejectUnauthorized === false) rejectUnauthorized = false;
      if (hostOrCb.ALPNProtocols !== undefined) alpn = alpnToCsv(hostOrCb.ALPNProtocols);
      if (typeof optionsOrCb === "function") cb = optionsOrCb;
    }
  } else if (portOrOptions !== undefined && portOrOptions !== null) {
    if (portOrOptions.port !== undefined) port = Math.trunc(Number(portOrOptions.port));
    if (portOrOptions.host !== undefined) host = String(portOrOptions.host);
    if (portOrOptions.servername !== undefined) servername = String(portOrOptions.servername);
    if (portOrOptions.ca !== undefined) ca = pemToString(portOrOptions.ca);
    if (portOrOptions.rejectUnauthorized === false) rejectUnauthorized = false;
    if (portOrOptions.ALPNProtocols !== undefined) alpn = alpnToCsv(portOrOptions.ALPNProtocols);
    if (typeof hostOrCb === "function") cb = hostOrCb;
  }

  const sock = new TLSSocket(i32(-1));
  if (cb !== null) {
    sock.once("secureConnect", cb);
  }
  _net
    .tlsConnect(host, i32(port), servername, ca, rejectUnauthorized, alpn)
    .then((cid: i32) => {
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

  createServer(options: any, cb?: (socket: TLSSocket) => void): Server {
    return createServer(options, cb);
  }
  connect(a: any, b?: any, c?: any, d?: any): TLSSocket {
    return connect(a, b, c, d);
  }
}

export default new TlsModule();
