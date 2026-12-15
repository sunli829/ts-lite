/**
 * Compression, decompression, and CRC-32 checksum utilities (`zlib`).
 *
 * Provides synchronous, callback-based asynchronous, and streaming (`Transform`)
 * APIs for Gzip, Deflate, raw Deflate, auto-detect Unzip, and Brotli, along with
 * IEEE 802.3 CRC-32 calculation.
 *
 * @module
 * @example
 * ```ts
 * import * as zlib from "zlib";
 *
 * const compressed = zlib.gzipSync("hello world");
 * const original = zlib.gunzipSync(compressed).toString("utf8");
 * ```
 */

import * as _zlib from "native:zlib";
import { Buffer } from "buffer";
import { Transform } from "stream";

/** Flush mode, compression level, and Brotli parameter constants exposed on {@link constants}. */
export interface ZlibConstants {
  /** Allow deflate to decide how much data to accumulate before producing output (`0`). */
  Z_NO_FLUSH: number;
  /** Flush all pending output without aligning to a byte boundary (`1`). */
  Z_PARTIAL_FLUSH: number;
  /** Flush all pending output aligned to a byte boundary (`2`). */
  Z_SYNC_FLUSH: number;
  /** Flush all output and reset the compression state (`3`). */
  Z_FULL_FLUSH: number;
  /** Finish the compression stream (`4`). */
  Z_FINISH: number;
  /** Compression level `0`: store without compression. */
  Z_NO_COMPRESSION: number;
  /** Compression level `1`: fastest compression. */
  Z_BEST_SPEED: number;
  /** Compression level `9`: maximum compression ratio. */
  Z_BEST_COMPRESSION: number;
  /** Default zlib compression level (`-1`). */
  Z_DEFAULT_COMPRESSION: number;
  /** Brotli operation: process input (`0`). */
  BROTLI_OPERATION_PROCESS: number;
  /** Brotli operation: flush pending output (`1`). */
  BROTLI_OPERATION_FLUSH: number;
  /** Brotli operation: finalize the stream (`2`). */
  BROTLI_OPERATION_FINISH: number;
  /** Brotli parameter key for compression quality (`1`). */
  BROTLI_PARAM_QUALITY: number;
  /** Brotli parameter key for sliding window size (`2`). */
  BROTLI_PARAM_LGWIN: number;
  /** Default Brotli compression quality (`11`). */
  BROTLI_DEFAULT_QUALITY: number;
  /** Default Brotli sliding window size (`22`). */
  BROTLI_DEFAULT_WINDOW: number;
}

/** Compression level, flush mode, and Brotli tuning constants. */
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

/**
 * Configuration options for zlib/gzip/deflate compression functions and streams.
 *
 * Pass `{ level: constants.Z_BEST_SPEED }` (`1`) for minimal CPU usage,
 * `{ level: constants.Z_BEST_COMPRESSION }` (`9`) for smallest output size, or omit
 * `level` (default `-1`) for the library's balanced default.
 *
 * @example
 * ```ts
 * import { gzipSync, constants } from "zlib";
 *
 * const fast = gzipSync("payload", { level: constants.Z_BEST_SPEED });
 * const small = gzipSync("payload", { level: constants.Z_BEST_COMPRESSION });
 * ```
 */
export interface ZlibOptions {
  /** Compression level from `0` (none) to `9` (best), or `-1` for default. */
  level?: number;
}

/**
 * Configuration options for Brotli compression functions and streams.
 *
 * Quality ranges from `0` (fastest) to `11` (maximum compression, slower). Lower values
 * such as `4`–`6` are well suited for dynamic HTTP responses, while `11` is ideal for
 * pre-compressed static assets.
 *
 * @example
 * ```ts
 * import { brotliCompressSync } from "zlib";
 *
 * const br = brotliCompressSync("hello world", { quality: 6, lgwin: 22 });
 * ```
 */
