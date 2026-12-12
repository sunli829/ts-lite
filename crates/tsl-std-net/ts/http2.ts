import * as _net from "host:tsl_std_net";
import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";
import { AddressInfo } from "node:net";
import {
  _headersArrayToRecord,
  _pemToString,
  _recordToHeadersJson,
  _unpackMetaAndBody,
} from "node:http";

export interface Http2Constants {
  HTTP2_HEADER_STATUS: string;
  HTTP2_HEADER_METHOD: string;
  HTTP2_HEADER_AUTHORITY: string;
  HTTP2_HEADER_SCHEME: string;
  HTTP2_HEADER_PATH: string;
  HTTP2_HEADER_CONTENT_TYPE: string;
  HTTP2_HEADER_CONTENT_LENGTH: string;
  NGHTTP2_NO_ERROR: number;
  NGHTTP2_PROTOCOL_ERROR: number;
  NGHTTP2_INTERNAL_ERROR: number;
  NGHTTP2_CANCEL: number;
  HTTP_STATUS_OK: number;
  HTTP_STATUS_CREATED: number;
  HTTP_STATUS_NO_CONTENT: number;
  HTTP_STATUS_BAD_REQUEST: number;
  HTTP_STATUS_NOT_FOUND: number;
  HTTP_STATUS_INTERNAL_SERVER_ERROR: number;
}

export const constants: Http2Constants = {
  HTTP2_HEADER_STATUS: ":status",
  HTTP2_HEADER_METHOD: ":method",
  HTTP2_HEADER_AUTHORITY: ":authority",
  HTTP2_HEADER_SCHEME: ":scheme",
  HTTP2_HEADER_PATH: ":path",
  HTTP2_HEADER_CONTENT_TYPE: "content-type",
  HTTP2_HEADER_CONTENT_LENGTH: "content-length",
  NGHTTP2_NO_ERROR: 0,
  NGHTTP2_PROTOCOL_ERROR: 1,
  NGHTTP2_INTERNAL_ERROR: 2,
  NGHTTP2_CANCEL: 8,
  HTTP_STATUS_OK: 200,
  HTTP_STATUS_CREATED: 201,
  HTTP_STATUS_NO_CONTENT: 204,
  HTTP_STATUS_BAD_REQUEST: 400,
  HTTP_STATUS_NOT_FOUND: 404,
  HTTP_STATUS_INTERNAL_SERVER_ERROR: 500,
};

export class ServerHttp2Stream extends EventEmitter {
  _reqId: i32;
  headersSent: boolean = false;
  closed: boolean = false;
  destroyed: boolean = false;
  _encoding: string | null = null;
  _body: Buffer = Buffer.alloc(0);
  _delivered: boolean = false;

  constructor(reqId: i32) {
    super();
    this._reqId = reqId;
  }

  setEncoding(encoding: string): ServerHttp2Stream {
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

  respond(headers?: any, options?: any): void {
    if (this.headersSent) return;
    this.headersSent = true;
    let status = 200;
    const rec: Record<string, string> = {};
    if (headers !== undefined && headers !== null) {
      const ks = Object.keys(headers);
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i].toLowerCase();
        const v: any = headers[ks[i]];
        if (k === ":status") {
          status = Math.trunc(Number(v));
        } else if (!k.startsWith(":") && v !== undefined) {
          rec[k] = String(v);
        }
      }
    }
    _net.httpRespondHead(this._reqId, i32(status), _recordToHeadersJson(rec));
    if (options !== undefined && options !== null && options.endStream === true) {
      this.end();
    }
  }

  write(chunk: any, encoding?: string): boolean {
    if (this.closed) return false;
    if (!this.headersSent) {
      this.respond({ ":status": 200 });
    }
    const bytes =
      chunk instanceof Buffer
        ? chunk._bytes
        : Buffer.from(String(chunk), encoding !== undefined ? encoding : "utf8")._bytes;
    _net.httpRespondChunk(this._reqId, bytes);
    return true;
  }

  end(chunk?: any, encoding?: string, cb?: any): ServerHttp2Stream {
    if (this.closed) return this;
    if (typeof chunk === "function") {
      cb = chunk;
      chunk = undefined;
    } else if (typeof encoding === "function") {
      cb = encoding;
      encoding = undefined;
    }
    if (!this.headersSent) {
      this.respond({ ":status": 200 });
    }
    this.closed = true;
    let finalBytes: u8[] = [];
    if (chunk !== undefined && chunk !== null) {
      finalBytes =
        chunk instanceof Buffer
          ? chunk._bytes
          : Buffer.from(String(chunk), encoding !== undefined ? encoding : "utf8")._bytes;
    }
    _net.httpRespondEnd(this._reqId, finalBytes);
    this.emit("finish");
    this.emit("close");
    if (typeof cb === "function") cb();
    return this;
  }

  close(): void {
    if (!this.closed) {
      this.end();
    }
  }
}

