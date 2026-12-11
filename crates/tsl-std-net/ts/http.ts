import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";
import { URL } from "node:url";
import { Socket, Server as NetServer, AddressInfo, createServer as createNetServer, connect } from "node:net";

export const METHODS: string[] = [
  "DELETE",
  "GET",
  "HEAD",
  "OPTIONS",
  "PATCH",
  "POST",
  "PUT",
  "TRACE",
];

export const STATUS_CODES: Record<string, string> = {
  "100": "Continue",
  "101": "Switching Protocols",
  "200": "OK",
  "201": "Created",
  "202": "Accepted",
  "204": "No Content",
  "206": "Partial Content",
  "301": "Moved Permanently",
  "302": "Found",
  "304": "Not Modified",
  "307": "Temporary Redirect",
  "308": "Permanent Redirect",
  "400": "Bad Request",
  "401": "Unauthorized",
  "403": "Forbidden",
  "404": "Not Found",
  "405": "Method Not Allowed",
  "408": "Request Timeout",
  "409": "Conflict",
  "413": "Payload Too Large",
  "415": "Unsupported Media Type",
  "422": "Unprocessable Entity",
  "429": "Too Many Requests",
  "500": "Internal Server Error",
  "501": "Not Implemented",
  "502": "Bad Gateway",
  "503": "Service Unavailable",
  "504": "Gateway Timeout",
};

function statusText(code: number): string {
  const s = STATUS_CODES[String(Math.trunc(code))];
  return s !== undefined ? s : "OK";
}

function decodeChunked(raw: Buffer): Buffer {
  const parts: Buffer[] = [];
  let pos = 0;
  while (pos < raw.length) {
    const crlf = raw.indexOf("\r\n", pos);
    if (crlf === -1) break;
    const sizeHex = raw.toString("utf8", pos, crlf).split(";")[0].trim();
    const size = parseInt(sizeHex, 16);
    if (Number.isNaN(size) || size === 0) break;
    const start = crlf + 2;
    parts.push(raw.subarray(start, start + size));
    pos = start + size + 2;
  }
  return Buffer.concat(parts);
}

export class IncomingMessage extends EventEmitter {
  method: string = "";
  url: string = "";
  httpVersion: string = "1.1";
  headers: Record<string, string> = {};
  statusCode: number = 0;
  statusMessage: string = "";
  _encoding: string | null = null;
  _body: Buffer = Buffer.alloc(0);
  _delivered: boolean = false;

  setEncoding(encoding: string): IncomingMessage {
    this._encoding = encoding;
    return this;
  }

  _deliver(body: Buffer): void {
    this._body = body;
    Promise.resolve(undefined).then(() => {
      if (this._delivered) return;
      this._delivered = true;
      if (this._body.length > 0) {
        const enc = this._encoding;
        const chunk: any = enc !== null ? this._body.toString(enc) : this._body;
        this.emit("data", chunk);
      }
      this.emit("end");
    });
  }
}

export class ServerResponse extends EventEmitter {
  statusCode: number = 200;
  statusMessage: string = "";
  headersSent: boolean = false;
  writableEnded: boolean = false;
  _socket: Socket;
  _headers: Record<string, string> = {};
  _chunks: Buffer[] = [];

  constructor(socket: Socket) {
    super();
    this._socket = socket;
  }

  setHeader(name: string, value: string | number): ServerResponse {
    this._headers[name.toLowerCase()] = String(value);
    return this;
  }

  getHeader(name: string): string | undefined {
    return this._headers[name.toLowerCase()];
  }

  hasHeader(name: string): boolean {
    return this._headers[name.toLowerCase()] !== undefined;
  }

  removeHeader(name: string): void {
    delete this._headers[name.toLowerCase()];
  }

  writeHead(
    statusCode: number,
    reasonOrHeaders?: any,
    maybeHeaders?: any
  ): ServerResponse {
    this.statusCode = Math.trunc(statusCode);
    let hdrs: any = undefined;
    if (typeof reasonOrHeaders === "string") {
      this.statusMessage = reasonOrHeaders;
      hdrs = maybeHeaders;
    } else if (reasonOrHeaders !== undefined) {
      hdrs = reasonOrHeaders;
    }
    if (hdrs !== undefined && hdrs !== null) {
      const ks = Object.keys(hdrs);
      for (let i = 0; i < ks.length; i++) {
        const val: any = hdrs[ks[i]];
        if (val !== undefined) {
          this.setHeader(ks[i], String(val));
        }
      }
    }
    return this;
  }