export interface BrotliOptions {
  /** Compression quality from `0` (fastest) to `11` (best). */
  quality?: number;
  /** Base-2 logarithm of the LZ77 sliding window size (defaults to `22`). */
  lgwin?: number;
}

/**
 * Node-style error-first callback invoked when an asynchronous zlib operation completes.
 *
 * @param err - Error if compression/decompression failed, or `null` on success.
 * @param result - Resulting `Buffer` (empty `Buffer` when `err` is non-null).
 */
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

/**
 * Synchronously compresses `data` using Gzip (RFC 1952).
 *
 * Strings are encoded as UTF-8 before compression. Defaults to `Z_DEFAULT_COMPRESSION`
 * (`-1`) when `options.level` is omitted.
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional compression level settings (`0`–`9` or `-1`).
 * @returns Gzip-compressed `Buffer`.
 * @example
 * ```ts
 * import { gzipSync, gunzipSync } from "zlib";
 *
 * const gz = gzipSync("hello world", { level: 6 });
 * console.log(gunzipSync(gz).toString("utf8")); // "hello world"
 * ```
 */
export function gzipSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.gzipSync(toBytes(data), resolveLevel(options)));
}

/**
 * Synchronously decompresses a Gzip-compressed `Buffer`.
 *
 * @param data - Gzip-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` is corrupted, truncated, or not valid Gzip data.
 * @example
 * ```ts
 * import { gzipSync, gunzipSync } from "zlib";
 *
 * const gz = gzipSync("hello world");
 * const text = gunzipSync(gz).toString("utf8");
 * ```
 */
export function gunzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.gunzipSync(data._bytes));
}

/**
 * Synchronously compresses `data` using Deflate with a zlib header and Adler-32 trailer (RFC 1950).
 *
 * Strings are encoded as UTF-8 before compression.
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional compression level settings (`0`–`9` or `-1` default).
 * @returns Deflate-compressed `Buffer`.
 * @example
 * ```ts
 * import { deflateSync, inflateSync } from "zlib";
 *
 * const compressed = deflateSync("hello deflate", { level: 9 });
 * const restored = inflateSync(compressed).toString("utf8");
 * ```
 */
export function deflateSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.deflateSync(toBytes(data), resolveLevel(options)));
}

/**
 * Synchronously decompresses a zlib-wrapped Deflate `Buffer` (RFC 1950).
 *
 * @param data - Deflate-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` is corrupted or not valid zlib-wrapped Deflate data.
 * @example
 * ```ts
 * import { deflateSync, inflateSync } from "zlib";
 *
 * const buf = deflateSync("payload");
 * console.log(inflateSync(buf).toString("utf8")); // "payload"
 * ```
 */
export function inflateSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateSync(data._bytes));
}

/**
 * Synchronously compresses `data` using raw Deflate (RFC 1951, without zlib or Gzip framing).
 *
 * Commonly used in ZIP archives and WebSocket per-message-deflate extensions.
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional compression level settings (`0`–`9` or `-1` default).
 * @returns Raw Deflate-compressed `Buffer`.
 * @example
 * ```ts
 * import { deflateRawSync, inflateRawSync } from "zlib";
 *
 * const raw = deflateRawSync("raw payload");
 * console.log(inflateRawSync(raw).toString("utf8")); // "raw payload"
 * ```
 */
export function deflateRawSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.deflateRawSync(toBytes(data), resolveLevel(options)));
}

/**
 * Synchronously decompresses a raw Deflate `Buffer` (RFC 1951).
 *
 * @param data - Raw Deflate-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` is not valid raw Deflate data.
 * @example
 * ```ts
 * import { deflateRawSync, inflateRawSync } from "zlib";
 *
 * const raw = deflateRawSync("hello");
 * const out = inflateRawSync(raw).toString("utf8");
 * ```
 */
export function inflateRawSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateRawSync(data._bytes));
}