export class Http2Server extends EventEmitter {
  _id: i32 = -1;
  _closed: boolean = false;
  _mode: string;
  _cert: string;
  _key: string;
  listening: boolean = false;

  constructor(mode: string, options?: any, onStreamListener?: any) {
    super();
    this._mode = mode;
    this._cert = "";
    this._key = "";
    if (typeof options === "function") {
      this.on("stream", options);
    } else if (options !== undefined && options !== null) {
      if (options.cert !== undefined) {
        this._cert = _pemToString(options.cert);
      }
      if (options.key !== undefined) {
        this._key = _pemToString(options.key);
      }
      if (typeof onStreamListener === "function") {
        this.on("stream", onStreamListener);
      }
    }
  }

  listen(port?: number, hostOrCb?: any, maybeCb?: any): Http2Server {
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
        const rec = _headersArrayToRecord(meta.headers);
        const headers: any = {};
        const rks = Object.keys(rec);
        for (let i = 0; i < rks.length; i++) {
          headers[rks[i]] = rec[rks[i]];
        }
        headers[":method"] = String(meta.method);
        headers[":path"] = String(meta.url);
        headers[":scheme"] = String(meta.scheme);
        headers[":authority"] = String(meta.authority);
        const stream = new ServerHttp2Stream(i32(Math.trunc(Number(meta.req_id))));
        this.emit("stream", stream, headers);
        stream._deliver(unpacked.body);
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

  close(cb?: () => void): Http2Server {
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

export class ClientHttp2Stream extends EventEmitter {
  _session: ClientHttp2Session;
  _method: string;
  _path: string;
  _headers: Record<string, string>;
  _bodyChunks: Buffer[] = [];
  _encoding: string | null = null;
  _ended: boolean = false;
  closed: boolean = false;

  constructor(
    session: ClientHttp2Session,
    method: string,
    path: string,
    headers: Record<string, string>,
    endStream: boolean
  ) {
    super();
    this._session = session;
    this._method = method;
    this._path = path;
    this._headers = headers;
    if (endStream) {
      Promise.resolve(undefined).then(() => {
        if (!this._ended) {
          this.end();
        }
      });
    }
  }

  setEncoding(encoding: string): ClientHttp2Stream {
    this._encoding = encoding;
    return this;
  }

  write(chunk: any, encoding?: string): boolean {
    if (this._ended) return false;
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(String(chunk), encoding !== undefined ? encoding : "utf8");
    this._bodyChunks.push(buf);
    return true;
  }

  end(chunk?: any, encoding?: string, cb?: any): ClientHttp2Stream {
    if (this._ended) return this;
    if (typeof chunk === "function") {
      cb = chunk;
      chunk = undefined;
    } else if (typeof encoding === "function") {
      cb = encoding;
      encoding = undefined;
    }
    if (chunk !== undefined) {
      this.write(chunk, encoding);
    }
    this._ended = true;
    const body = Buffer.concat(this._bodyChunks);
    this._dispatch(body, cb);
    return this;
  }

  async _dispatch(body: Buffer, cb?: any): Promise<void> {
    try {
      const sid = await this._session._ensureConnected();
      const packed = await _net.h2Request(
        sid,
        this._method,
        this._path,
        _recordToHeadersJson(this._headers),
        body._bytes
      );
      const unpacked = _unpackMetaAndBody(packed);
      const meta: any = unpacked.meta;
      const rec = _headersArrayToRecord(meta.headers);
      const respHeaders: any = {};
      const rks = Object.keys(rec);
      for (let i = 0; i < rks.length; i++) {
        respHeaders[rks[i]] = rec[rks[i]];
      }
      respHeaders[":status"] = Number(meta.status);
      this.emit("response", respHeaders);
      if (unpacked.body.length > 0) {
        const enc = this._encoding;
        const chunk: any = enc !== null ? unpacked.body.toString(enc) : unpacked.body;
        this.emit("data", chunk);
      }
      this.closed = true;
      this.emit("end");
      this.emit("close");
      if (typeof cb === "function") cb();
    } catch (e) {
      this.closed = true;
      this.emit("error", e);
      this.emit("close");
    }
  }
}

export class ClientHttp2Session extends EventEmitter {
  _url: string;
  _ca: string;
  _rejectUnauthorized: boolean;
  _connectPromise: Promise<i32>;
  _id: i32 = -1;
  alpnProtocol: string = "";
  closed: boolean = false;
  destroyed: boolean = false;

  constructor(authority: string, options?: any, listener?: any) {
    super();
    this._url = authority;
    this._ca = "";
    this._rejectUnauthorized = true;
    if (options !== undefined && options !== null) {
      if (options.ca !== undefined && options.ca !== null) {
        this._ca = _pemToString(options.ca);
      }
      if (options.rejectUnauthorized === false) {
        this._rejectUnauthorized = false;
      }
    }
    if (typeof listener === "function") {
      this.once("connect", listener);
    }
    this._connectPromise = _net.h2Connect(this._url, this._ca, this._rejectUnauthorized);
    this._connectPromise
      .then((sid: i32) => {
        this._id = sid;
        this.alpnProtocol = _net.h2SessionAlpn(sid);
        this.emit("connect", this);
      })
      .catch((err: Error) => {
        this.emit("error", err);
      });
  }

  async _ensureConnected(): Promise<i32> {
    if (this._id > 0) return this._id;
    const sid = await this._connectPromise;
    this._id = sid;
    return sid;
  }

  request(headers?: any, options?: any): ClientHttp2Stream {
    let method = "GET";
    let path = "/";
    const rec: Record<string, string> = {};
    if (headers !== undefined && headers !== null) {
      const ks = Object.keys(headers);
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i].toLowerCase();
        const v: any = headers[ks[i]];
        if (k === ":method") {
          method = String(v).toUpperCase();
        } else if (k === ":path") {
          path = String(v);
        } else if (!k.startsWith(":") && v !== undefined) {
          rec[k] = String(v);
        }
      }
    }
    let endStream = method === "GET" || method === "HEAD" || method === "DELETE";
    if (options !== undefined && options !== null && options.endStream !== undefined) {
      endStream = options.endStream === true;
    }
    return new ClientHttp2Stream(this, method, path, rec, endStream);
  }

  close(cb?: () => void): void {
    if (typeof cb === "function") {
      this.once("close", cb);
    }
    if (this.closed) return;
    this.closed = true;
    this.destroyed = true;
    const sid = this._id;
    this._id = -1;
    if (sid > 0) {
      _net.h2Close(sid);
    }
    this.emit("close");
  }

  destroy(): void {
    this.close();
  }
}

export function createServer(options?: any, onStreamListener?: any): Http2Server {
  return new Http2Server("h2c", options, onStreamListener);
}

export function createSecureServer(options: any, onStreamListener?: any): Http2Server {
  return new Http2Server("h2", options, onStreamListener);
}

export function connect(authority: string, optionsOrListener?: any, maybeListener?: any): ClientHttp2Session {
  let opts: any = undefined;
  let listener: any = undefined;
  if (typeof optionsOrListener === "function") {
    listener = optionsOrListener;
  } else {
    opts = optionsOrListener;
    listener = maybeListener;
  }
  return new ClientHttp2Session(authority, opts, listener);
}

class Http2Module {
  constants: Http2Constants = constants;
  Http2Server = Http2Server;
  ServerHttp2Stream = ServerHttp2Stream;
  ClientHttp2Session = ClientHttp2Session;
  ClientHttp2Stream = ClientHttp2Stream;

  createServer(options?: any, listener?: any): Http2Server {
    return createServer(options, listener);
  }
  createSecureServer(options: any, listener?: any): Http2Server {
    return createSecureServer(options, listener);
  }
  connect(authority: string, opts?: any, listener?: any): ClientHttp2Session {
    return connect(authority, opts, listener);
  }
}

export default new Http2Module();