  write(chunk: string | Buffer, encoding?: string): boolean {
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8");
    this._chunks.push(buf);
    return true;
  }

  end(chunk?: string | Buffer, encoding?: string): ServerResponse {
    if (this.writableEnded) return this;
    if (chunk !== undefined) {
      this.write(chunk, encoding);
    }
    this.writableEnded = true;
    const body = Buffer.concat(this._chunks);
    const reason =
      this.statusMessage !== "" ? this.statusMessage : statusText(this.statusCode);
    if (!this.hasHeader("content-length")) {
      this.setHeader("content-length", body.length);
    }
    if (!this.hasHeader("connection")) {
      this.setHeader("connection", "close");
    }
    let head = `HTTP/1.1 ${this.statusCode} ${reason}\r\n`;
    const ks = Object.keys(this._headers);
    for (let i = 0; i < ks.length; i++) {
      const k = ks[i];
      head += `${k}: ${this._headers[k]}\r\n`;
    }
    head += "\r\n";
    this.headersSent = true;
    const payload = Buffer.concat([Buffer.from(head, "utf8"), body]);
    this._socket.end(payload, () => {
      this._socket.destroy();
      this.emit("finish");
    });
    return this;
  }
}

export class Server extends EventEmitter {
  _netServer: NetServer;

  constructor(requestListener?: (req: IncomingMessage, res: ServerResponse) => void) {
    super();
    if (requestListener !== undefined) {
      this.on("request", requestListener);
    }
    this._netServer = createNetServer((socket: Socket) => {
      this._handleConnection(socket);
    });
    this._netServer.allowHalfOpen = true;
    this._netServer.on("error", (err: any) => this.emit("error", err));
    this._netServer.on("close", () => this.emit("close"));
  }

  _handleConnection(socket: Socket): void {
    let raw = Buffer.alloc(0);
    let handled = false;

    const tryParse = (eof: boolean): void => {
      if (handled) return;
      const sep = raw.indexOf("\r\n\r\n");
      if (sep === -1) return;
      const headText = raw.toString("utf8", 0, sep);
      const lines = headText.split("\r\n");
      if (lines.length === 0) return;
      const reqLine = lines[0].split(" ");
      const method = reqLine[0] !== undefined ? reqLine[0] : "GET";
      const url = reqLine[1] !== undefined ? reqLine[1] : "/";
      const ver =
        reqLine[2] !== undefined && reqLine[2].startsWith("HTTP/")
          ? reqLine[2].slice(5)
          : "1.1";
      const headers: Record<string, string> = {};
      for (let i = 1; i < lines.length; i++) {
        const colon = lines[i].indexOf(":");
        if (colon > 0) {
          const k = lines[i].slice(0, colon).trim().toLowerCase();
          const v = lines[i].slice(colon + 1).trim();
          headers[k] = v;
        }
      }
      const bodyStart = sep + 4;
      const clStr = headers["content-length"];
      const contentLen = clStr !== undefined ? Number(clStr) : 0;
      const te = headers["transfer-encoding"];
      const isChunked = te !== undefined && te.toLowerCase().includes("chunked");

      if (!eof) {
        if (isChunked) {
          if (raw.indexOf("0\r\n\r\n", bodyStart) === -1) return;
        } else if (raw.length - bodyStart < contentLen) {
          return;
        }
      }

      handled = true;
      let body = raw.subarray(bodyStart);
      if (isChunked) {
        body = decodeChunked(body);
      } else if (contentLen > 0 && body.length > contentLen) {
        body = body.subarray(0, contentLen);
      }

      const req = new IncomingMessage();
      req.method = method;
      req.url = url;
      req.httpVersion = ver;
      req.headers = headers;
      const res = new ServerResponse(socket);
      this.emit("request", req, res);
      req._deliver(body);
    };

    socket.on("data", (chunk: any) => {
      const b = chunk instanceof Buffer ? chunk : Buffer.from(String(chunk), "utf8");
      raw = Buffer.concat([raw, b]);
      tryParse(false);
    });
    socket.on("end", () => {
      tryParse(true);
    });
  }

