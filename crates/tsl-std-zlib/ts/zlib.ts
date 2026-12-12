import * as _zlib from "host:tsl_std_zlib";
import { Buffer } from "node:buffer";
import { Transform } from "node:stream";

export interface ZlibConstants {
  Z_NO_FLUSH: number;
  Z_PARTIAL_FLUSH: number;
  Z_SYNC_FLUSH: number;
  Z_FULL_FLUSH: number;
  Z_FINISH: number;
  Z_NO_COMPRESSION: number;
  Z_BEST_SPEED: number;
  Z_BEST_COMPRESSION: number;
  Z_DEFAULT_COMPRESSION: number;
  BROTLI_OPERATION_PROCESS: number;
  BROTLI_OPERATION_FLUSH: number;
  BROTLI_OPERATION_FINISH: number;
  BROTLI_PARAM_QUALITY: number;
  BROTLI_PARAM_LGWIN: number;
  BROTLI_DEFAULT_QUALITY: number;
  BROTLI_DEFAULT_WINDOW: number;
}

export const constants: ZlibConstants = {
  Z_NO_FLUSH: 0,
  Z_PARTIAL_FLUSH: 1,
  Z_SYNC_FLUSH: 2,
  Z_FULL_FLUSH: 3,
  Z_FINISH: 4,
  Z_NO_COMPRESSION: 0,
  Z_BEST_SPEED: 1,
  Z_BEST_COMPRESSION: 9,
  Z_DEFAULT_COMPRESSION: -1,
  BROTLI_OPERATION_PROCESS: 0,
  BROTLI_OPERATION_FLUSH: 1,
  BROTLI_OPERATION_FINISH: 2,
  BROTLI_PARAM_QUALITY: 1,
  BROTLI_PARAM_LGWIN: 2,
  BROTLI_DEFAULT_QUALITY: 11,
  BROTLI_DEFAULT_WINDOW: 22,
};

export interface ZlibOptions {
  level?: number;
}

export interface BrotliOptions {
  quality?: number;
  lgwin?: number;
}

export type ZlibCallback = (err: Error | null, result: Buffer) => void;

function toBytes(data: string | Buffer): u8[] {
  if (data instanceof Buffer) {
    return data._bytes;
  }
  return Buffer.from(data, "utf8")._bytes;
}

function resolveLevel(options?: ZlibOptions): i32 {
  if (options !== undefined && options.level !== undefined) {
    return i32(Math.trunc(options.level));
  }
  return i32(-1);
}

function resolveBrotliQuality(options?: BrotliOptions): i32 {
  if (options !== undefined && options.quality !== undefined) {
    return i32(Math.trunc(options.quality));
  }
  return i32(-1);
}

function resolveBrotliLgwin(options?: BrotliOptions): i32 {
  if (options !== undefined && options.lgwin !== undefined) {
    return i32(Math.trunc(options.lgwin));
  }
  return i32(22);
}

export function gzipSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.gzipSync(toBytes(data), resolveLevel(options)));
}

export function gunzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.gunzipSync(data._bytes));
}

export function deflateSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.deflateSync(toBytes(data), resolveLevel(options)));
}

export function inflateSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateSync(data._bytes));
}

export function deflateRawSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.deflateRawSync(toBytes(data), resolveLevel(options)));
}

export function inflateRawSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateRawSync(data._bytes));
}

export function unzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.unzipSync(data._bytes));
}

export function brotliCompressSync(data: string | Buffer, options?: BrotliOptions): Buffer {
  return new Buffer(
    _zlib.brotliCompressSync(
      toBytes(data),
      resolveBrotliQuality(options),
      resolveBrotliLgwin(options)
    )
  );
}

export function brotliDecompressSync(data: Buffer): Buffer {
  return new Buffer(_zlib.brotliDecompressSync(data._bytes));
}

export function crc32(data: string | Buffer, value?: number): number {
  const init = value !== undefined ? value : 0;
  return _zlib.crc32(toBytes(data), init);
}

