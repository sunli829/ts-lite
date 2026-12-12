import * as _net from "host:tsl_std_net";
import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";
import { AddressInfo } from "node:net";
import {
  OutgoingHttpHeaders,
  _headersArrayToRecord,
  _pemToString,
  _recordToHeadersJson,
  _unpackMetaAndBody,
} from "node:http";

export interface Http2ServerOptions {
  cert?: string | Buffer;
  key?: string | Buffer;
}

export interface Http2ConnectOptions {
  ca?: string | Buffer;
  rejectUnauthorized?: boolean;
}

export interface Http2StreamOptions {
  endStream?: boolean;
}

export type Http2StreamListener = (stream: ServerHttp2Stream, headers: any) => void;
export type Http2ConnectListener = (session: ClientHttp2Session) => void;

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
        if (enc !== null) {
          this.emit("data", this._body.toString(enc));
        } else {
          this.emit("data", this._body);
        }
      }
      this.emit("end");
    });
  }

  respond(headers?: OutgoingHttpHeaders, options?: Http2StreamOptions): void {
    if (this.headersSent) return;
    this.headersSent = true;
    let status = 200;
    const rec: Record<string, string> = {};
    if (headers !== undefined) {
      const ks = Object.keys(headers);
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i].toLowerCase();
        const v = headers[ks[i]];
        if (k === ":status" && v !== undefined) {
          status = Math.trunc(Number(v));
        } else if (!k.startsWith(":") && v !== undefined) {
          rec[k] = String(v);
        }
      }
    }
    _net.httpRespondHead(this._reqId, i32(status), _recordToHeadersJson(rec));
    if (options !== undefined && options.endStream === true) {
      this.end();
    }
  }

  write(chunk: string | Buffer, encoding?: string): boolean {
    if (this.closed) return false;
    if (!this.headersSent) {
      this.respond({ ":status": 200 });
    }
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
  ): ServerHttp2Stream {
    if (this.closed) return this;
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
    if (!this.headersSent) {
      this.respond({ ":status": 200 });
    }
    this.closed = true;
    let finalBytes: u8[] = [];
    if (payload !== undefined) {
      finalBytes =
        payload instanceof Buffer
          ? payload._bytes
          : Buffer.from(payload, enc)._bytes;
    }
    _net.httpRespondEnd(this._reqId, finalBytes);
    this.emit("finish");
    this.emit("close");
    if (done !== undefined) done();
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

  constructor(
    mode: string,
    options?: Http2ServerOptions | Http2StreamListener,
    onStreamListener?: Http2StreamListener
  ) {
    super();
    this._mode = mode;
    this._cert = "";
    this._key = "";
    if (typeof options === "function") {
      this.on("stream", options);
    } else if (options !== undefined) {
      if (options.cert !== undefined) {
        this._cert = _pemToString(options.cert);
      }
      if (options.key !== undefined) {
        this._key = _pemToString(options.key);
      }
      if (onStreamListener !== undefined) {
        this.on("stream", onStreamListener);
      }
    }
  }

  listen(
    port?: number,
    hostOrCb?: string | (() => void),
    maybeCb?: () => void
  ): Http2Server {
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

  write(chunk: string | Buffer, encoding?: string): boolean {
    if (this._ended) return false;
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
  ): ClientHttp2Stream {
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
    this._dispatch(body, done);
    return this;
  }

  async _dispatch(body: Buffer, cb?: () => void): Promise<void> {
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
        if (enc !== null) {
          this.emit("data", unpacked.body.toString(enc));
        } else {
          this.emit("data", unpacked.body);
        }
      }
      this.closed = true;
      this.emit("end");
      this.emit("close");
      if (cb !== undefined) cb();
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

  constructor(
    authority: string,
    options?: Http2ConnectOptions,
    listener?: Http2ConnectListener
  ) {
    super();
    this._url = authority;
    this._ca = "";
    this._rejectUnauthorized = true;
    if (options !== undefined) {
      if (options.ca !== undefined) {
        this._ca = _pemToString(options.ca);
      }
      if (options.rejectUnauthorized === false) {
        this._rejectUnauthorized = false;
      }
    }
    if (listener !== undefined) {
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

  request(
    headers?: OutgoingHttpHeaders,
    options?: Http2StreamOptions
  ): ClientHttp2Stream {
    let method = "GET";
    let path = "/";
    const rec: Record<string, string> = {};
    if (headers !== undefined) {
      const ks = Object.keys(headers);
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i].toLowerCase();
        const v = headers[ks[i]];
        if (k === ":method" && v !== undefined) {
          method = String(v).toUpperCase();
        } else if (k === ":path" && v !== undefined) {
          path = String(v);
        } else if (!k.startsWith(":") && v !== undefined) {
          rec[k] = String(v);
        }
      }
    }
    let endStream = method === "GET" || method === "HEAD" || method === "DELETE";
    if (options !== undefined && options.endStream !== undefined) {
      endStream = options.endStream === true;
    }
    return new ClientHttp2Stream(this, method, path, rec, endStream);
  }

  close(cb?: () => void): void {
    if (cb !== undefined) {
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

export function createServer(
  options?: Http2ServerOptions | Http2StreamListener,
  onStreamListener?: Http2StreamListener
): Http2Server {
  return new Http2Server("h2c", options, onStreamListener);
}

export function createSecureServer(
  options: Http2ServerOptions,
  onStreamListener?: Http2StreamListener
): Http2Server {
  return new Http2Server("h2", options, onStreamListener);
}

export function connect(
  authority: string,
  optionsOrListener?: Http2ConnectOptions | Http2ConnectListener,
  maybeListener?: Http2ConnectListener
): ClientHttp2Session {
  let opts: Http2ConnectOptions | undefined = undefined;
  let listener: Http2ConnectListener | undefined = undefined;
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

  createServer(
    options?: Http2ServerOptions | Http2StreamListener,
    listener?: Http2StreamListener
  ): Http2Server {
    return createServer(options, listener);
  }
  createSecureServer(
    options: Http2ServerOptions,
    listener?: Http2StreamListener
  ): Http2Server {
    return createSecureServer(options, listener);
  }
  connect(
    authority: string,
    opts?: Http2ConnectOptions | Http2ConnectListener,
    listener?: Http2ConnectListener
  ): ClientHttp2Session {
    return connect(authority, opts, listener);
  }
}

export default new Http2Module();
