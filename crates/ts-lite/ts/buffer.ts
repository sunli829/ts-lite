/**
 * Binary byte buffer, Blob, and Base64 utilities.
 *
 * Provides Node.js-compatible {@link Buffer} for fixed-length binary data manipulation
 * (encoding/decoding, slicing, searching, endianness-aware integer/float/BigInt I/O),
 * the immutable {@link Blob} container, and Base64 helpers {@link atob} and {@link btoa}.
 *
 * @example
 * ```ts
 * import { Buffer } from "buffer";
 *
 * const buf = Buffer.from("hello", "utf8");
 * const hex = buf.toString("hex"); // "68656c6c6f"
 * ```
 *
 * @module
 */
import * as _core from "native:core";
import { getField, lengthOf } from "reflect";

/** Maximum allowed size in bytes of a single `Buffer` instance (`2^31 - 1`). */
export const kMaxLength: number = 2147483647;
/** Maximum number of bytes shown when formatting a `Buffer` with `util.inspect`. */
export const INSPECT_MAX_BYTES: number = 50;

/**
 * Decodes a Base64-encoded ASCII string into a binary (Latin-1) string.
 *
 * Each decoded byte becomes a character whose UTF-16 code unit is in `0x00..0xFF`.
 * For UTF-8 text or arbitrary binary payloads, prefer `Buffer.from(data, "base64")`.
 *
 * @param data - Base64-encoded ASCII string (whitespace is ignored per the Web API spec).
 * @returns The decoded binary string.
 * @throws {Error} If `data` contains invalid Base64 characters or malformed padding.
 * @example
 * ```ts
 * import { atob } from "buffer";
 *
 * atob("SGVsbG8sIHdvcmxkIQ=="); // "Hello, world!"
 * ```
 */
export function atob(data: string): string {
  return _core.atob(data);
}

/**
 * Encodes a binary (Latin-1) string into a Base64 ASCII string.
 *
 * Every character in `data` must have a code unit in `0x00..0xFF`. To encode
 * arbitrary Unicode (UTF-8) strings, use `Buffer.from(str, "utf8").toString("base64")`.
 *
 * @param data - Input string whose characters have code units in `0x00..0xFF`.
 * @returns The Base64-encoded ASCII string.
 * @throws {Error} If `data` contains a character with a code unit above `0xFF`.
 * @example
 * ```ts
 * import { btoa } from "buffer";
 *
 * btoa("Hello, world!"); // "SGVsbG8sIHdvcmxkIQ=="
 * ```
 */
export function btoa(data: string): string {
  return _core.btoa(data);
}

function clampIndex(idx: number, len: number): number {
  let n = Math.trunc(idx);
  if (n < 0) n = len + n;
  if (n < 0) n = 0;
  if (n > len) n = len;
  return n;
}

function checkRange(offset: number, size: number, len: number): void {
  const o = Math.trunc(offset);
  if (o < 0 || o + size > len) {
    throw new RangeError(
      `Attempt to access memory outside buffer bounds (offset=${o}, size=${size}, length=${len})`
    );
  }
}

/**
 * Fixed-length mutable sequence of raw bytes with Node.js-compatible encoding,
 * searching, comparison, and endianness-aware typed numeric read/write methods.
 *
 * Supported string encodings include `"utf8"` / `"utf-8"`, `"ascii"`, `"latin1"` /
 * `"binary"`, `"hex"`, `"base64"`, `"base64url"`, and `"utf16le"` / `"ucs2"`.
 *
 * @example
 * ```ts
 * import { Buffer } from "buffer";
 *
 * const buf = Buffer.alloc(4);
 * buf.writeUInt32BE(0xdeadbeef, 0);
 * buf.toString("hex"); // "deadbeef"
 * ```
 */
export class Buffer {
  _bytes: u8[];
  /** Number of bytes in the buffer. */
  length: number;
  /** Number of bytes in the buffer (equal to {@link length}). */
  byteLength: number;

  /**
   * Wraps an existing `u8[]` byte array in a `Buffer` without copying.
   *
   * @param bytes - Backing byte array.
   */
  constructor(bytes: u8[]) {
    this._bytes = bytes;
    this.length = f64(bytes.length);
    this.byteLength = f64(bytes.length);
  }

  /** Byte offset into the underlying storage (always `0`). */
  get byteOffset(): number {
    return 0;
  }

  /**
   * Returns a copy of the underlying `u8[]` bytes.
   *
   * @returns A newly allocated `u8[]` containing this buffer's bytes.
   */
  toBytes(): u8[] {
    const out: u8[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(this._bytes[i]);
    }
    return out;
  }

  /**
   * Returns the unsigned byte value at `index`, supporting negative indices
   * counted backwards from `this.length`.
   *
   * Unlike {@link get}, returns `undefined` instead of throwing when `index` is
   * out of bounds.
   *
   * @param index - Zero-based (or negative) byte index (truncated toward zero).
   * @returns Byte value in `0..255`, or `undefined` if out of bounds.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from([10, 20, 30]);
   * buf.at(0);  // 10
   * buf.at(-1); // 30
   * buf.at(5);  // undefined
   * ```
   */
  at(index: number): number | undefined {
    let idx = Math.trunc(index);
    const len = f64(this._bytes.length);
    if (idx < 0) idx = len + idx;
    if (idx < 0 || idx >= len) return undefined;
    return f64(this._bytes[i32(idx)]);
  }

  /**
   * Returns the unsigned byte value at `index`, throwing a {@link RangeError} if
   * `index` is negative or `>= this.length`.
   *
   * @param index - Zero-based byte index (truncated toward zero).
   * @returns Byte value in `0..255`.
   * @throws {RangeError} If `index` is out of bounds.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from("ABC");
   * buf.get(1); // 66 ("B")
   * ```
   */
  get(index: number): number {
    const idx = Math.trunc(index);
    checkRange(idx, 1, f64(this._bytes.length));
    return f64(this._bytes[i32(idx)]);
  }

  /**
   * Sets the byte at `index` to `value & 0xff`, throwing a {@link RangeError} if
   * `index` is negative or `>= this.length`.
   *
   * @param index - Zero-based byte index (truncated toward zero).
   * @param value - Numeric byte value (truncated and masked to the low 8 bits).
   * @throws {RangeError} If `index` is out of bounds.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(3);
   * buf.set(0, 0x41);
   * buf.toString(); // "A\0\0"
   * ```
   */
  set(index: number, value: number): void {
    const idx = Math.trunc(index);
    checkRange(idx, 1, f64(this._bytes.length));
    this._bytes[i32(idx)] = u8(Math.trunc(value) & 0xff);
  }

  /**
   * Creates a new `Buffer` containing a copy of `bytes`.
   *
   * @param bytes - Source `u8[]` byte array.
   * @returns A new `Buffer` owning a copy of the bytes.
   */
  static fromBytes(bytes: u8[]): Buffer {
    const copy: u8[] = [];
    for (let i: i32 = 0; i < bytes.length; i++) {
      copy.push(bytes[i]);
    }
    return new Buffer(copy);
  }