  listen(port?: number, hostOrCb?: any, maybeCb?: any): Server {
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
    this._netServer.listen(port, host, () => {
      this.emit("listening");
    });
    return this;
  }

  address(): AddressInfo | null {
    return this._netServer.address();
  }

  close(cb?: () => void): Server {
    this._netServer.close(cb);
    return this;
  }
}

export interface RequestOptions {
  hostname?: string;
  host?: string;
  port?: number;
  path?: string;
  method?: string;
  headers?: any;
}

export class ClientRequest extends EventEmitter {
  _host: string;
  _port: number;
  _path: string;
  _method: string;
  _headers: Record<string, string> = {};
  _bodyChunks: Buffer[] = [];
  _ended: boolean = false;

  constructor(options: RequestOptions, cb?: any) {
    super();
    this._host =
      options.hostname !== undefined
        ? options.hostname
        : options.host !== undefined
          ? options.host
          : "127.0.0.1";
    this._port = options.port !== undefined ? Math.trunc(options.port) : 80;
    this._path = options.path !== undefined && options.path !== "" ? options.path : "/";
    this._method = options.method !== undefined ? options.method.toUpperCase() : "GET";
    if (options.headers !== undefined) {
      const hdrs: any = options.headers;
      const ks = Object.keys(hdrs);
      for (let i = 0; i < ks.length; i++) {
        this._headers[ks[i].toLowerCase()] = String(hdrs[ks[i]]);
      }
    }
    if (typeof cb === "function") {
      this.once("response", cb);
    }
  }

  setHeader(name: string, value: string | number): void {
    this._headers[name.toLowerCase()] = String(value);
  }

  write(chunk: string | Buffer, encoding?: string): boolean {
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8");
    this._bodyChunks.push(buf);
    return true;
  }

  end(chunk?: string | Buffer, encoding?: string): ClientRequest {
    if (this._ended) return this;
    if (chunk !== undefined) {
      this.write(chunk, encoding);
    }
    this._ended = true;
    const body = Buffer.concat(this._bodyChunks);
    if (this._headers["host"] === undefined) {
      this._headers["host"] =
        this._port === 80 ? this._host : `${this._host}:${this._port}`;
    }
    if (this._headers["connection"] === undefined) {
      this._headers["connection"] = "close";
    }
    if (body.length > 0 && this._headers["content-length"] === undefined) {
      this._headers["content-length"] = String(body.length);
    }
    let head = `${this._method} ${this._path} HTTP/1.1\r\n`;
    const ks = Object.keys(this._headers);
    for (let i = 0; i < ks.length; i++) {
      head += `${ks[i]}: ${this._headers[ks[i]]}\r\n`;
    }
    head += "\r\n";

    const sock = connect(this._port, this._host);
    let raw = Buffer.alloc(0);

    sock.on("connect", () => {
      sock.end(Buffer.concat([Buffer.from(head, "utf8"), body]));
    });
    sock.on("data", (data: any) => {
      const b = data instanceof Buffer ? data : Buffer.from(String(data), "utf8");
      raw = Buffer.concat([raw, b]);
    });
    sock.on("end", () => {
      const sep = raw.indexOf("\r\n\r\n");
      if (sep === -1) {
        this.emit("error", new Error("Invalid HTTP response"));
        return;
      }
      const headText = raw.toString("utf8", 0, sep);
      const lines = headText.split("\r\n");
      const statusLine = lines[0];
      const sp1 = statusLine.indexOf(" ");
      const sp2 = sp1 !== -1 ? statusLine.indexOf(" ", sp1 + 1) : -1;
      const code =
        sp1 !== -1
          ? Number(sp2 !== -1 ? statusLine.slice(sp1 + 1, sp2) : statusLine.slice(sp1 + 1))
          : 200;
      const msg = sp2 !== -1 ? statusLine.slice(sp2 + 1) : "";
      const headers: Record<string, string> = {};
      for (let i = 1; i < lines.length; i++) {
        const colon = lines[i].indexOf(":");
        if (colon > 0) {
          headers[lines[i].slice(0, colon).trim().toLowerCase()] = lines[i]
            .slice(colon + 1)
            .trim();
        }
      }
      let respBody = raw.subarray(sep + 4);
      const te = headers["transfer-encoding"];
      if (te !== undefined && te.toLowerCase().includes("chunked")) {
        respBody = decodeChunked(respBody);
      }
      const res = new IncomingMessage();
      res.statusCode = code;
      res.statusMessage = msg;
      res.headers = headers;
      this.emit("response", res);
      res._deliver(respBody);
    });
    sock.on("error", (err: any) => {
      this.emit("error", err);
    });
    return this;
  }
}

