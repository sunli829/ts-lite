/**
 * Compression, decompression, and CRC-32 checksum utilities (`tsl:zlib`).
 *
 * Provides synchronous, callback-based asynchronous, and streaming (`Transform`)
 * APIs for Gzip, Deflate, raw Deflate, auto-detect Unzip, and Brotli, along with
 * IEEE 802.3 CRC-32 calculation.
 *
 * @module
 * @example
 * ```ts
 * import * as zlib from "tsl:zlib";
 *
 * const compressed = zlib.gzipSync("hello world");
 * const original = zlib.gunzipSync(compressed).toString("utf8");
 * ```
 */

import * as _zlib from "host:tsl_std_zlib";
import { Buffer } from "tsl:buffer";
import { Transform } from "tsl:stream";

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

/** Options for zlib/gzip/deflate compression functions. */
export interface ZlibOptions {
  /** Compression level from `0` (none) to `9` (best), or `-1` for default. */
  level?: number;
}

/** Options for Brotli compression functions. */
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
 * Synchronously compresses `data` using Gzip.
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional compression level settings.
 * @returns Gzip-compressed `Buffer`.
 * @example
 * ```ts
 * const gz = gzipSync("hello world", { level: 6 });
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
 * @throws {Error} If `data` is not valid Gzip data.
 */
export function gunzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.gunzipSync(data._bytes));
}

/**
 * Synchronously compresses `data` using Deflate with a zlib header/trailer.
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional compression level settings.
 * @returns Deflate-compressed `Buffer`.
 */
export function deflateSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.deflateSync(toBytes(data), resolveLevel(options)));
}

/**
 * Synchronously decompresses a zlib-wrapped Deflate `Buffer`.
 *
 * @param data - Deflate-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` is not valid Deflate data.
 */
export function inflateSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateSync(data._bytes));
}

/**
 * Synchronously compresses `data` using raw Deflate (without zlib header/trailer).
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional compression level settings.
 * @returns Raw Deflate-compressed `Buffer`.
 */
export function deflateRawSync(data: string | Buffer, options?: ZlibOptions): Buffer {
  return new Buffer(_zlib.deflateRawSync(toBytes(data), resolveLevel(options)));
}

/**
 * Synchronously decompresses a raw Deflate `Buffer`.
 *
 * @param data - Raw Deflate-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` is not valid raw Deflate data.
 */
export function inflateRawSync(data: Buffer): Buffer {
  return new Buffer(_zlib.inflateRawSync(data._bytes));
}

/**
 * Synchronously decompresses either a Gzip or zlib Deflate `Buffer` by auto-detecting the header.
 *
 * @param data - Gzip- or Deflate-encoded `Buffer`.
 * @returns Decompressed `Buffer`.
 * @throws {Error} If `data` cannot be decompressed.
 */
export function unzipSync(data: Buffer): Buffer {
  return new Buffer(_zlib.unzipSync(data._bytes));
}

/**
 * Synchronously compresses `data` using Brotli.
 *
 * @param data - Input string (UTF-8) or `Buffer` to compress.
 * @param options - Optional Brotli quality and window size settings.
 * @returns Brotli-compressed `Buffer`.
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
 * @throws {Error} If `data` is not valid Brotli data.
 */
export function brotliDecompressSync(data: Buffer): Buffer {
  return new Buffer(_zlib.brotliDecompressSync(data._bytes));
}

/**
 * Computes an unsigned 32-bit CRC-32 checksum for `data`.
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param value - Optional initial CRC-32 value for incremental hashing (defaults to `0`).
 * @returns Unsigned 32-bit CRC-32 checksum.
 * @example
 * ```ts
 * let crc = crc32("hello ");
 * crc = crc32("world", crc);
 * ```
 */
export function crc32(data: string | Buffer, value?: number): number {
  const init = value !== undefined ? value : 0;
  return _zlib.crc32(toBytes(data), init);
}

/**
 * Asynchronously compresses `data` using Gzip and invokes `callback` with the result.
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param callback - Error-first callback receiving the compressed `Buffer`.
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
 * @param data - Gzip-encoded `Buffer`.
 * @param callback - Error-first callback receiving the decompressed `Buffer`.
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
 * Asynchronously compresses `data` using Deflate and invokes `callback` with the result.
 *
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param callback - Error-first callback receiving the compressed `Buffer`.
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
 * Asynchronously decompresses a Deflate `Buffer` and invokes `callback` with the result.
 *
 * @param data - Deflate-encoded `Buffer`.
 * @param callback - Error-first callback receiving the decompressed `Buffer`.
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
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param callback - Error-first callback receiving the compressed `Buffer`.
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
 * @param callback - Error-first callback receiving the decompressed `Buffer`.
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

/**
 * Creates a `Transform` stream that compresses written data with Gzip.
 *
 * @param options - Optional compression level settings.
 * @returns A Gzip {@link ZlibTransform} stream.
 */
export function createGzip(options?: ZlibOptions): ZlibTransform {
  return new ZlibTransform((b: Buffer) => gzipSync(b, options));
}

/**
 * Creates a `Transform` stream that decompresses Gzip data.
 *
 * @returns A Gunzip {@link ZlibTransform} stream.
 */
export function createGunzip(): ZlibTransform {
  return new ZlibTransform((b: Buffer) => gunzipSync(b));
}

/**
 * Creates a `Transform` stream that compresses written data with zlib Deflate.
 *
 * @param options - Optional compression level settings.
 * @returns A Deflate {@link ZlibTransform} stream.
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
 * @param options - Optional Brotli quality and window size settings.
 * @returns A Brotli compression {@link ZlibTransform} stream.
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

/** Default export exposing all `tsl:zlib` functions and constants on a single object. */
export default new ZlibModule();