export function gzip(data: string | Buffer, callback: ZlibCallback): void {
  _zlib
    .gzipAsync(toBytes(data), i32(-1))
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function gunzip(data: Buffer, callback: ZlibCallback): void {
  _zlib
    .gunzipAsync(data._bytes)
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function deflate(data: string | Buffer, callback: ZlibCallback): void {
  _zlib
    .deflateAsync(toBytes(data), i32(-1))
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function inflate(data: Buffer, callback: ZlibCallback): void {
  _zlib
    .inflateAsync(data._bytes)
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function deflateRaw(data: string | Buffer, callback: ZlibCallback): void {
  _zlib
    .deflateRawAsync(toBytes(data), i32(-1))
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function inflateRaw(data: Buffer, callback: ZlibCallback): void {
  _zlib
    .inflateRawAsync(data._bytes)
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function unzip(data: Buffer, callback: ZlibCallback): void {
  _zlib
    .unzipAsync(data._bytes)
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function brotliCompress(data: string | Buffer, callback: ZlibCallback): void {
  _zlib
    .brotliCompressAsync(toBytes(data), i32(-1), i32(22))
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export function brotliDecompress(data: Buffer, callback: ZlibCallback): void {
  _zlib
    .brotliDecompressAsync(data._bytes)
    .then((bytes: u8[]) => {
      callback(null, new Buffer(bytes));
    })
    .catch((e: Error) => {
      callback(e, Buffer.alloc(0));
    });
}

export class ZlibTransform extends Transform {
  _chunks: Buffer[] = [];
  _op: (input: Buffer) => Buffer;

  constructor(op: (input: Buffer) => Buffer) {
    super();
    this._op = op;
  }

  _transform(
    chunk: any,
    encoding: string,
    callback: (err?: Error | null, data?: any) => void
  ): void {
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(String(chunk), encoding !== "" ? encoding : "utf8");
    this._chunks.push(buf);
    callback(null);
  }

  _flush(callback: (err?: Error | null, data?: any) => void): void {
    try {
      const combined = Buffer.concat(this._chunks);
      const out = this._op(combined);
      if (out.length > 0) {
        this.push(out);
      }
      callback(null);
    } catch (e) {
      callback(e);
    }
  }
}

export function createGzip(options?: ZlibOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => gzipSync(b, options));
}

export function createGunzip(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => gunzipSync(b));
}

export function createDeflate(options?: ZlibOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => deflateSync(b, options));
}

export function createInflate(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => inflateSync(b));
}

export function createDeflateRaw(options?: ZlibOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => deflateRawSync(b, options));
}

export function createInflateRaw(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => inflateRawSync(b));
}

export function createUnzip(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => unzipSync(b));
}

export function createBrotliCompress(options?: BrotliOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => brotliCompressSync(b, options));
}

export function createBrotliDecompress(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => brotliDecompressSync(b));
}

class ZlibModule {
  constants: ZlibConstants = constants;
  gzipSync(data: string | Buffer, options?: ZlibOptions): Buffer {
    return gzipSync(data, options);
  }
  gunzipSync(data: Buffer): Buffer {
    return gunzipSync(data);
  }
  deflateSync(data: string | Buffer, options?: ZlibOptions): Buffer {
    return deflateSync(data, options);
  }
  inflateSync(data: Buffer): Buffer {
    return inflateSync(data);
  }
  deflateRawSync(data: string | Buffer, options?: ZlibOptions): Buffer {
    return deflateRawSync(data, options);
  }
  inflateRawSync(data: Buffer): Buffer {
    return inflateRawSync(data);
  }
  unzipSync(data: Buffer): Buffer {
    return unzipSync(data);
  }
  brotliCompressSync(data: string | Buffer, options?: BrotliOptions): Buffer {
    return brotliCompressSync(data, options);
  }
  brotliDecompressSync(data: Buffer): Buffer {
    return brotliDecompressSync(data);
  }
  crc32(data: string | Buffer, value?: number): number {
    return crc32(data, value);
  }
  gzip(data: string | Buffer, cb: ZlibCallback): void {
    gzip(data, cb);
  }
  gunzip(data: Buffer, cb: ZlibCallback): void {
    gunzip(data, cb);
  }
  deflate(data: string | Buffer, cb: ZlibCallback): void {
    deflate(data, cb);
  }
  inflate(data: Buffer, cb: ZlibCallback): void {
    inflate(data, cb);
  }
  deflateRaw(data: string | Buffer, cb: ZlibCallback): void {
    deflateRaw(data, cb);
  }
  inflateRaw(data: Buffer, cb: ZlibCallback): void {
    inflateRaw(data, cb);
  }
  unzip(data: Buffer, cb: ZlibCallback): void {
    unzip(data, cb);
  }
  brotliCompress(data: string | Buffer, cb: ZlibCallback): void {
    brotliCompress(data, cb);
  }
  brotliDecompress(data: Buffer, cb: ZlibCallback): void {
    brotliDecompress(data, cb);
  }
  createGzip(options?: ZlibOptions): ZlibTransform {
    return createGzip(options);
  }
  createGunzip(): ZlibTransform {
    return createGunzip();
  }
  createDeflate(options?: ZlibOptions): ZlibTransform {
    return createDeflate(options);
  }
  createInflate(): ZlibTransform {
    return createInflate();
  }
  createDeflateRaw(options?: ZlibOptions): ZlibTransform {
    return createDeflateRaw(options);
  }
  createInflateRaw(): ZlibTransform {
    return createInflateRaw();
  }
  createUnzip(): ZlibTransform {
    return createUnzip();
  }
  createBrotliCompress(options?: BrotliOptions): ZlibTransform {
    return createBrotliCompress(options);
  }
  createBrotliDecompress(): ZlibTransform {
    return createBrotliDecompress();
  }
}

export default new ZlibModule();