  /**
   * Creates a new `Buffer` from a string, another `Buffer`, or an array of byte
   * values.
   *
   * - When `value` is a `string`, it is encoded using `encoding` (default `"utf8"`).
   * - When `value` is a `Buffer`, its bytes are copied into a new independent `Buffer`.
   * - When `value` is a `number[]` or `u8[]`, each element is truncated and masked
   *   to the low 8 bits (`value & 0xff`).
   *
   * @param value - Source string, `Buffer`, `number[]`, or `u8[]`.
   * @param encoding - Character encoding used when `value` is a string (e.g.
   *   `"utf8"`, `"hex"`, `"base64"`, `"base64url"`, `"latin1"`, `"ascii"`,
   *   `"utf16le"`). Defaults to `"utf8"`.
   * @returns A newly allocated `Buffer`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * Buffer.from("hello").toString("hex");         // "68656c6c6f"
   * Buffer.from("6869", "hex").toString("utf8");  // "hi"
   * Buffer.from("aGk=", "base64").toString();     // "hi"
   * Buffer.from([0x41, 0x42, 0x43]).toString();   // "ABC"
   * ```
   */
  static from(
    value: string | Buffer | number[] | u8[],
    encoding?: string
  ): Buffer {
    if (typeof value === "string") {
      const enc = encoding !== undefined ? encoding : "utf8";
      return new Buffer(_core.strToBytes(value, enc));
    }
    if (value instanceof Buffer) {
      return Buffer.fromBytes(value._bytes);
    }
    const out: u8[] = [];
    const len = lengthOf(value);
    const n = typeof len === "number" ? len : 0;
    for (let i = 0; i < n; i++) {
      const item = getField(value, i);
      out.push(u8(Math.trunc(typeof item === "number" ? item : 0) & 0xff));
    }
    return new Buffer(out);
  }

  /**
   * Allocates a new `Buffer` of `size` bytes, zero-filled by default or
   * pre-filled with a repeating `fill` pattern.
   *
   * If `fill` is a number, every byte is set to `fill & 0xff`. If `fill` is a
   * string or `Buffer`, its encoded bytes are repeated until the buffer is full.
   *
   * @param size - Desired buffer length in bytes (truncated toward zero; must be `>= 0`).
   * @param fill - Optional fill value (byte number, string, or `Buffer`).
   * @param encoding - Encoding used when `fill` is a string. Defaults to `"utf8"`.
   * @returns A newly allocated `Buffer` of length `size`.
   * @throws {RangeError} If `size` is negative.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const zeros = Buffer.alloc(4);                // <Buffer 00 00 00 00>
   * const pattern = Buffer.alloc(6, "ab");        // "ababab"
   * const hexFill = Buffer.alloc(4, "cafe", "hex"); // <Buffer ca fe ca fe>
   * ```
   */
  static alloc(
    size: number,
    fill?: string | Buffer | number,
    encoding?: string
  ): Buffer {
    const n = Math.trunc(size);
    if (n < 0) {
      throw new RangeError(
        `The value of "size" is out of range. Received ${size}`
      );
    }
    const bytes: u8[] = [];
    for (let i = 0; i < n; i++) {
      bytes.push(u8(0));
    }
    const buf = new Buffer(bytes);
    if (fill !== undefined && n > 0) {
      buf.fill(fill, 0, n, encoding);
    }
    return buf;
  }

  /**
   * Allocates a new `Buffer` of `size` bytes.
   *
   * Provided for Node.js API compatibility. In ts-lite, newly allocated bytes
   * are always zero-initialized (identical to {@link Buffer.alloc}) so
   * uninitialized memory is never exposed.
   *
   * @param size - Desired buffer length in bytes (must be `>= 0`).
   * @returns A newly allocated `Buffer`.
   * @throws {RangeError} If `size` is negative.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.allocUnsafe(8);
   * buf.fill(0xff);
   * ```
   */
  static allocUnsafe(size: number): Buffer {
    return Buffer.alloc(size);
  }

  /**
   * Allocates a new unpooled `Buffer` of `size` bytes (zero-initialized in ts-lite).
   *
   * @param size - Desired buffer length in bytes.
   * @returns A newly allocated `Buffer`.
   * @throws {RangeError} If `size` is negative.
   */
  static allocUnsafeSlow(size: number): Buffer {
    return Buffer.alloc(size);
  }

  /**
   * Returns the encoded byte length of a string or `Buffer`.
   *
   * For multi-byte UTF-8 strings (such as accented characters or emoji), this
   * returns the true UTF-8 byte count rather than `str.length` (UTF-16 code
   * units). For a `Buffer`, returns `value.length`.
   *
   * @param value - String or `Buffer` to measure.
   * @param encoding - Character encoding when `value` is a string. Defaults to `"utf8"`.
   * @returns Encoded length in bytes.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * Buffer.byteLength("café", "utf8");       // 5 (4 code units, 5 UTF-8 bytes)
   * Buffer.byteLength("deadbeef", "hex");    // 4
   * Buffer.byteLength("aGVsbG8=", "base64"); // 5
   * ```
   */
  static byteLength(value: string | Buffer, encoding?: string): number {
    if (value instanceof Buffer) {
      return value.length;
    }
    const enc = encoding !== undefined ? encoding : "utf8";
    return f64(_core.byteLength(value, enc));
  }

  /**
   * Returns `true` if `obj` is a {@link Buffer} instance.
   *
   * @param obj - Value to check.
   * @returns `true` if `obj` is a `Buffer`; otherwise `false`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * Buffer.isBuffer(Buffer.from("hi")); // true
   * Buffer.isBuffer("hi");              // false
   * ```
   */
  static isBuffer(obj: unknown): boolean {
    return obj instanceof Buffer;
  }

  /**
   * Returns `true` if `encoding` is a supported `Buffer` character encoding name
   * (case-insensitive).
   *
   * @param encoding - Encoding name to test (e.g. `"utf8"`, `"hex"`, `"base64"`, `"latin1"`).
   * @returns `true` if supported; otherwise `false`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * Buffer.isEncoding("utf8");    // true
   * Buffer.isEncoding("base64");  // true
   * Buffer.isEncoding("unknown"); // false
   * ```
   */
  static isEncoding(encoding: string): boolean {
    return _core.isEncoding(encoding);
  }

  /**
   * Concatenates an array of `Buffer` instances into a single newly allocated
   * `Buffer`.
   *
   * When `totalLength` is omitted, the resulting length is the sum of all buffer
   * lengths in `list`. When `totalLength` is specified and smaller than the
   * combined length, the result is truncated; when larger, the trailing bytes
   * are zero-padded.
   *
   * @param list - Array of buffers to concatenate in order.
   * @param totalLength - Optional exact byte length of the resulting buffer.
   * @returns A newly allocated concatenated `Buffer`.
   * @throws {RangeError} If `totalLength` is negative.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const a = Buffer.from("Hello, ");
   * const b = Buffer.from("world!");
   * Buffer.concat([a, b]).toString();    // "Hello, world!"
   * Buffer.concat([a, b], 5).toString(); // "Hello"
   * ```
   */
  static concat(list: Buffer[], totalLength?: number): Buffer {
    let total = 0;
    if (totalLength !== undefined) {
      total = Math.trunc(totalLength);
      if (total < 0) {
        throw new RangeError("totalLength must be >= 0");
      }
    } else {
      for (let i = 0; i < list.length; i++) {
        total += list[i].length;
      }
    }
    const out: u8[] = [];
    let written = 0;
    for (let i = 0; i < list.length && written < total; i++) {
      const b = list[i]._bytes;
      for (let j: i32 = 0; j < b.length && written < total; j++) {
        out.push(b[j]);
        written++;
      }
    }
    while (written < total) {
      out.push(u8(0));
      written++;
    }
    return new Buffer(out);
  }

