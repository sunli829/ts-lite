import * as _net from "host:tsl_std_net";
import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";
import { URL } from "node:url";
import { AddressInfo } from "node:net";

export interface AgentOptions {
  keepAlive?: boolean;
  maxSockets?: number;
}

export interface HttpServerOptions {
  cert?: string | Buffer;
  key?: string | Buffer;
}

export type HttpHeaderValue = string | number;
export type OutgoingHttpHeaders = Record<string, HttpHeaderValue>;
export type HttpRequestListener = (req: IncomingMessage, res: ServerResponse) => void;
export type HttpResponseListener = (res: IncomingMessage) => void;

export const METHODS: string[] = [
  "ACL",
  "BIND",
  "CHECKOUT",
  "CONNECT",
  "COPY",
  "DELETE",
  "GET",
  "HEAD",
  "LINK",
  "LOCK",
  "M-SEARCH",
  "MERGE",
  "MKACTIVITY",
  "MKCALENDAR",
  "MKCOL",
  "MOVE",
  "NOTIFY",
  "OPTIONS",
  "PATCH",
  "POST",
  "PROPFIND",
  "PROPPATCH",
  "PURGE",
  "PUT",
  "REBIND",
  "REPORT",
  "SEARCH",
  "SOURCE",
  "SUBSCRIBE",
  "TRACE",
  "UNBIND",
  "UNLINK",
  "UNLOCK",
  "UNSUBSCRIBE",
];

export const STATUS_CODES: Record<string, string> = {
  "100": "Continue",
  "101": "Switching Protocols",
  "102": "Processing",
  "103": "Early Hints",
  "200": "OK",
  "201": "Created",
  "202": "Accepted",
  "203": "Non-Authoritative Information",
  "204": "No Content",
  "205": "Reset Content",
  "206": "Partial Content",
  "300": "Multiple Choices",
  "301": "Moved Permanently",
  "302": "Found",
  "303": "See Other",
  "304": "Not Modified",
  "307": "Temporary Redirect",
  "308": "Permanent Redirect",
  "400": "Bad Request",
  "401": "Unauthorized",
  "402": "Payment Required",
  "403": "Forbidden",
  "404": "Not Found",
  "405": "Method Not Allowed",
  "406": "Not Acceptable",
  "408": "Request Timeout",
  "409": "Conflict",
  "410": "Gone",
  "411": "Length Required",
  "412": "Precondition Failed",
  "413": "Payload Too Large",
  "414": "URI Too Long",
  "415": "Unsupported Media Type",
  "416": "Range Not Satisfiable",
  "418": "I'm a Teapot",
  "422": "Unprocessable Entity",
  "426": "Upgrade Required",
  "429": "Too Many Requests",
  "500": "Internal Server Error",
  "501": "Not Implemented",
  "502": "Bad Gateway",
  "503": "Service Unavailable",
  "504": "Gateway Timeout",
  "505": "HTTP Version Not Supported",
};

export function _unpackMetaAndBody(packed: u8[]): { meta: any; body: Buffer } {
  const metaLen =
    i32(f64(packed[0])) |
    (i32(f64(packed[1])) << 8) |
    (i32(f64(packed[2])) << 16) |
    (i32(f64(packed[3])) << 24);
  const metaBytes: u8[] = [];
  for (let i: i32 = 0; i < metaLen; i++) {
    metaBytes.push(packed[4 + i]);
  }
  const bodyBytes: u8[] = [];
  for (let i: i32 = 4 + metaLen; i < packed.length; i++) {
    bodyBytes.push(packed[i]);
  }
  const metaText = new Buffer(metaBytes).toString("utf8");
  return { meta: JSON.parse(metaText), body: new Buffer(bodyBytes) };
}

export function _headersArrayToRecord(pairs: any): Record<string, string> {
  const out: Record<string, string> = {};
  if (pairs === undefined || pairs === null) return out;
  const n: number = pairs.length;
  for (let i = 0; i < n; i++) {
    const pair: any = pairs[i];
    const k = String(pair[0]).toLowerCase();
    const v = String(pair[1]);
    if (out[k] !== undefined) {
      out[k] = out[k] + ", " + v;
    } else {
      out[k] = v;
    }
  }
  return out;
}

export function _pemToString(val?: string | Buffer): string {
  if (val === undefined) return "";
  if (val instanceof Buffer) return val.toString("utf8");
  return val;
}

export function _recordToHeadersJson(hdrs: Record<string, string>): string {
  const ks = Object.keys(hdrs);
  const pairs: string[][] = [];
  for (let i = 0; i < ks.length; i++) {
    const v = hdrs[ks[i]];
    if (v !== undefined) {
      pairs.push([ks[i], v]);
    }
  }
  return JSON.stringify(pairs);
}