/**
 * Synchronously decompresses either a Gzip or zlib Deflate `Buffer` by auto-detecting the header.
 *
 * Useful when handling HTTP responses or payloads whose framing could be either Gzip or Deflate.
 *
 * @param data - Gzip- or Deflate-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` is neither valid Gzip nor valid zlib Deflate data.
 * @example
 * ```ts
 * import { gzipSync, deflateSync, unzipSync } from "zlib";
 *
 * const a = unzipSync(gzipSync("one")).toString("utf8");
 * const b = unzipSync(deflateSync("two")).toString("utf8");
 * ```
 */
export function unzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.unzipSync(data._bytes));
}

/**
 * Synchronously compresses `data` using Brotli (RFC 7932).
 *
 * Typically achieves better compression ratios than Gzip for text assets. Strings are
 * encoded as UTF-8. Defaults to library quality and `lgwin: 22` when `options` is omitted.
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional Brotli `quality` (`0`–`11`) and `lgwin` sliding window settings.
 * @returns Brotli-compressed `Buffer`.
 * @example
 * ```ts
 * import { brotliCompressSync, brotliDecompressSync } from "zlib";
 *
 * const br = brotliCompressSync("hello brotli", { quality: 5 });
 * console.log(brotliDecompressSync(br).toString("utf8")); // "hello brotli"
 * ```
 */
export function brotliCompressSync(data: string | Buffer, options?: BrotliOptions): Buffer {
  return new Buffer(
    _zlib.brotliCompressSync(
      toBytes(data),
      resolveBrotliQuality(options),
      resolveBrotliLgwin(options)
    )
  );
}

/**
 * Synchronously decompresses a Brotli-compressed `Buffer`.
 *
 * @param data - Brotli-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` is corrupted or not valid Brotli data.
 * @example
 * ```ts
 * import { brotliCompressSync, brotliDecompressSync } from "zlib";
 *
 * const br = brotliCompressSync("data");
 * const plain = brotliDecompressSync(br).toString("utf8");
 * ```
 */
export function brotliDecompressSync(data: Buffer): Buffer {
  return new Buffer(_zlib.brotliDecompressSync(data._bytes));
}

/**
 * Computes an unsigned 32-bit IEEE 802.3 CRC-32 checksum for `data`.
 *
 * Pass the previous checksum as `value` to compute a running CRC-32 across multiple
 * chunks without concatenating them in memory.
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param value - Optional initial CRC-32 value for incremental hashing (defaults to `0`).
 * @returns Unsigned 32-bit CRC-32 checksum.
 * @example
 * ```ts
 * import { crc32 } from "zlib";
 *
 * let crc = crc32("hello ");
 * crc = crc32("world", crc);
 * console.log(crc.toString(16));
 * ```
 */
export function crc32(data: string | Buffer, value?: number): number {
  const init = value !== undefined ? value : 0;
  return _zlib.crc32(toBytes(data), init);
}

/**
 * Asynchronously compresses `data` using Gzip and invokes `callback` with the result.
 *
 * Uses the default compression level (`-1`). On error, `callback` is invoked with the
 * `Error` as its first argument and an empty `Buffer` as its second.
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param callback - Error-first callback receiving `(err, compressedBuffer)`.
 * @example
 * ```ts
 * import { gzip, gunzip } from "zlib";
 *
 * gzip("hello async", (err, compressed) => {
 *   if (err) throw err;
 *   gunzip(compressed, (err2, plain) => {
 *     if (err2) throw err2;
 *     console.log(plain.toString("utf8"));
 *   });
 * });
 * ```
 */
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

/**
 * Asynchronously decompresses a Gzip `Buffer` and invokes `callback` with the result.
 *
 * If `data` is invalid Gzip input, `callback` receives the decompression `Error`.
 *
 * @param data - Gzip-encoded `Buffer`.
 * @param callback - Error-first callback receiving `(err, decompressedBuffer)`.
 * @example
 * ```ts
 * import { gzipSync, gunzip } from "zlib";
 *
 * const gz = gzipSync("hello");
 * gunzip(gz, (err, buf) => {
 *   if (!err) console.log(buf.toString("utf8"));
 * });
 * ```
 */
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