  /**
   * Lexicographically compares two buffers byte-by-byte using unsigned byte
   * ordering (`0..255`).
   *
   * Designed to be passed directly as the comparator callback to `Array.prototype.sort`.
   *
   * @param a - First buffer.
   * @param b - Second buffer.
   * @returns `-1` if `a < b`, `1` if `a > b`, or `0` if both buffers have identical bytes.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const list = [Buffer.from("c"), Buffer.from("a"), Buffer.from("b")];
   * list.sort(Buffer.compare);
   * // list order: "a", "b", "c"
   * ```
   */
  static compare(a: Buffer, b: Buffer): number {
    return a.compare(b);
  }

  /**
   * Decodes this buffer (or the byte subrange `[start, end)`) to a string using
   * `encoding`.
   *
   * Negative `start` and `end` values are counted from the end of the buffer
   * and clamped to `[0, this.length]`. Returns `""` if `start >= end`.
   *
   * @param encoding - Character encoding (e.g. `"utf8"`, `"hex"`, `"base64"`,
   *   `"base64url"`, `"latin1"`, `"ascii"`, `"utf16le"`). Defaults to `"utf8"`.
   * @param start - Start byte offset (inclusive, supports negative indices). Defaults to `0`.
   * @param end - End byte offset (exclusive, supports negative indices). Defaults to `this.length`.
   * @returns The decoded string.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from("Hello, world!", "utf8");
   * buf.toString("utf8", 0, 5); // "Hello"
   * buf.toString("hex", 0, 2);  // "4865"
   * buf.toString("base64");     // "SGVsbG8sIHdvcmxkIQ=="
   * ```
   */
  toString(encoding?: string, start?: number, end?: number): string {
    const enc = encoding !== undefined ? encoding : "utf8";
    const len = f64(this._bytes.length);
    const s = start !== undefined ? clampIndex(start, len) : 0;
    const e = end !== undefined ? clampIndex(end, len) : len;
    if (s >= e) return "";
    if (s === 0 && e === len) {
      return _core.bytesToStr(this._bytes, enc);
    }
    const slice: u8[] = [];
    for (let i = i32(s); i < i32(e); i++) {
      slice.push(this._bytes[i]);
    }
    return _core.bytesToStr(slice, enc);
  }

  /**
   * Returns a new `Buffer` containing a copy of the bytes in `[start, end)`.
   *
   * Negative indices count backwards from `this.length` and out-of-range
   * indices are clamped to `[0, this.length]`. If `start >= end`, returns an
   * empty `Buffer`. Note that in ts-lite the returned `Buffer` owns an
   * independent copy of the bytes rather than aliasing the parent buffer.
   *
   * @param start - Start byte offset (inclusive, supports negative indices). Defaults to `0`.
   * @param end - End byte offset (exclusive, supports negative indices). Defaults to `this.length`.
   * @returns A new `Buffer` containing the sliced bytes.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from("abcdef");
   * buf.subarray(1, 4).toString(); // "bcd"
   * buf.subarray(-2).toString();   // "ef"
   * ```
   */
  subarray(start?: number, end?: number): Buffer {
    const len = f64(this._bytes.length);
    const s = start !== undefined ? clampIndex(start, len) : 0;
    const e = end !== undefined ? clampIndex(end, len) : len;
    const out: u8[] = [];
    for (let i = i32(s); i < i32(e); i++) {
      out.push(this._bytes[i]);
    }
    return new Buffer(out);
  }

  /**
   * Alias for {@link subarray}, returning a new `Buffer` for `[start, end)`.
   *
   * @param start - Start byte offset (inclusive). Defaults to `0`.
   * @param end - End byte offset (exclusive). Defaults to `this.length`.
   * @returns A new `Buffer` containing the sliced bytes.
   */
  slice(start?: number, end?: number): Buffer {
    return this.subarray(start, end);
  }

  /**
   * Copies bytes from `[sourceStart, sourceEnd)` of this buffer into `target`
   * starting at `targetStart`.
   *
   * Overlapping regions (including copying from a buffer into itself) are
   * handled safely via an intermediate copy. Copies at most
   * `Math.min(sourceEnd - sourceStart, target.length - targetStart)` bytes and
   * returns `0` if any starting offset is past the end of its buffer or
   * `sourceStart >= sourceEnd`.
   *
   * @param target - Destination `Buffer` to write bytes into.
   * @param targetStart - Offset in `target` at which to begin writing. Defaults to `0`.
   * @param sourceStart - Offset in this buffer at which to begin copying. Defaults to `0`.
   * @param sourceEnd - Offset in this buffer at which to stop copying (exclusive). Defaults to `this.length`.
   * @returns Number of bytes actually copied.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const src = Buffer.from("hello world");
   * const dst = Buffer.alloc(5);
   * const n = src.copy(dst, 0, 6, 11);
   * // n === 5, dst.toString() === "world"
   * ```
   */
  copy(
    target: Buffer,
    targetStart?: number,
    sourceStart?: number,
    sourceEnd?: number
  ): number {
    const tStart = targetStart !== undefined ? Math.max(0, Math.trunc(targetStart)) : 0;
    const sStart = sourceStart !== undefined ? Math.max(0, Math.trunc(sourceStart)) : 0;
    const sLen = f64(this._bytes.length);
    const sEnd = sourceEnd !== undefined ? Math.min(sLen, Math.trunc(sourceEnd)) : sLen;
    const tLen = f64(target._bytes.length);
    if (tStart >= tLen || sStart >= sEnd || sStart >= sLen) return 0;
    const count = Math.min(sEnd - sStart, tLen - tStart);
    // Copy via temporary array to safely handle overlapping self-copy.
    const tmp: u8[] = [];
    for (let i = 0; i < count; i++) {
      tmp.push(this._bytes[i32(sStart + i)]);
    }
    for (let i = 0; i < count; i++) {
      target._bytes[i32(tStart + i)] = tmp[i32(i)];
    }
    return count;
  }

  /**
   * Fills the byte range `[offset, end)` of this buffer in place with a
   * repeated byte, string, or `Buffer` pattern.
   *
   * Negative `offset`/`end` values count from `this.length` and are clamped to
   * `[0, this.length]`. If `value` is an empty string or empty `Buffer`, the
   * range is filled with zero bytes (`0x00`).
   *
   * @param value - Fill byte (masked with `& 0xff`), string, or `Buffer`.
   * @param offset - Start byte offset (inclusive, supports negative indices). Defaults to `0`.
   * @param end - End byte offset (exclusive, supports negative indices). Defaults to `this.length`.
   * @param encoding - Encoding used when `value` is a string. Defaults to `"utf8"`.
   * @returns This `Buffer` instance for chaining.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(8);
   * buf.fill("ab", 0, 6);
   * buf.fill(0x21, 6, 8);
   * buf.toString(); // "ababab!!"
   * ```
   */
  fill(
    value: string | Buffer | number,
    offset?: number,
    end?: number,
    encoding?: string
  ): Buffer {
    const len = f64(this._bytes.length);
    const s = offset !== undefined ? clampIndex(offset, len) : 0;
    const e = end !== undefined ? clampIndex(end, len) : len;
    if (s >= e) return this;
    if (typeof value === "number") {
      const byte = u8(Math.trunc(value) & 0xff);
      for (let i = i32(s); i < i32(e); i++) {
        this._bytes[i] = byte;
      }
      return this;
    }
    const pat: u8[] =
      value instanceof Buffer
        ? value._bytes
        : _core.strToBytes(value, encoding !== undefined ? encoding : "utf8");
    if (pat.length === 0) {
      for (let i = i32(s); i < i32(e); i++) {
        this._bytes[i] = u8(0);
      }
      return this;
    }
    let p: i32 = 0;
    for (let i = i32(s); i < i32(e); i++) {
      this._bytes[i] = pat[p];
      p++;
      if (p >= pat.length) p = 0;
    }
    return this;
  }