export class Agent {
  keepAlive: boolean;
  maxSockets: number;

  constructor(options?: AgentOptions) {
    this.keepAlive = options !== undefined && options.keepAlive === true;
    this.maxSockets =
      options !== undefined && options.maxSockets !== undefined
        ? options.maxSockets
        : 256;
  }

  destroy(): void {}
}

export const globalAgent: Agent = new Agent({ keepAlive: true });

export class IncomingMessage extends EventEmitter {
  method: string = "";
  url: string = "";
  httpVersion: string = "1.1";
  headers: Record<string, string> = {};
  rawHeaders: string[] = [];
  statusCode: number = 0;
  statusMessage: string = "";
  complete: boolean = false;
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
        if (enc !== null) {
          this.emit("data", this._body.toString(enc));
        } else {
          this.emit("data", this._body);
        }
      }
      this.complete = true;
      this.emit("end");
    });
  }
}

export class ServerResponse extends EventEmitter {
  statusCode: number = 200;
  statusMessage: string = "";
  headersSent: boolean = false;
  writableEnded: boolean = false;
  _reqId: i32;
  _headers: Record<string, string> = {};

  constructor(reqId: i32) {
    super();
    this._reqId = reqId;
  }

  setHeader(name: string, value: HttpHeaderValue): ServerResponse {
    this._headers[name.toLowerCase()] = String(value);
    return this;
  }

  getHeader(name: string): string | undefined {
    return this._headers[name.toLowerCase()];
  }

  getHeaderNames(): string[] {
    return Object.keys(this._headers);
  }

  getHeaders(): Record<string, string> {
    return this._headers;
  }

  hasHeader(name: string): boolean {
    return this._headers[name.toLowerCase()] !== undefined;
  }

  removeHeader(name: string): void {
    delete this._headers[name.toLowerCase()];
  }

  writeHead(statusCode: number, headers?: OutgoingHttpHeaders): ServerResponse;
  writeHead(
    statusCode: number,
    statusMessage: string,
    headers?: OutgoingHttpHeaders
  ): ServerResponse;
  writeHead(
    statusCode: number,
    reasonOrHeaders?: string | OutgoingHttpHeaders,
    maybeHeaders?: OutgoingHttpHeaders
  ): ServerResponse {
    this.statusCode = Math.trunc(statusCode);
    let hdrs: OutgoingHttpHeaders | undefined = undefined;
    if (typeof reasonOrHeaders === "string") {
      this.statusMessage = reasonOrHeaders;
      hdrs = maybeHeaders;
    } else {
      hdrs = reasonOrHeaders;
    }
    if (hdrs !== undefined) {
      const ks = Object.keys(hdrs);
      for (let i = 0; i < ks.length; i++) {
        const val = hdrs[ks[i]];
        if (val !== undefined) {
          this.setHeader(ks[i], val);
        }
      }
    }
    return this;
  }

  _flushHeaders(): void {
    if (this.headersSent) return;
    this.headersSent = true;
    _net.httpRespondHead(
      this._reqId,
      i32(this.statusCode),
      _recordToHeadersJson(this._headers)
    );
  }

  write(chunk: string | Buffer, encoding?: string): boolean {
    if (this.writableEnded) return false;
    this._flushHeaders();
    const bytes =
      chunk instanceof Buffer
        ? chunk._bytes
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8")._bytes;
    _net.httpRespondChunk(this._reqId, bytes);
    return true;
  }

  end(
    chunk?: string | Buffer | (() => void),
    encoding?: string | (() => void),
    cb?: () => void
  ): ServerResponse {
    if (this.writableEnded) return this;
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
    this._flushHeaders();
    this.writableEnded = true;
    let finalBytes: u8[] = [];
    if (payload !== undefined) {
      finalBytes =
        payload instanceof Buffer
          ? payload._bytes
          : Buffer.from(payload, enc)._bytes;
    }
    _net.httpRespondEnd(this._reqId, finalBytes);
    this.emit("finish");
    if (done !== undefined) {
      done();
    }
    return this;
  }
}

export class Server extends EventEmitter {
  _id: i32 = -1;
  _closed: boolean = false;
  _mode: string;
  _cert: string;
  _key: string;
  listening: boolean = false;

