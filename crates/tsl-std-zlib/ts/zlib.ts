import * as _zlib from "host:tsl_std_zlib";
import { Buffer } from "node:buffer";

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
};

function toBytes(data: string | Buffer): u8[] {
  if (data instanceof Buffer) {
    return data._bytes;
  }
  return Buffer.from(data, "utf8")._bytes;
}

export function gzipSync(data: string | Buffer): Buffer {
  return new Buffer(_zlib.gzipSync(toBytes(data)));
}

export function gunzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.gunzipSync(data._bytes));
}

export function deflateSync(data: string | Buffer): Buffer {
  return new Buffer(_zlib.deflateSync(toBytes(data)));
}

export function inflateSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateSync(data._bytes));
}

export function deflateRawSync(data: string | Buffer): Buffer {
  return new Buffer(_zlib.deflateRawSync(toBytes(data)));
}

export function inflateRawSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateRawSync(data._bytes));
}

export function unzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.unzipSync(data._bytes));
}

export function crc32(data: string | Buffer, value?: number): number {
  const init = value !== undefined ? value : 0;
  return _zlib.crc32(toBytes(data), init);
}

export function gzip(
  data: string | Buffer,
  callback: (err: Error | null, result: Buffer) => void
): void {
  _zlib
    .gzipAsync(toBytes(data))
    .then((bytes: u8[]) => callback(null, new Buffer(bytes)))
    .catch((e: Error) => callback(e, Buffer.alloc(0)));
}

export function gunzip(
  data: Buffer,
  callback: (err: Error | null, result: Buffer) => void
): void {
  _zlib
    .gunzipAsync(data._bytes)
    .then((bytes: u8[]) => callback(null, new Buffer(bytes)))
    .catch((e: Error) => callback(e, Buffer.alloc(0)));
}

export function deflate(
  data: string | Buffer,
  callback: (err: Error | null, result: Buffer) => void
): void {
  _zlib
    .deflateAsync(toBytes(data))
    .then((bytes: u8[]) => callback(null, new Buffer(bytes)))
    .catch((e: Error) => callback(e, Buffer.alloc(0)));
}

export function inflate(
  data: Buffer,
  callback: (err: Error | null, result: Buffer) => void
): void {
  _zlib
    .inflateAsync(data._bytes)
    .then((bytes: u8[]) => callback(null, new Buffer(bytes)))
    .catch((e: Error) => callback(e, Buffer.alloc(0)));
}

export function deflateRaw(
  data: string | Buffer,
  callback: (err: Error | null, result: Buffer) => void
): void {
  _zlib
    .deflateRawAsync(toBytes(data))
    .then((bytes: u8[]) => callback(null, new Buffer(bytes)))
    .catch((e: Error) => callback(e, Buffer.alloc(0)));
}

export function inflateRaw(
  data: Buffer,
  callback: (err: Error | null, result: Buffer) => void
): void {
  _zlib
    .inflateRawAsync(data._bytes)
    .then((bytes: u8[]) => callback(null, new Buffer(bytes)))
    .catch((e: Error) => callback(e, Buffer.alloc(0)));
}

export function unzip(
  data: Buffer,
  callback: (err: Error | null, result: Buffer) => void
): void {
  _zlib
    .unzipAsync(data._bytes)
    .then((bytes: u8[]) => callback(null, new Buffer(bytes)))
    .catch((e: Error) => callback(e, Buffer.alloc(0)));
}

class ZlibModule {
  constants: ZlibConstants = constants;
  gzipSync(data: string | Buffer): Buffer {
    return gzipSync(data);
  }
  gunzipSync(data: Buffer): Buffer {
    return gunzipSync(data);
  }
  deflateSync(data: string | Buffer): Buffer {
    return deflateSync(data);
  }
  inflateSync(data: Buffer): Buffer {
    return inflateSync(data);
  }
  deflateRawSync(data: string | Buffer): Buffer {
    return deflateRawSync(data);
  }
  inflateRawSync(data: Buffer): Buffer {
    return inflateRawSync(data);
  }
  unzipSync(data: Buffer): Buffer {
    return unzipSync(data);
  }
  crc32(data: string | Buffer, value?: number): number {
    return crc32(data, value);
  }
  gzip(data: string | Buffer, cb: (err: Error | null, result: Buffer) => void): void {
    gzip(data, cb);
  }
  gunzip(data: Buffer, cb: (err: Error | null, result: Buffer) => void): void {
    gunzip(data, cb);
  }
  deflate(data: string | Buffer, cb: (err: Error | null, result: Buffer) => void): void {
    deflate(data, cb);
  }
  inflate(data: Buffer, cb: (err: Error | null, result: Buffer) => void): void {
    inflate(data, cb);
  }
  deflateRaw(data: string | Buffer, cb: (err: Error | null, result: Buffer) => void): void {
    deflateRaw(data, cb);
  }
  inflateRaw(data: Buffer, cb: (err: Error | null, result: Buffer) => void): void {
    inflateRaw(data, cb);
  }
  unzip(data: Buffer, cb: (err: Error | null, result: Buffer) => void): void {
    unzip(data, cb);
  }
}

export default new ZlibModule();