/**
 * Asynchronously compresses `data` using zlib Deflate and invokes `callback` with the result.
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param callback - Error-first callback receiving `(err, compressedBuffer)`.
 * @example
 * ```ts
 * import { deflate, inflate } from "zlib";
 *
 * deflate("hello", (err, compressed) => {
 *   if (err) throw err;
 *   inflate(compressed, (err2, out) => {
 *     if (!err2) console.log(out.toString("utf8"));
 *   });
 * });
 * ```
 */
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

/**
 * Asynchronously decompresses a zlib Deflate `Buffer` and invokes `callback` with the result.
 *
 * @param data - Deflate-encoded `Buffer`.
 * @param callback - Error-first callback receiving `(err, decompressedBuffer)`.
 * @example
 * ```ts
 * import { deflateSync, inflate } from "zlib";
 *
 * inflate(deflateSync("hello"), (err, out) => {
 *   if (!err) console.log(out.toString("utf8"));
 * });
 * ```
 */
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

/**
 * Asynchronously compresses `data` using raw Deflate and invokes `callback` with the result.
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param callback - Error-first callback receiving the compressed `Buffer`.
 */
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

/**
 * Asynchronously decompresses a raw Deflate `Buffer` and invokes `callback` with the result.
 *
 * @param data - Raw Deflate-encoded `Buffer`.
 * @param callback - Error-first callback receiving the decompressed `Buffer`.
 */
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

/**
 * Asynchronously decompresses a Gzip or Deflate `Buffer` and invokes `callback` with the result.
 *
 * @param data - Gzip- or Deflate-encoded `Buffer`.
 * @param callback - Error-first callback receiving the decompressed `Buffer`.
 */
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

/**
 * Asynchronously compresses `data` using Brotli and invokes `callback` with the result.
 *
 * Uses the default Brotli quality and window size (`lgwin: 22`).
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param callback - Error-first callback receiving `(err, compressedBuffer)`.
 * @example
 * ```ts
 * import { brotliCompress, brotliDecompress } from "zlib";
 *
 * brotliCompress("hello brotli", (err, br) => {
 *   if (err) throw err;
 *   brotliDecompress(br, (err2, plain) => {
 *     if (!err2) console.log(plain.toString("utf8"));
 *   });
 * });
 * ```
 */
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

/**
 * Asynchronously decompresses a Brotli `Buffer` and invokes `callback` with the result.
 *
 * @param data - Brotli-encoded `Buffer`.
 * @param callback - Error-first callback receiving `(err, decompressedBuffer)`.
 * @example
 * ```ts
 * import { brotliCompressSync, brotliDecompress } from "zlib";
 *
 * brotliDecompress(brotliCompressSync("hello"), (err, out) => {
 *   if (!err) console.log(out.toString("utf8"));
 * });
 * ```
 */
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

/**
 * `Transform` stream that buffers incoming chunks and applies a zlib or Brotli
 * compression/decompression operation when flushed.
 */
export class ZlibTransform extends Transform {
  _chunks: Buffer[] = [];
  _op: (input: Buffer) => Buffer;

  /**
   * Creates a new `ZlibTransform` stream backed by the given buffer transform function.
   *
   * @param op - Synchronous compression or decompression function applied on flush.
   */
  constructor(op: (input: Buffer) => Buffer) {
    super();
    this._op = op;
  }

  _transform(
    chunk: unknown,
    encoding: string,
    callback: (err?: Error | null, data?: unknown) => void
  ): void {
    const buf =
      chunk instanceof Buffer
        ? chunk
        : Buffer.from(String(chunk), encoding !== "" ? encoding : "utf8");
    this._chunks.push(buf);
    callback(null);
  }