  /**
   * Encodes `str` using `encoding` and writes up to `length` bytes into this
   * buffer starting at `offset`.
   *
   * Truncates the written bytes if the encoded string exceeds `length` or the
   * remaining space (`this.length - offset`).
   *
   * @param str - String to encode and write.
   * @param offset - Byte offset at which to start writing. Defaults to `0`.
   * @param length - Maximum number of bytes to write. Defaults to `this.length - offset`.
   * @param encoding - Character encoding for `str`. Defaults to `"utf8"`.
   * @returns Number of bytes actually written.
   * @throws {RangeError} If `offset` is negative or greater than `this.length`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(10);
   * const written = buf.write("hello", 2, 5, "utf8");
   * // written === 5, buf.toString("utf8", 2, 7) === "hello"
   * ```
   */
  write(
    str: string,
    offset?: number,
    length?: number,
    encoding?: string
  ): number {
    const len = f64(this._bytes.length);
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    if (off < 0 || off > len) {
      throw new RangeError("offset out of range");
    }
    const maxLen =
      length !== undefined
        ? Math.min(Math.max(0, Math.trunc(length)), len - off)
        : len - off;
    const enc = encoding !== undefined ? encoding : "utf8";
    const src = _core.strToBytes(str, enc);
    const n = Math.min(f64(src.length), maxLen);
    for (let i = 0; i < n; i++) {
      this._bytes[i32(off + i)] = src[i32(i)];
    }
    return n;
  }