  constructor(
    optionsOrListener?: HttpServerOptions | HttpRequestListener,
    maybeListener?: HttpRequestListener,
    mode?: string
  ) {
    super();
    this._mode = mode !== undefined ? mode : "http1";
    this._cert = "";
    this._key = "";
    if (typeof optionsOrListener === "function") {
      this.on("request", optionsOrListener);
    } else if (optionsOrListener !== undefined) {
      if (optionsOrListener.cert !== undefined) {
        this._cert = _pemToString(optionsOrListener.cert);
      }
      if (optionsOrListener.key !== undefined) {
        this._key = _pemToString(optionsOrListener.key);
      }
      if (maybeListener !== undefined) {
        this.on("request", maybeListener);
      }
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
    this._id = _net.httpServerListen(host, i32(p), this._mode, this._cert, this._key);
    this.listening = true;
    this._closed = false;
    Promise.resolve(undefined).then(() => {
      this.emit("listening");
    });
    this._serveLoop();
    return this;
  }

  async _serveLoop(): Promise<void> {
    while (!this._closed && this._id > 0) {
      try {
        const packed = await _net.httpServerNextRequest(this._id);
        if (packed.length === 0) return;
        const unpacked = _unpackMetaAndBody(packed);
        const meta: any = unpacked.meta;
        const req = new IncomingMessage();
        req.method = String(meta.method);
        req.url = String(meta.url);
        req.httpVersion = String(meta.http_version);
        req.headers = _headersArrayToRecord(meta.headers);
        const rawHdrs: string[] = [];
        const hp: any = meta.headers;
        for (let i = 0; i < hp.length; i++) {
          rawHdrs.push(String(hp[i][0]));
          rawHdrs.push(String(hp[i][1]));
        }
        req.rawHeaders = rawHdrs;
        const res = new ServerResponse(i32(Math.trunc(Number(meta.req_id))));
        this.emit("request", req, res);
        req._deliver(unpacked.body);
      } catch (e) {
        if (!this._closed) {
          this.emit("error", e);
        }
        return;
      }
    }
  }

  address(): AddressInfo | null {
    if (this._id <= 0) return null;
    const info = _net.httpServerAddr(this._id);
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
      _net.httpServerClose(id);
    }
    this.emit("close");
    return this;
  }
}

export interface RequestOptions {
  protocol?: string;
  hostname?: string;
  host?: string;
  port?: number;
  path?: string;
  method?: string;
  headers?: OutgoingHttpHeaders;
  ca?: string | Buffer;
  rejectUnauthorized?: boolean;
}

export class ClientRequest extends EventEmitter {
  _protocol: string;
  _host: string;
  _port: number;
  _path: string;
  _method: string;
  _headers: Record<string, string> = {};
  _bodyChunks: Buffer[] = [];
  _ca: string = "";
  _rejectUnauthorized: boolean = true;
  _ended: boolean = false;

  constructor(
    options: RequestOptions,
    cb?: HttpResponseListener,
    defaultProtocol?: string
  ) {
    super();
    this._protocol =
      options.protocol !== undefined
        ? options.protocol
        : defaultProtocol !== undefined
          ? defaultProtocol
          : "http:";
    this._host =
      options.hostname !== undefined
        ? options.hostname
        : options.host !== undefined
          ? options.host
          : "127.0.0.1";
    const defaultPort = this._protocol === "https:" ? 443 : 80;
    this._port = options.port !== undefined ? Math.trunc(options.port) : defaultPort;
    this._path = options.path !== undefined && options.path !== "" ? options.path : "/";
    this._method = options.method !== undefined ? options.method.toUpperCase() : "GET";
    if (options.ca !== undefined) {
      this._ca = _pemToString(options.ca);
    }
    if (options.rejectUnauthorized === false) {
      this._rejectUnauthorized = false;
    }
    if (options.headers !== undefined) {
      const hdrs = options.headers;
      const ks = Object.keys(hdrs);
      for (let i = 0; i < ks.length; i++) {
        const val = hdrs[ks[i]];
        if (val !== undefined) {
          this._headers[ks[i].toLowerCase()] = String(val);
        }
      }
    }
    if (cb !== undefined) {
      this.once("response", cb);
    }
  }

  setHeader(name: string, value: HttpHeaderValue): void {
    this._headers[name.toLowerCase()] = String(value);
  }

  getHeader(name: string): string | undefined {
    return this._headers[name.toLowerCase()];
  }

  removeHeader(name: string): void {
    delete this._headers[name.toLowerCase()];
  }

  write(chunk: string | Buffer, encoding?: string): boolean {
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(chunk, encoding !== undefined ? encoding : "utf8");
    this._bodyChunks.push(buf);
    return true;
  }