function parseUrlToOptions(url: string | URL): RequestOptions {
  const u = url instanceof URL ? url : new URL(url);
  return {
    hostname: u.hostname,
    port: u.port !== "" ? Number(u.port) : u.protocol === "https:" ? 443 : 80,
    path: u.pathname + u.search,
  };
}

export function createServer(
  requestListener?: (req: IncomingMessage, res: ServerResponse) => void
): Server {
  return new Server(requestListener);
}

export function request(
  urlOrOpts: any,
  optsOrCb?: any,
  maybeCb?: any
): ClientRequest {
  let opts: RequestOptions = {};
  let cb: any = undefined;
  if (typeof urlOrOpts === "string") {
    opts = parseUrlToOptions(urlOrOpts);
    if (typeof optsOrCb === "function") {
      cb = optsOrCb;
    } else if (optsOrCb !== undefined && optsOrCb !== null) {
      if (typeof optsOrCb.method === "string") opts.method = String(optsOrCb.method);
      if (optsOrCb.headers !== undefined) opts.headers = optsOrCb.headers;
      if (typeof optsOrCb.path === "string") opts.path = String(optsOrCb.path);
      if (typeof maybeCb === "function") cb = maybeCb;
    }
  } else if (urlOrOpts instanceof URL) {
    opts = parseUrlToOptions(urlOrOpts);
    if (typeof optsOrCb === "function") {
      cb = optsOrCb;
    } else if (optsOrCb !== undefined && optsOrCb !== null) {
      if (typeof optsOrCb.method === "string") opts.method = String(optsOrCb.method);
      if (optsOrCb.headers !== undefined) opts.headers = optsOrCb.headers;
      if (typeof optsOrCb.path === "string") opts.path = String(optsOrCb.path);
      if (typeof maybeCb === "function") cb = maybeCb;
    }
  } else {
    if (typeof urlOrOpts.hostname === "string") opts.hostname = String(urlOrOpts.hostname);
    if (typeof urlOrOpts.host === "string") opts.host = String(urlOrOpts.host);
    if (typeof urlOrOpts.port === "number") opts.port = Number(urlOrOpts.port);
    if (typeof urlOrOpts.path === "string") opts.path = String(urlOrOpts.path);
    if (typeof urlOrOpts.method === "string") opts.method = String(urlOrOpts.method);
    if (urlOrOpts.headers !== undefined) opts.headers = urlOrOpts.headers;
    if (typeof optsOrCb === "function") cb = optsOrCb;
  }
  return new ClientRequest(opts, cb);
}

export function get(
  urlOrOpts: any,
  optsOrCb?: any,
  maybeCb?: any
): ClientRequest {
  const req = request(urlOrOpts, optsOrCb, maybeCb);
  req.end();
  return req;
}

class HttpModule {
  METHODS: string[] = METHODS;
  STATUS_CODES: Record<string, string> = STATUS_CODES;
  IncomingMessage = IncomingMessage;
  ServerResponse = ServerResponse;
  Server = Server;
  ClientRequest = ClientRequest;

  createServer(cb?: (req: IncomingMessage, res: ServerResponse) => void): Server {
    return createServer(cb);
  }
  request(urlOrOpts: any, optsOrCb?: any, maybeCb?: any): ClientRequest {
    return request(urlOrOpts, optsOrCb, maybeCb);
  }
  get(urlOrOpts: any, optsOrCb?: any, maybeCb?: any): ClientRequest {
    return get(urlOrOpts, optsOrCb, maybeCb);
  }
}

export default new HttpModule();