  /**
   * Returns `true` if `other` has the exact same length and byte contents as
   * this buffer.
   *
   * @param other - `Buffer` to compare against.
   * @returns `true` if byte-for-byte equal; otherwise `false`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * Buffer.from("abc").equals(Buffer.from([0x61, 0x62, 0x63])); // true
   * Buffer.from("abc").equals(Buffer.from("abd"));              // false
   * ```
   */
  equals(other: Buffer): boolean {
    if (this._bytes.length !== other._bytes.length) return false;
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      if (this._bytes[i] !== other._bytes[i]) return false;
    }
    return true;
  }

  /**
   * Compares this buffer (or `[sourceStart, sourceEnd)`) lexicographically
   * against `target` (or `[targetStart, targetEnd)`).
   *
   * Bytes are compared as unsigned integers (`0..255`). If one slice is a prefix
   * of the other, the shorter slice sorts first. Negative start/end indices
   * count from the end of their respective buffers.
   *
   * @param target - `Buffer` to compare against.
   * @param targetStart - Start offset in `target`. Defaults to `0`.
   * @param targetEnd - End offset in `target` (exclusive). Defaults to `target.length`.
   * @param sourceStart - Start offset in this buffer. Defaults to `0`.
   * @param sourceEnd - End offset in this buffer (exclusive). Defaults to `this.length`.
   * @returns `-1` if this slice sorts before `target`'s slice, `1` if after, or `0` if equal.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const a = Buffer.from("123456");
   * const b = Buffer.from("003456");
   * a.compare(b);             // 1 ("123456" > "003456")
   * a.compare(b, 2, 6, 2, 6); // 0 ("3456" === "3456")
   * ```
   */
  compare(
    target: Buffer,
    targetStart?: number,
    targetEnd?: number,
    sourceStart?: number,
    sourceEnd?: number
  ): number {
    const tLen = f64(target._bytes.length);
    const sLen = f64(this._bytes.length);
    const ts = targetStart !== undefined ? clampIndex(targetStart, tLen) : 0;
    const te = targetEnd !== undefined ? clampIndex(targetEnd, tLen) : tLen;
    const ss = sourceStart !== undefined ? clampIndex(sourceStart, sLen) : 0;
    const se = sourceEnd !== undefined ? clampIndex(sourceEnd, sLen) : sLen;
    const aLen = Math.max(0, se - ss);
    const bLen = Math.max(0, te - ts);
    const minLen = Math.min(aLen, bLen);
    for (let i = 0; i < minLen; i++) {
      const av = f64(this._bytes[i32(ss + i)]);
      const bv = f64(target._bytes[i32(ts + i)]);
      if (av < bv) return -1;
      if (av > bv) return 1;
    }
    if (aLen < bLen) return -1;
    if (aLen > bLen) return 1;
    return 0;
  }

  /**
   * Finds the first byte index at or after `byteOffset` where `value` occurs in
   * this buffer.
   *
   * - If `value` is a `number`, searches for the single byte `value & 0xff`.
   * - If `value` is a `string`, encodes it with `encoding` (default `"utf8"`) before searching.
   * - If `value` is a `Buffer`, searches for its exact byte sequence.
   * - If the search pattern is empty, returns the clamped starting offset.
   *
   * @param value - Byte number, string, or `Buffer` to search for.
   * @param byteOffset - Starting index (negative values count from the end). Defaults to `0`.
   * @param encoding - Encoding used when `value` is a string. Defaults to `"utf8"`.
   * @returns Zero-based byte offset of the first match, or `-1` if not found.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from("hello world hello");
   * buf.indexOf("hello");       // 0
   * buf.indexOf("hello", 1);    // 12
   * buf.indexOf(0x77);          // 6 ('w')
   * buf.indexOf("missing");     // -1
   * ```
   */
  indexOf(
    value: string | Buffer | number,
    byteOffset?: number,
    encoding?: string
  ): number {
    const len = f64(this._bytes.length);
    let start = byteOffset !== undefined ? Math.trunc(byteOffset) : 0;
    if (start < 0) start = Math.max(0, len + start);
    if (start > len) return -1;
    let needle: u8[];
    if (typeof value === "number") {
      needle = [u8(Math.trunc(value) & 0xff)];
    } else if (value instanceof Buffer) {
      needle = value._bytes;
    } else {
      needle = _core.strToBytes(
        value,
        encoding !== undefined ? encoding : "utf8"
      );
    }
    const nLen = f64(needle.length);
    if (nLen === 0) return start <= len ? start : len;
    if (nLen > len) return -1;
    for (let i = start; i <= len - nLen; i++) {
      let ok = true;
      for (let j = 0; j < nLen; j++) {
        if (this._bytes[i32(i + j)] !== needle[i32(j)]) {
          ok = false;
          break;
        }
      }
      if (ok) return i;
    }
    return -1;
  }

  /**
   * Finds the last byte index at or before `byteOffset` where `value` occurs in
   * this buffer, scanning backwards toward index `0`.
   *
   * @param value - Byte number (masked with `& 0xff`), string, or `Buffer` to search for.
   * @param byteOffset - Starting index searching backwards (negative values count from the end). Defaults to `this.length`.
   * @param encoding - Encoding used when `value` is a string. Defaults to `"utf8"`.
   * @returns Zero-based byte offset of the last match, or `-1` if not found.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from("banana");
   * buf.lastIndexOf("na");    // 4
   * buf.lastIndexOf("na", 3); // 2
   * ```
   */
  lastIndexOf(
    value: string | Buffer | number,
    byteOffset?: number,
    encoding?: string
  ): number {
    const len = f64(this._bytes.length);
    let needle: u8[];
    if (typeof value === "number") {
      needle = [u8(Math.trunc(value) & 0xff)];
    } else if (value instanceof Buffer) {
      needle = value._bytes;
    } else {
      needle = _core.strToBytes(
        value,
        encoding !== undefined ? encoding : "utf8"
      );
    }
    const nLen = f64(needle.length);
    let start = byteOffset !== undefined ? Math.trunc(byteOffset) : len;
    if (start < 0) start = len + start;
    if (start < 0) return -1;
    if (nLen === 0) return Math.min(start, len);
    const maxI = Math.min(start, len - nLen);
    for (let i = maxI; i >= 0; i--) {
      let ok = true;
      for (let j = 0; j < nLen; j++) {
        if (this._bytes[i32(i + j)] !== needle[i32(j)]) {
          ok = false;
          break;
        }
      }
      if (ok) return i;
    }
    return -1;
  }

  /**
   * Returns `true` if `value` is found in this buffer at or after `byteOffset`.
   *
   * Equivalent to `this.indexOf(value, byteOffset, encoding) !== -1`.
   *
   * @param value - Byte number, string, or `Buffer` to search for.
   * @param byteOffset - Starting byte offset (supports negative indices). Defaults to `0`.
   * @param encoding - Encoding used when `value` is a string. Defaults to `"utf8"`.
   * @returns `true` if found; otherwise `false`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from("ts-lite buffer");
   * buf.includes("lite");    // true
   * buf.includes("lite", 5); // false
   * ```
   */
  includes(
    value: string | Buffer | number,
    byteOffset?: number,
    encoding?: string
  ): boolean {
    return this.indexOf(value, byteOffset, encoding) !== -1;
  }

  /**
   * Reads an unsigned 8-bit integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Unsigned integer in `0..255`.
   * @throws {RangeError} If `offset` is out of bounds.
   */
  readUInt8(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 1, f64(this._bytes.length));
    return f64(this._bytes[i32(off)]);
  }

  /** Alias for {@link readUInt8}. */
  readUint8(offset?: number): number {
    return this.readUInt8(offset);
  }

  /**
   * Reads a signed 8-bit integer (two's complement) at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Signed integer in `-128..127`.
   * @throws {RangeError} If `offset` is out of bounds.
   */
  readInt8(offset?: number): number {
    const v = this.readUInt8(offset);
    return v >= 128 ? v - 256 : v;
  }

  /**
   * Reads an unsigned 16-bit little-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Unsigned integer in `0..65535`.
   * @throws {RangeError} If `offset + 2 > this.length` or `offset < 0`.
   */
  readUInt16LE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    return f64(this._bytes[i32(off)]) + f64(this._bytes[i32(off + 1)]) * 256;
  }

  /** Alias for {@link readUInt16LE}. */
  readUint16LE(offset?: number): number {
    return this.readUInt16LE(offset);
  }

  /**
   * Reads an unsigned 16-bit big-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Unsigned integer in `0..65535`.
   * @throws {RangeError} If `offset + 2 > this.length` or `offset < 0`.
   */
  readUInt16BE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    return f64(this._bytes[i32(off)]) * 256 + f64(this._bytes[i32(off + 1)]);
  }

  /** Alias for {@link readUInt16BE}. */
  readUint16BE(offset?: number): number {
    return this.readUInt16BE(offset);
  }

  /**
   * Reads a signed 16-bit little-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Signed integer in `-32768..32767`.
   * @throws {RangeError} If out of bounds.
   */
  readInt16LE(offset?: number): number {
    const v = this.readUInt16LE(offset);
    return v >= 32768 ? v - 65536 : v;
  }

  /**
   * Reads a signed 16-bit big-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Signed integer in `-32768..32767`.
   * @throws {RangeError} If out of bounds.
   */
  readInt16BE(offset?: number): number {
    const v = this.readUInt16BE(offset);
    return v >= 32768 ? v - 65536 : v;
  }

  /**
   * Reads an unsigned 32-bit little-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Unsigned integer in `0..4294967295`.
   * @throws {RangeError} If out of bounds.
   */
  readUInt32LE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return (
      f64(this._bytes[i32(off)]) +
      f64(this._bytes[i32(off + 1)]) * 256 +
      f64(this._bytes[i32(off + 2)]) * 65536 +
      f64(this._bytes[i32(off + 3)]) * 16777216
    );
  }

  /** Alias for {@link readUInt32LE}. */
  readUint32LE(offset?: number): number {
    return this.readUInt32LE(offset);
  }

  /**
   * Reads an unsigned 32-bit big-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Unsigned integer in `0..4294967295`.
   * @throws {RangeError} If out of bounds.
   */
  readUInt32BE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return (
      f64(this._bytes[i32(off)]) * 16777216 +
      f64(this._bytes[i32(off + 1)]) * 65536 +
      f64(this._bytes[i32(off + 2)]) * 256 +
      f64(this._bytes[i32(off + 3)])
    );
  }

  /** Alias for {@link readUInt32BE}. */
  readUint32BE(offset?: number): number {
    return this.readUInt32BE(offset);
  }

  /**
   * Reads a signed 32-bit little-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Signed integer in `-2147483648..2147483647`.
   * @throws {RangeError} If out of bounds.
   */
  readInt32LE(offset?: number): number {
    const v = this.readUInt32LE(offset);
    return v >= 2147483648 ? v - 4294967296 : v;
  }

  /**
   * Reads a signed 32-bit big-endian (network byte order) two's-complement
   * integer starting at `offset`.
   *
   * @param offset - Byte offset to read from (`0 <= offset <= this.length - 4`). Defaults to `0`.
   * @returns Signed integer in `-2147483648..2147483647`.
   * @throws {RangeError} If `offset < 0` or `offset + 4 > this.length`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from([0xff, 0xff, 0xff, 0xf6]);
   * buf.readInt32BE(0); // -10
   * ```
   */
  readInt32BE(offset?: number): number {
    const v = this.readUInt32BE(offset);
    return v >= 2147483648 ? v - 4294967296 : v;
  }

  /**
   * Reads a 32-bit IEEE 754 little-endian floating-point number at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns The decoded 32-bit float value.
   * @throws {RangeError} If out of bounds.
   */
  readFloatLE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return _core.bytesToF32(this._bytes, i32(off), true);
  }

  /**
   * Reads a 32-bit IEEE 754 big-endian floating-point number at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns The decoded 32-bit float value.
   * @throws {RangeError} If out of bounds.
   */
  readFloatBE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return _core.bytesToF32(this._bytes, i32(off), false);
  }

  /**
   * Reads a 64-bit IEEE 754 little-endian floating-point number at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns The decoded 64-bit double value.
   * @throws {RangeError} If out of bounds.
   */
  readDoubleLE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    return _core.bytesToF64(this._bytes, i32(off), true);
  }

  /**
   * Reads a 64-bit IEEE 754 big-endian floating-point number (`double`) at `offset`.
   *
   * @param offset - Byte offset to read from (`0 <= offset <= this.length - 8`). Defaults to `0`.
   * @returns The decoded 64-bit double value.
   * @throws {RangeError} If `offset < 0` or `offset + 8 > this.length`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(8);
   * buf.writeDoubleBE(Math.PI, 0);
   * buf.readDoubleBE(0); // 3.141592653589793
   * ```
   */
  readDoubleBE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    return _core.bytesToF64(this._bytes, i32(off), false);
  }

  /**
   * Writes an unsigned 8-bit integer at `offset`.
   *
   * @param value - Integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 1`.
   * @throws {RangeError} If out of bounds.
   */
  writeUInt8(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 1, f64(this._bytes.length));
    this._bytes[i32(off)] = u8(Math.trunc(value) & 0xff);
    return off + 1;
  }

  /** Alias for {@link writeUInt8}. */
  writeUint8(value: number, offset?: number): number {
    return this.writeUInt8(value, offset);
  }

  /**
   * Writes a signed 8-bit integer at `offset`.
   *
   * @param value - Signed integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 1`.
   * @throws {RangeError} If out of bounds.
   */
  writeInt8(value: number, offset?: number): number {
    return this.writeUInt8(value, offset);
  }

  /**
   * Writes an unsigned 16-bit little-endian integer at `offset`.
   *
   * @param value - Integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 2`.
   * @throws {RangeError} If out of bounds.
   */
  writeUInt16LE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    const v = Math.trunc(value);
    this._bytes[i32(off)] = u8(v & 0xff);
    this._bytes[i32(off + 1)] = u8((v >> 8) & 0xff);
    return off + 2;
  }

  /** Alias for {@link writeUInt16LE}. */
  writeUint16LE(value: number, offset?: number): number {
    return this.writeUInt16LE(value, offset);
  }

  /**
   * Writes an unsigned 16-bit big-endian integer at `offset`.
   *
   * @param value - Integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 2`.
   * @throws {RangeError} If out of bounds.
   */
  writeUInt16BE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    const v = Math.trunc(value);
    this._bytes[i32(off)] = u8((v >> 8) & 0xff);
    this._bytes[i32(off + 1)] = u8(v & 0xff);
    return off + 2;
  }

  /** Alias for {@link writeUInt16BE}. */
  writeUint16BE(value: number, offset?: number): number {
    return this.writeUInt16BE(value, offset);
  }

  /**
   * Writes a signed 16-bit little-endian integer at `offset`.
   *
   * @param value - Signed integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 2`.
   * @throws {RangeError} If out of bounds.
   */
  writeInt16LE(value: number, offset?: number): number {
    return this.writeUInt16LE(value, offset);
  }

  /**
   * Writes a signed 16-bit big-endian integer at `offset`.
   *
   * @param value - Signed integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 2`.
   * @throws {RangeError} If out of bounds.
   */
  writeInt16BE(value: number, offset?: number): number {
    return this.writeUInt16BE(value, offset);
  }

  /**
   * Writes an unsigned 32-bit little-endian integer at `offset` (least
   * significant byte first).
   *
   * Returns `offset + 4`, making sequential binary serialization ergonomic.
   *
   * @param value - Unsigned 32-bit integer value (`0..4294967295`) to write.
   * @param offset - Byte offset to write at (`0 <= offset <= this.length - 4`). Defaults to `0`.
   * @returns `offset + 4`.
   * @throws {RangeError} If `offset < 0` or `offset + 4 > this.length`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(8);
   * let off = buf.writeUInt32LE(0x04030201, 0);
   * off = buf.writeUInt32LE(0x08070605, off);
   * buf.toString("hex"); // "0102030405060708"
   * ```
   */
  writeUInt32LE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const v = Math.trunc(value) >>> 0;
    this._bytes[i32(off)] = u8(v & 0xff);
    this._bytes[i32(off + 1)] = u8((v >>> 8) & 0xff);
    this._bytes[i32(off + 2)] = u8((v >>> 16) & 0xff);
    this._bytes[i32(off + 3)] = u8((v >>> 24) & 0xff);
    return off + 4;
  }

  /** Alias for {@link writeUInt32LE}. */
  writeUint32LE(value: number, offset?: number): number {
    return this.writeUInt32LE(value, offset);
  }

  /**
   * Writes an unsigned 32-bit big-endian integer at `offset`.
   *
   * @param value - Integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 4`.
   * @throws {RangeError} If out of bounds.
   */
  writeUInt32BE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const v = Math.trunc(value) >>> 0;
    this._bytes[i32(off)] = u8((v >>> 24) & 0xff);
    this._bytes[i32(off + 1)] = u8((v >>> 16) & 0xff);
    this._bytes[i32(off + 2)] = u8((v >>> 8) & 0xff);
    this._bytes[i32(off + 3)] = u8(v & 0xff);
    return off + 4;
  }

  /** Alias for {@link writeUInt32BE}. */
  writeUint32BE(value: number, offset?: number): number {
    return this.writeUInt32BE(value, offset);
  }

  /**
   * Writes a signed 32-bit little-endian integer at `offset`.
   *
   * @param value - Signed integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 4`.
   * @throws {RangeError} If out of bounds.
   */
  writeInt32LE(value: number, offset?: number): number {
    return this.writeUInt32LE(value, offset);
  }

  /**
   * Writes a signed 32-bit big-endian integer at `offset`.
   *
   * @param value - Signed integer value to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 4`.
   * @throws {RangeError} If out of bounds.
   */
  writeInt32BE(value: number, offset?: number): number {
    return this.writeUInt32BE(value, offset);
  }

  /**
   * Writes a 32-bit IEEE 754 little-endian floating-point number (`f32`) at
   * `offset`.
   *
   * Note that JavaScript `number` values (64-bit doubles) are rounded to
   * single-precision `f32` when written.
   *
   * @param value - Numeric value to encode as `f32`.
   * @param offset - Byte offset to write at (`0 <= offset <= this.length - 4`). Defaults to `0`.
   * @returns `offset + 4`.
   * @throws {RangeError} If `offset < 0` or `offset + 4 > this.length`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(4);
   * buf.writeFloatLE(1.5, 0);
   * buf.readFloatLE(0); // 1.5
   * ```
   */
  writeFloatLE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const bs = _core.f32ToBytes(value, true);
    for (let i: i32 = 0; i < 4; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 4;
  }

  /**
   * Writes a 32-bit IEEE 754 big-endian floating-point number at `offset`.
   *
   * @param value - Numeric value to encode as `f32`.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 4`.
   * @throws {RangeError} If out of bounds.
   */
  writeFloatBE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const bs = _core.f32ToBytes(value, false);
    for (let i: i32 = 0; i < 4; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 4;
  }

  /**
   * Writes a 64-bit IEEE 754 little-endian floating-point number at `offset`.
   *
   * @param value - Numeric value to encode as `f64`.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 8`.
   * @throws {RangeError} If out of bounds.
   */
  writeDoubleLE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.f64ToBytes(value, true);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  /**
   * Writes a 64-bit IEEE 754 big-endian floating-point number at `offset`.
   *
   * @param value - Numeric value to encode as `f64`.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 8`.
   * @throws {RangeError} If out of bounds.
   */
  writeDoubleBE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.f64ToBytes(value, false);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  /**
   * Reads a signed 64-bit little-endian `bigint` at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Signed 64-bit `bigint`.
   */
  readBigInt64LE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), true, true));
  }

  /**
   * Reads a signed 64-bit big-endian (two's-complement) `bigint` starting at
   * `offset`.
   *
   * Preserves full 64-bit precision in the range `-2^63..2^63 - 1`, unlike
   * JavaScript `number` which loses integer precision above `2^53 - 1`.
   *
   * @param offset - Byte offset to read from (`0 <= offset <= this.length - 8`). Defaults to `0`.
   * @returns Signed 64-bit `bigint`.
   * @throws {RangeError} If `offset` is out of bounds.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(8);
   * buf.writeBigInt64BE(-9007199254740993n, 0);
   * buf.readBigInt64BE(0); // -9007199254740993n
   * ```
   */
  readBigInt64BE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), false, true));
  }

  /**
   * Reads an unsigned 64-bit little-endian `bigint` at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Unsigned 64-bit `bigint`.
   */
  readBigUInt64LE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), true, false));
  }

  /**
   * Reads an unsigned 64-bit big-endian `bigint` at `offset`.
   *
   * @param offset - Byte offset to read from. Defaults to `0`.
   * @returns Unsigned 64-bit `bigint`.
   */
  readBigUInt64BE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), false, false));
  }

  /**
   * Writes a signed 64-bit little-endian `bigint` at `offset`.
   *
   * @param value - Signed 64-bit `bigint` to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 8`.
   * @throws {RangeError} If out of bounds.
   */
  writeBigInt64LE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), true, true);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  /**
   * Writes a signed 64-bit big-endian `bigint` at `offset`.
   *
   * @param value - Signed 64-bit `bigint` to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 8`.
   * @throws {RangeError} If out of bounds.
   */
  writeBigInt64BE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), false, true);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  /**
   * Writes an unsigned 64-bit little-endian `bigint` at `offset`.
   *
   * @param value - Unsigned 64-bit `bigint` to write.
   * @param offset - Byte offset to write at. Defaults to `0`.
   * @returns `offset + 8`.
   * @throws {RangeError} If out of bounds.
   */
  writeBigUInt64LE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), true, false);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  /**
   * Writes an unsigned 64-bit big-endian `bigint` (`0n..2^64 - 1n`) at `offset`.
   *
   * @param value - Unsigned 64-bit `bigint` to write.
   * @param offset - Byte offset to write at (`0 <= offset <= this.length - 8`). Defaults to `0`.
   * @returns `offset + 8`.
   * @throws {RangeError} If `offset < 0` or `offset + 8 > this.length`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(8);
   * buf.writeBigUInt64BE(0x0102030405060708n, 0);
   * buf.toString("hex"); // "0102030405060708"
   * ```
   */
  writeBigUInt64BE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), false, false);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  /**
   * Reads a variable-width (`1..6` bytes) unsigned little-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from.
   * @param byteLength - Number of bytes to read (`1` through `6`).
   * @returns The decoded unsigned integer.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   */
  readUIntLE(offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let val = 0;
    let mul = 1;
    for (let i = 0; i < bl; i++) {
      val += f64(this._bytes[i32(off + i)]) * mul;
      mul *= 256;
    }
    return val;
  }

  /**
   * Reads a variable-width (`1..6` bytes, up to 48-bit) unsigned big-endian
   * integer at `offset`.
   *
   * Useful for binary protocols with 24-bit (3-byte) or 48-bit (6-byte)
   * length prefixes or timestamps.
   *
   * @param offset - Byte offset to read from.
   * @param byteLength - Number of bytes to read (`1` through `6`).
   * @returns The decoded unsigned integer.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from([0x01, 0x02, 0x03]);
   * buf.readUIntBE(0, 3); // 0x010203 (66051)
   * ```
   */
  readUIntBE(offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let val = 0;
    for (let i = 0; i < bl; i++) {
      val = val * 256 + f64(this._bytes[i32(off + i)]);
    }
    return val;
  }

  /**
   * Reads a variable-width (`1..6` bytes) signed little-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from.
   * @param byteLength - Number of bytes to read (`1` through `6`).
   * @returns The decoded signed integer.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   */
  readIntLE(offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let val = this.readUIntLE(offset, bl);
    const limit = Math.pow(2, bl * 8 - 1);
    if (val >= limit) val -= limit * 2;
    return val;
  }

  /**
   * Reads a variable-width (`1..6` bytes) signed big-endian integer at `offset`.
   *
   * @param offset - Byte offset to read from.
   * @param byteLength - Number of bytes to read (`1` through `6`).
   * @returns The decoded signed integer.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   */
  readIntBE(offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let val = this.readUIntBE(offset, bl);
    const limit = Math.pow(2, bl * 8 - 1);
    if (val >= limit) val -= limit * 2;
    return val;
  }

  /**
   * Writes a variable-width (`1..6` bytes) unsigned little-endian integer at `offset`.
   *
   * @param value - Unsigned integer value to write.
   * @param offset - Byte offset to write at.
   * @param byteLength - Number of bytes to write (`1` through `6`).
   * @returns `offset + byteLength`.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   */
  writeUIntLE(value: number, offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let v = Math.trunc(value);
    for (let i = 0; i < bl; i++) {
      this._bytes[i32(off + i)] = u8(v & 0xff);
      v = Math.floor(v / 256);
    }
    return off + bl;
  }

  /**
   * Writes a variable-width (`1..6` bytes, up to 48-bit) unsigned big-endian
   * integer at `offset`.
   *
   * @param value - Unsigned integer value to write.
   * @param offset - Byte offset to write at.
   * @param byteLength - Number of bytes to write (`1` through `6`).
   * @returns `offset + byteLength`.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.alloc(3);
   * buf.writeUIntBE(0x123456, 0, 3);
   * buf.toString("hex"); // "123456"
   * ```
   */
  writeUIntBE(value: number, offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let v = Math.trunc(value);
    for (let i = bl - 1; i >= 0; i--) {
      this._bytes[i32(off + i)] = u8(v & 0xff);
      v = Math.floor(v / 256);
    }
    return off + bl;
  }

  /**
   * Writes a variable-width (`1..6` bytes) signed little-endian integer at `offset`.
   *
   * @param value - Signed integer value to write.
   * @param offset - Byte offset to write at.
   * @param byteLength - Number of bytes to write (`1` through `6`).
   * @returns `offset + byteLength`.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   */
  writeIntLE(value: number, offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let v = Math.trunc(value);
    if (v < 0) v += Math.pow(2, bl * 8);
    return this.writeUIntLE(v, offset, bl);
  }

  /**
   * Writes a variable-width (`1..6` bytes) signed big-endian integer at `offset`.
   *
   * @param value - Signed integer value to write.
   * @param offset - Byte offset to write at.
   * @param byteLength - Number of bytes to write (`1` through `6`).
   * @returns `offset + byteLength`.
   * @throws {RangeError} If `byteLength` is outside `1..6` or `offset` is out of bounds.
   */
  writeIntBE(value: number, offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let v = Math.trunc(value);
    if (v < 0) v += Math.pow(2, bl * 8);
    return this.writeUIntBE(v, offset, bl);
  }

  /**
   * Swaps the byte order of this buffer **in place**, treating it as a packed
   * array of 16-bit integers (swapping bytes `[0, 1]`, `[2, 3]`, ...).
   *
   * Useful for converting between UTF-16LE and UTF-16BE or flipping endianness
   * of 16-bit PCM audio samples.
   *
   * @returns This `Buffer` instance (mutated in place).
   * @throws {RangeError} If `this.length` is not a multiple of `2`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from([0x01, 0x02, 0x03, 0x04]);
   * buf.swap16();
   * buf.toString("hex"); // "02010403"
   * ```
   */
  swap16(): Buffer {
    const n = this._bytes.length;
    if (n % 2 !== 0) {
      throw new RangeError("Buffer size must be a multiple of 16-bits");
    }
    for (let i: i32 = 0; i < n; i += 2) {
      const tmp = this._bytes[i];
      this._bytes[i] = this._bytes[i + 1];
      this._bytes[i + 1] = tmp;
    }
    return this;
  }

  /**
   * Swaps the byte order of this buffer **in place**, treating it as a packed
   * array of 32-bit integers (reversing each 4-byte chunk).
   *
   * @returns This `Buffer` instance (mutated in place).
   * @throws {RangeError} If `this.length` is not a multiple of `4`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from([0x01, 0x02, 0x03, 0x04]);
   * buf.swap32();
   * buf.toString("hex"); // "04030201"
   * ```
   */
  swap32(): Buffer {
    const n = this._bytes.length;
    if (n % 4 !== 0) {
      throw new RangeError("Buffer size must be a multiple of 32-bits");
    }
    for (let i: i32 = 0; i < n; i += 4) {
      const t0 = this._bytes[i];
      const t1 = this._bytes[i + 1];
      this._bytes[i] = this._bytes[i + 3];
      this._bytes[i + 1] = this._bytes[i + 2];
      this._bytes[i + 2] = t1;
      this._bytes[i + 3] = t0;
    }
    return this;
  }

  /**
   * Swaps the byte order of this buffer **in place**, treating it as a packed
   * array of 64-bit integers (reversing each 8-byte chunk).
   *
   * @returns This `Buffer` instance (mutated in place).
   * @throws {RangeError} If `this.length` is not a multiple of `8`.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * const buf = Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]);
   * buf.swap64();
   * buf.values(); // [8, 7, 6, 5, 4, 3, 2, 1]
   * ```
   */
  swap64(): Buffer {
    const n = this._bytes.length;
    if (n % 8 !== 0) {
      throw new RangeError("Buffer size must be a multiple of 64-bits");
    }
    for (let i: i32 = 0; i < n; i += 8) {
      for (let j: i32 = 0; j < 4; j++) {
        const tmp = this._bytes[i + j];
        this._bytes[i + j] = this._bytes[i + 7 - j];
        this._bytes[i + 7 - j] = tmp;
      }
    }
    return this;
  }

  /**
   * Returns an array of all unsigned byte values (`0..255`) in this buffer.
   *
   * @returns An array of byte values.
   */
  values(): number[] {
    const out: number[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(f64(this._bytes[i]));
    }
    return out;
  }

  /**
   * Returns an array of all zero-based byte indices (`0..length - 1`).
   *
   * @returns An array of byte indices.
   */
  keys(): number[] {
    const out: number[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(f64(i));
    }
    return out;
  }

  /**
   * Returns an array of `[index, byte]` tuples for every byte in this buffer.
   *
   * @returns An array of `[index, byte]` pairs.
   */
  entries(): [number, number][] {
    const out: [number, number][] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push([f64(i), f64(this._bytes[i])]);
    }
    return out;
  }

  /**
   * Returns a JSON-serializable representation of this buffer in Node.js format
   * (`{ type: "Buffer", data: [...] }`).
   *
   * Automatically invoked by `JSON.stringify(buf)`.
   *
   * @returns Plain object containing the `"Buffer"` type tag and byte array.
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   *
   * JSON.stringify(Buffer.from("hi")); // '{"type":"Buffer","data":[104,105]}'
   * ```
   */
  toJSON(): { type: string; data: number[] } {
    return { type: "Buffer", data: this.values() };
  }
}