  end(
    chunk?: string | Buffer | (() => void),
    encoding?: string | (() => void),
    cb?: () => void
  ): ClientRequest {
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
    const scheme = this._protocol === "https:" ? "https" : "http";
    const url = `${scheme}://${this._host}:${this._port}${this._path}`;
    const protoHint = scheme === "https" ? "auto" : "http1";

    const onDone = done;
    _net
      .httpClientRequest(
        this._method,
        url,
        _recordToHeadersJson(this._headers),
        body._bytes,
        protoHint,
        this._ca,
        this._rejectUnauthorized
      )
      .then((packed: u8[]) => {
        const unpacked = _unpackMetaAndBody(packed);
        const meta: any = unpacked.meta;
        const res = new IncomingMessage();
        res.statusCode = Number(meta.status);
        res.statusMessage = String(meta.status_message);
        res.httpVersion = String(meta.http_version);
        res.headers = _headersArrayToRecord(meta.headers);
        this.emit("response", res);
        res._deliver(unpacked.body);
        if (onDone !== undefined) onDone!();
      })
      .catch((err: Error) => {
        this.emit("error", err);
      });
    return this;
  }
}

export function _parseRequestArgs(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb: RequestOptions | HttpResponseListener | undefined,
  maybeCb: HttpResponseListener | undefined,
  defaultProtocol: string
): { opts: RequestOptions; cb: HttpResponseListener | undefined } {
  const opts: RequestOptions = { protocol: defaultProtocol };
  let cb: HttpResponseListener | undefined = undefined;
  const applyExtra = (o?: RequestOptions): void => {
    if (o === undefined) return;
    if (o.protocol !== undefined) opts.protocol = o.protocol;
    if (o.hostname !== undefined) opts.hostname = o.hostname;
    if (o.host !== undefined) opts.host = o.host;
    if (o.port !== undefined) opts.port = o.port;
    if (o.path !== undefined) opts.path = o.path;
    if (o.method !== undefined) opts.method = o.method;
    if (o.headers !== undefined) opts.headers = o.headers;
    if (o.ca !== undefined) opts.ca = o.ca;
    if (o.rejectUnauthorized === false) opts.rejectUnauthorized = false;
  };
  if (typeof urlOrOpts === "string") {
    const u = new URL(urlOrOpts);
    opts.protocol = u.protocol;
    opts.hostname = u.hostname;
    opts.port = u.port !== "" ? Number(u.port) : u.protocol === "https:" ? 443 : 80;
    opts.path = u.pathname + u.search;
    if (typeof optsOrCb === "function") {
      cb = optsOrCb;
    } else {
      applyExtra(optsOrCb);
      cb = maybeCb;
    }
  } else if (urlOrOpts instanceof URL) {
    opts.protocol = urlOrOpts.protocol;
    opts.hostname = urlOrOpts.hostname;
    opts.port =
      urlOrOpts.port !== "" ? Number(urlOrOpts.port) : urlOrOpts.protocol === "https:" ? 443 : 80;
    opts.path = urlOrOpts.pathname + urlOrOpts.search;
    if (typeof optsOrCb === "function") {
      cb = optsOrCb;
    } else {
      applyExtra(optsOrCb);
      cb = maybeCb;
    }
  } else {
    applyExtra(urlOrOpts);
    if (typeof optsOrCb === "function") cb = optsOrCb;
  }
  return { opts, cb };
}

export function createServer(
  optionsOrListener?: HttpServerOptions | HttpRequestListener,
  maybeListener?: HttpRequestListener
): Server {
  return new Server(optionsOrListener, maybeListener, "http1");
}

export function request(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb?: RequestOptions | HttpResponseListener,
  maybeCb?: HttpResponseListener
): ClientRequest {
  const parsed = _parseRequestArgs(urlOrOpts, optsOrCb, maybeCb, "http:");
  return new ClientRequest(parsed.opts, parsed.cb, "http:");
}

export function get(
  urlOrOpts: string | URL | RequestOptions,
  optsOrCb?: RequestOptions | HttpResponseListener,
  maybeCb?: HttpResponseListener
): ClientRequest {
  const req = request(urlOrOpts, optsOrCb, maybeCb);
  req.end();
  return req;
}

class HttpModule {
  METHODS: string[] = METHODS;
  STATUS_CODES: Record<string, string> = STATUS_CODES;
  Agent = Agent;
  globalAgent: Agent = globalAgent;
  IncomingMessage = IncomingMessage;
  ServerResponse = ServerResponse;
  Server = Server;
  ClientRequest = ClientRequest;

  createServer(
    a?: HttpServerOptions | HttpRequestListener,
    b?: HttpRequestListener
  ): Server {
    return createServer(a, b);
  }
  request(
    urlOrOpts: string | URL | RequestOptions,
    optsOrCb?: RequestOptions | HttpResponseListener,
    maybeCb?: HttpResponseListener
  ): ClientRequest {
    return request(urlOrOpts, optsOrCb, maybeCb);
  }
  get(
    urlOrOpts: string | URL | RequestOptions,
    optsOrCb?: RequestOptions | HttpResponseListener,
    maybeCb?: HttpResponseListener
  ): ClientRequest {
    return get(urlOrOpts, optsOrCb, maybeCb);
  }
}

export default new HttpModule();