  _flush(callback: (err?: Error | null, data?: unknown) => void): void {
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

/**
 * Creates a `Transform` stream that compresses written data with Gzip.
 *
 * Can be piped between readable and writable streams (e.g. file streams).
 *
 * @param options - Optional compression level settings (`0`–`9` or `-1` default).
 * @returns A Gzip {@link ZlibTransform} stream.
 * @example
 * ```ts
 * import { createGzip } from "zlib";
 * import { Buffer } from "buffer";
 *
 * const gzip = createGzip({ level: 6 });
 * const chunks: Buffer[] = [];
 * gzip.on("data", (chunk: Buffer) => chunks.push(chunk));
 * gzip.on("end", () => console.log("compressed bytes:", Buffer.concat(chunks).length));
 * gzip.write("hello ");
 * gzip.end("streamed world");
 * ```
 */
export function createGzip(options?: ZlibOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => gzipSync(b, options));
}

/**
 * Creates a `Transform` stream that decompresses Gzip data.
 *
 * Emits an `"error"` event if the piped input is not valid Gzip data.
 *
 * @returns A Gunzip {@link ZlibTransform} stream.
 * @example
 * ```ts
 * import { createGzip, createGunzip } from "zlib";
 *
 * const gzip = createGzip();
 * const gunzip = createGunzip();
 * gzip.pipe(gunzip);
 * gunzip.on("data", (chunk) => console.log(chunk.toString("utf8")));
 * gzip.end("round-trip payload");
 * ```
 */
export function createGunzip(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => gunzipSync(b));
}

/**
 * Creates a `Transform` stream that compresses written data with zlib Deflate.
 *
 * @param options - Optional compression level settings (`0`–`9` or `-1` default).
 * @returns A Deflate {@link ZlibTransform} stream.
 * @example
 * ```ts
 * import { createDeflate, createInflate } from "zlib";
 *
 * const deflate = createDeflate({ level: 6 });
 * const inflate = createInflate();
 * deflate.pipe(inflate);
 * inflate.on("data", (chunk) => console.log(chunk.toString("utf8")));
 * deflate.end("deflated text");
 * ```
 */
export function createDeflate(options?: ZlibOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => deflateSync(b, options));
}

/**
 * Creates a `Transform` stream that decompresses zlib Deflate data.
 *
 * @returns An Inflate {@link ZlibTransform} stream.
 */
export function createInflate(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => inflateSync(b));
}

/**
 * Creates a `Transform` stream that compresses written data with raw Deflate.
 *
 * @param options - Optional compression level settings.
 * @returns A raw Deflate {@link ZlibTransform} stream.
 */
export function createDeflateRaw(options?: ZlibOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => deflateRawSync(b, options));
}

/**
 * Creates a `Transform` stream that decompresses raw Deflate data.
 *
 * @returns A raw Inflate {@link ZlibTransform} stream.
 */
export function createInflateRaw(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => inflateRawSync(b));
}

/**
 * Creates a `Transform` stream that auto-detects and decompresses Gzip or Deflate data.
 *
 * @returns An Unzip {@link ZlibTransform} stream.
 */
export function createUnzip(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => unzipSync(b));
}

/**
 * Creates a `Transform` stream that compresses written data with Brotli.
 *
 * @param options - Optional Brotli `quality` (`0`–`11`) and `lgwin` window size settings.
 * @returns A Brotli compression {@link ZlibTransform} stream.
 * @example
 * ```ts
 * import { createBrotliCompress, createBrotliDecompress } from "zlib";
 *
 * const compress = createBrotliCompress({ quality: 4 });
 * const decompress = createBrotliDecompress();
 * compress.pipe(decompress);
 * decompress.on("data", (chunk) => console.log(chunk.toString("utf8")));
 * compress.end("brotli streamed payload");
 * ```
 */
export function createBrotliCompress(options?: BrotliOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => brotliCompressSync(b, options));
}

/**
 * Creates a `Transform` stream that decompresses Brotli data.
 *
 * @returns A Brotli decompression {@link ZlibTransform} stream.
 */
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

/** Default export exposing all `zlib` functions and constants on a single object. */
export default new ZlibModule();