/** Options for constructing a {@link Blob}. */
export interface BlobOptions {
  /** MIME content type for the blob (normalized to lowercase). Defaults to `""`. */
  type?: string;
}

/**
 * Immutable raw binary data container with an optional MIME content type.
 *
 * Compatible with the Web `Blob` API and Node.js `buffer.Blob`. Accepts strings
 * (UTF-8 encoded), {@link Buffer} instances, and other `Blob` instances as
 * constructor parts.
 *
 * @example
 * ```ts
 * import { Blob, Buffer } from "buffer";
 *
 * const blob = new Blob(["hello ", Buffer.from("world")], { type: "text/plain" });
 * console.log(blob.size, blob.type); // 11 "text/plain"
 * const text = await blob.text();    // "hello world"
 * ```
 */
export class Blob {
  _bytes: u8[];
  /** Total size of the blob in bytes. */
  size: number;
  /** Lowercased MIME content type string, or `""` if unspecified. */
  type: string;

  /**
   * Creates a new `Blob` by concatenating the provided `sources`.
   *
   * @param sources - Optional array of strings (UTF-8 encoded), `Buffer`s, or other `Blob`s.
   * @param options - Optional {@link BlobOptions} specifying MIME `type`.
   */
  constructor(sources?: (string | Buffer | Blob)[], options?: BlobOptions) {
    const parts: u8[] = [];
    if (sources !== undefined) {
      for (let i = 0; i < sources.length; i++) {
        const src = sources[i];
        let bs: u8[];
        if (src instanceof Buffer) {
          bs = src._bytes;
        } else if (src instanceof Blob) {
          bs = src._bytes;
        } else {
          bs = _core.strToBytes(src, "utf8");
        }
        for (let j: i32 = 0; j < bs.length; j++) {
          parts.push(bs[j]);
        }
      }
    }
    this._bytes = parts;
    this.size = f64(parts.length);
    this.type = options !== undefined && options.type !== undefined ? options.type.toLowerCase() : "";
  }

