/**
 * Binary data: {@link ArrayBuffer} (a fixed-length block of bytes) and its
 * views, {@link DataView} and the typed arrays.
 *
 * @remarks
 * An `ArrayBuffer` holds its bytes in a `u8[]`; views read and write them
 * at byte offsets through the private `native:bytes` primitives (inlined by
 * the JIT), so views of one buffer share its memory. Resizable buffers,
 * `transfer` and `SharedArrayBuffer` are not supported.
 *
 * @example
 * ```ts
 * const buf = new ArrayBuffer(8);
 * const view = new DataView(buf);
 * view.setFloat64(0, Math.PI);
 * console.log(view.getUint8(0)); // 64
 * ```
 *
 * @module
 */

declare module "native:bytes" {
  /** The value stored at byte `offset` of `bytes`; a `RangeError` when it
   * does not fit. */
  export function getInt8(bytes: u8[], offset: i32, littleEndian: boolean): i32;
  export function getUint8(bytes: u8[], offset: i32, littleEndian: boolean): i32;
  export function getInt16(bytes: u8[], offset: i32, littleEndian: boolean): i32;
  export function getUint16(bytes: u8[], offset: i32, littleEndian: boolean): i32;
  export function getInt32(bytes: u8[], offset: i32, littleEndian: boolean): i32;
  export function getUint32(bytes: u8[], offset: i32, littleEndian: boolean): number;
  export function getFloat32(bytes: u8[], offset: i32, littleEndian: boolean): number;
  export function getFloat64(bytes: u8[], offset: i32, littleEndian: boolean): number;
  export function getInt64(bytes: u8[], offset: i32, littleEndian: boolean): i64;
  /** Stores the low 8 / 16 / 32 bits of `value` at byte `offset`. */
  export function set8(bytes: u8[], offset: i32, value: i32, littleEndian: boolean): void;
  export function set16(bytes: u8[], offset: i32, value: i32, littleEndian: boolean): void;
  export function set32(bytes: u8[], offset: i32, value: i32, littleEndian: boolean): void;
  export function setFloat32(bytes: u8[], offset: i32, value: number, littleEndian: boolean): void;
  export function setFloat64(bytes: u8[], offset: i32, value: number, littleEndian: boolean): void;
  export function setInt64(bytes: u8[], offset: i32, value: i64, littleEndian: boolean): void;
}
import {
  getInt8 as __bytesGetInt8,
  getUint8 as __bytesGetUint8,
  getInt16 as __bytesGetInt16,
  getUint16 as __bytesGetUint16,
  getInt32 as __bytesGetInt32,
  getUint32 as __bytesGetUint32,
  getFloat32 as __bytesGetFloat32,
  getFloat64 as __bytesGetFloat64,
  set8 as __bytesSet8,
  set16 as __bytesSet16,
  set32 as __bytesSet32,
  setFloat32 as __bytesSetFloat32,
  setFloat64 as __bytesSetFloat64,
} from "native:bytes";

/** The largest byte length of a buffer (offsets are `i32`). */
const __MAX_BYTE_LENGTH: number = 2147483647;

/** ECMAScript `ToIndex`: `undefined` and NaN are 0; fractions are dropped;
 * a negative or too large value is a `RangeError` with `message`. */
function __toIndex(x: number | undefined, message: string): i32 {
  if (x === undefined) {
    return 0;
  }
  let n = Math.trunc(x);
  if (n !== n) {
    n = 0;
  }
  if (n < 0 || n > __MAX_BYTE_LENGTH) {
    throw new RangeError(message);
  }
  return i32(n);
}

/** A relative index (negative: from the end), clamped to `0..=len`. */
function __relIndex(x: number | undefined, len: i32, absent: i32): i32 {
  if (x === undefined) {
    return absent;
  }
  let n = Math.trunc(x);
  if (n !== n) {
    return 0;
  }
  if (n < 0) {
    n = n + len;
    return n < 0 ? 0 : i32(n);
  }
  return n > len ? len : i32(n);
}

/** `count` zero bytes. */
function __zeroBytes(count: i32): u8[] {
  const out: u8[] = [];
  if (count > 0) {
    __arrayReserve(out, count);
    for (let i: i32 = 0; i < count; i++) {
      out.push(0);
    }
  }
  return out;
}

/**
 * A fixed-length block of raw bytes. Read and write it through a view: a
 * typed array (such as `Uint8Array`) or a {@link DataView}.
 *
 * @example
 * ```ts
 * const buf = new ArrayBuffer(4);
 * console.log(buf.byteLength); // 4
 * console.log(buf.slice(1).byteLength); // 3
 * ```
 */
class ArrayBuffer {
  /** The bytes (internal; views share them). */
  readonly __bytes: u8[];

  /**
   * A buffer of `byteLength` zero bytes.
   *
   * @throws {RangeError} If `byteLength` is negative or too large.
   */
  constructor(byteLength: number) {
    this.__bytes = __zeroBytes(__toIndex(byteLength, "Invalid array buffer length"));
  }

  /** The length of the buffer in bytes. */
  get byteLength(): number {
    return this.__bytes.length;
  }