  /**
   * Decodes the blob's bytes as a UTF-8 string asynchronously.
   *
   * @returns A promise resolving to the decoded UTF-8 string.
   * @example
   * ```ts
   * import { Blob } from "buffer";
   *
   * const blob = new Blob(["café"], { type: "text/plain" });
   * const str = await blob.text(); // "café"
   * ```
   */
  async text(): Promise<string> {
    return _core.bytesToStr(this._bytes, "utf8");
  }

  /**
   * Returns a copy of the blob's raw bytes asynchronously.
   *
   * Mutating the returned byte array does not affect the immutable `Blob`.
   *
   * @returns A promise resolving to a `u8[]` copy of the blob contents.
   * @example
   * ```ts
   * import { Blob } from "buffer";
   *
   * const blob = new Blob(["AB"]);
   * const raw = await blob.bytes(); // [65, 66]
   * ```
   */
  async bytes(): Promise<u8[]> {
    const out: u8[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(this._bytes[i]);
    }
    return out;
  }

  /**
   * Creates a new `Blob` containing a copy of the bytes in `[start, end)`.
   *
   * Negative `start` and `end` values are counted from `this.size` and clamped
   * to `[0, this.size]`. The optional `contentType` is normalized to lowercase
   * (defaulting to `""`).
   *
   * @param start - Start byte offset (inclusive, supports negative indices). Defaults to `0`.
   * @param end - End byte offset (exclusive, supports negative indices). Defaults to `this.size`.
   * @param contentType - Optional MIME type for the returned slice. Defaults to `""`.
   * @returns A new `Blob` containing the sliced byte range.
   * @example
   * ```ts
   * import { Blob } from "buffer";
   *
   * const blob = new Blob(["hello world"], { type: "text/plain" });
   * const part = blob.slice(6, 11, "text/plain");
   * const text = await part.text(); // "world"
   * ```
   */
  slice(start?: number, end?: number, contentType?: string): Blob {
    const len = this.size;
    const s = clampIndex(start !== undefined ? start : 0, len);
    const e = clampIndex(end !== undefined ? end : len, len);
    const sub: u8[] = [];
    for (let i: i32 = i32(s); i < i32(e); i++) {
      sub.push(this._bytes[i]);
    }
    const b = new Blob([], { type: contentType !== undefined ? contentType : "" });
    b._bytes = sub;
    b.size = f64(sub.length);
    return b;
  }
}

/** Default export exposing {@link Buffer}, {@link Blob}, constants, and Base64 helpers. */
export default {
  Buffer,
  Blob,
  kMaxLength,
  INSPECT_MAX_BYTES,
  atob,
  btoa,
};