  /**
   * A new buffer with a copy of the bytes from `begin` (inclusive) to `end`
   * (exclusive); negative positions count from the end.
   */
  slice(begin?: number, end?: number): ArrayBuffer {
    const len = this.__bytes.length;
    const from = __relIndex(begin, len, 0);
    const to = __relIndex(end, len, len);
    const n = to > from ? to - from : 0;
    const out = new ArrayBuffer(n);
    for (let i: i32 = 0; i < n; i++) {
      out.__bytes[i] = this.__bytes[from + i];
    }
    return out;
  }

  /** Whether `arg` is a view of a buffer (a typed array or a `DataView`). */
  static isView(arg: unknown): boolean {
    return arg instanceof __ArrayBufferView;
  }
}

/** The views of an `ArrayBuffer`: typed arrays and `DataView`. */
abstract class __ArrayBufferView {
  /** The buffer viewed. */
  readonly buffer: ArrayBuffer;
  /** The offset of the view in the buffer, in bytes. */
  readonly byteOffset: number;
  /** The length of the view in bytes. */
  readonly byteLength: number;
  /** `byteOffset` as an `i32` (internal). */
  readonly __offset: i32;

  constructor(buffer: ArrayBuffer, byteOffset: i32, byteLength: i32) {
    this.buffer = buffer;
    this.byteOffset = byteOffset;
    this.byteLength = byteLength;
    this.__offset = byteOffset;
  }
}

/** A typed array or a `DataView`. */
type ArrayBufferView = __ArrayBufferView;

/**
 * Reads and writes numbers of any size and byte order at byte offsets of
 * an {@link ArrayBuffer}. Multi-byte values are big endian unless
 * `littleEndian` is `true`.
 *
 * @example
 * ```ts
 * const view = new DataView(new ArrayBuffer(4));
 * view.setUint16(0, 0x1234);
 * console.log(view.getUint8(0).toString(16)); // "12"
 * console.log(view.getUint16(0, true).toString(16)); // "3412"
 * ```
 */
class DataView extends __ArrayBufferView {
  /**
   * A view of `byteLength` bytes of `buffer` from `byteOffset` (by default
   * the rest of the buffer).
   *
   * @throws {RangeError} If the range is outside the buffer.
   */
  constructor(buffer: ArrayBuffer, byteOffset?: number, byteLength?: number) {
    const offset = __toIndex(byteOffset, "Start offset " + byteOffset + " is outside the bounds of the buffer");
    const bufLen = buffer.__bytes.length;
    if (offset > bufLen) {
      throw new RangeError("Start offset " + offset + " is outside the bounds of the buffer");
    }
    let len: i32 = bufLen - offset;
    if (byteLength !== undefined) {
      len = __toIndex(byteLength, "Invalid DataView length " + byteLength);
      if (offset + len > bufLen) {
        throw new RangeError("Invalid DataView length " + byteLength);
      }
    }
    super(buffer, offset, len);
  }

  /** The buffer offset of `size` bytes at view offset `byteOffset`. */
  private at(byteOffset: number, size: i32): i32 {
    const i = __toIndex(byteOffset, "Offset is outside the bounds of the DataView");
    if (i + size > this.byteLength) {
      throw new RangeError("Offset is outside the bounds of the DataView");
    }
    return this.__offset + i;
  }

  getInt8(byteOffset: number): number {
    return __bytesGetInt8(this.buffer.__bytes, this.at(byteOffset, 1), true);
  }
  getUint8(byteOffset: number): number {
    return __bytesGetUint8(this.buffer.__bytes, this.at(byteOffset, 1), true);
  }
  getInt16(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetInt16(this.buffer.__bytes, this.at(byteOffset, 2), littleEndian === true);
  }
  getUint16(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetUint16(this.buffer.__bytes, this.at(byteOffset, 2), littleEndian === true);
  }
  getInt32(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetInt32(this.buffer.__bytes, this.at(byteOffset, 4), littleEndian === true);
  }
  getUint32(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetUint32(this.buffer.__bytes, this.at(byteOffset, 4), littleEndian === true);
  }
  getFloat32(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetFloat32(this.buffer.__bytes, this.at(byteOffset, 4), littleEndian === true);
  }
  getFloat64(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetFloat64(this.buffer.__bytes, this.at(byteOffset, 8), littleEndian === true);
  }

  setInt8(byteOffset: number, value: number): void {
    __bytesSet8(this.buffer.__bytes, this.at(byteOffset, 1), i32(value | 0), true);
  }
  setUint8(byteOffset: number, value: number): void {
    __bytesSet8(this.buffer.__bytes, this.at(byteOffset, 1), i32(value | 0), true);
  }
  setInt16(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet16(this.buffer.__bytes, this.at(byteOffset, 2), i32(value | 0), littleEndian === true);
  }
  setUint16(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet16(this.buffer.__bytes, this.at(byteOffset, 2), i32(value | 0), littleEndian === true);
  }
  setInt32(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet32(this.buffer.__bytes, this.at(byteOffset, 4), i32(value | 0), littleEndian === true);
  }
  setUint32(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet32(this.buffer.__bytes, this.at(byteOffset, 4), i32(value | 0), littleEndian === true);
  }
  setFloat32(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSetFloat32(this.buffer.__bytes, this.at(byteOffset, 4), value, littleEndian === true);
  }
  setFloat64(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSetFloat64(this.buffer.__bytes, this.at(byteOffset, 8), value, littleEndian === true);
  }
}
