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
  /** `index` as an element index of a typed array of `length` elements; a
   * `RangeError` unless an integer in `0..length`. */
  export function elemIndex(index: number, length: i32): i32;
  /** As `elemIndex`, but -1 instead of the error. */
  export function elemSlot(index: number, length: i32): i32;
  /** Copies `count` bytes of `source` from `from` on to `to` in `bytes`
   * (perhaps the same: the ranges may overlap). */
  export function copy(bytes: u8[], to: i32, source: u8[], from: i32, count: i32): void;
  /** Fills the bytes `from..end` with the first `size` of them, over and
   * over. */
  export function repeat(bytes: u8[], from: i32, end: i32, size: i32): void;
  /** Appends `count` zeros. */
  export function grow(bytes: u8[], count: i32): void;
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
  elemSlot as __bytesElemSlot,
  copy as __bytesCopy,
  repeat as __bytesRepeat,
  grow as __bytesGrow,
} from "native:bytes";

/** The largest byte length of a buffer (offsets are `i32`). */
const __MAX_BYTE_LENGTH: number = 2147483647;

/** ECMAScript `ToIndex`: NaN is 0; fractions are dropped; -1 for a negative
 * or too large value, for which the caller throws a `RangeError`: making its
 * message takes longer than all else. */
function __asIndex(x: number): i32 {
  const n = Math.trunc(x);
  return n !== n ? 0 : n < 0 || n > __MAX_BYTE_LENGTH ? -1 : i32(n);
}

/** As `__asIndex`, but `undefined` is 0, and what is no index is a
 * `RangeError` with `message`. */
function __toIndex(x: number | undefined, message: string): i32 {
  const i: i32 = x === undefined ? 0 : __asIndex(x);
  if (i < 0) {
    throw new RangeError(message);
  }
  return i;
}

/** A relative index (negative: from the end), clamped to `0..=len`. */
function __relIndex(x: number | undefined, len: i32, absent: i32): i32 {
  return x === undefined ? absent : __arrayIndex(x, len);
}

/** `count` zero bytes. */
function __zeroBytes(count: i32): u8[] {
  const out: u8[] = [];
  if (count > 0) {
    __bytesGrow(out, count);
  }
  return out;
}

/** As `copy` of `native:bytes`, which is not worth calling for one byte or
 * two. */
function __copyBytes(bytes: u8[], to: i32, source: u8[], from: i32, count: i32): void {
  if (count > 2) {
    __bytesCopy(bytes, to, source, from, count);
  } else if (count === 1) {
    bytes[to] = source[from];
  } else if (count === 2) {
    const first = source[from];
    bytes[to + 1] = source[from + 1];
    bytes[to] = first;
  }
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
/** An `ArrayBuffer` holding `bytes`, not copied (internal: `Buffer`
 * wraps the bytes of host functions). */
function __adoptBytes(bytes: u8[]): ArrayBuffer {
  const b = new ArrayBuffer(0);
  b.__bytes = bytes;
  return b;
}

class ArrayBuffer {
  /** The bytes (internal; views share them; set by `__adoptBytes`). */
  __bytes: u8[];
  /** Whether they were given to another buffer (internal). */
  __detached: boolean = false;

  /**
   * A buffer of `byteLength` zero bytes.
   *
   * @throws {RangeError} If `byteLength` is negative or too large.
   */
  constructor(byteLength: number) {
    const count = __asIndex(byteLength);
    if (count < 0) {
      throw new RangeError("Invalid array buffer length");
    }
    this.__bytes = __zeroBytes(count);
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
    __copyBytes(out.__bytes, 0, this.__bytes, from, n);
    return out;
  }

  /** Whether the bytes were given to another buffer (`transfer`). */
  get detached(): boolean {
    return this.__detached;
  }
  /** Whether the length can change: never. */
  get resizable(): boolean {
    return false;
  }
  /** The length: it cannot change. */
  get maxByteLength(): number {
    return this.__bytes.length;
  }

  /**
   * A buffer with the bytes of this one, which has none from then on; the
   * bytes of `newByteLength` beyond them are zeros.
   *
   * @throws {TypeError} If the bytes were given to another one already.
   */
  transfer(newByteLength?: number): ArrayBuffer {
    if (this.__detached) {
      throw new TypeError("Cannot perform ArrayBuffer.prototype.transfer on a detached ArrayBuffer");
    }
    const len = newByteLength === undefined
      ? this.__bytes.length
      : __toIndex(newByteLength, "Invalid array buffer length");
    const out = this.slice(0, len);
    if (len > out.__bytes.length) {
      __bytesGrow(out.__bytes, len - out.__bytes.length);
    }
    this.__bytes = __zeroBytes(0);
    this.__detached = true;
    return out;
  }
  transferToFixedLength(newByteLength?: number): ArrayBuffer {
    return this.transfer(newByteLength);
  }

  /** Whether `arg` is a view of a buffer (a typed array or a `DataView`). */
  static isView(arg: unknown): arg is ArrayBufferView {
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
  /** The number of its elements as an `i32` (internal). */
  readonly __len: i32;
  /** The buffer's bytes (internal). */
  readonly __bytes: u8[];

  constructor(buffer: ArrayBuffer, byteOffset: i32, len: i32, size: i32) {
    this.buffer = buffer;
    this.byteOffset = byteOffset;
    this.byteLength = len * size;
    this.__offset = byteOffset;
    this.__len = len;
    this.__bytes = buffer.__bytes;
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
    const offset: i32 = byteOffset === undefined ? 0 : __asIndex(byteOffset);
    const bufLen = buffer.__bytes.length;
    if (offset < 0 || offset > bufLen) {
      const given = offset < 0 ? byteOffset : offset;
      throw new RangeError("Start offset " + given + " is outside the bounds of the buffer");
    }
    let len: i32 = bufLen - offset;
    if (byteLength !== undefined) {
      len = __asIndex(byteLength);
      if (len < 0 || offset + len > bufLen) {
        throw new RangeError("Invalid DataView length " + byteLength);
      }
    }
    super(buffer, offset, len, 1);
  }

  /** The buffer offset of `size` bytes at view offset `byteOffset`. */
  private at(byteOffset: number, size: i32): i32 {
    const n = Math.trunc(byteOffset);
    const i = __bytesElemSlot(n !== n ? 0 : n, this.__len);
    if (i < 0 || i > this.__len - size) {
      throw new RangeError("Offset is outside the bounds of the DataView");
    }
    return this.__offset + i;
  }

  getInt8(byteOffset: number): number {
    return __bytesGetInt8(this.__bytes, this.at(byteOffset, 1), true);
  }
  getUint8(byteOffset: number): number {
    return __bytesGetUint8(this.__bytes, this.at(byteOffset, 1), true);
  }
  getInt16(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetInt16(this.__bytes, this.at(byteOffset, 2), littleEndian === true);
  }
  getUint16(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetUint16(this.__bytes, this.at(byteOffset, 2), littleEndian === true);
  }
  getInt32(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetInt32(this.__bytes, this.at(byteOffset, 4), littleEndian === true);
  }
  getUint32(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetUint32(this.__bytes, this.at(byteOffset, 4), littleEndian === true);
  }
  getFloat32(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetFloat32(this.__bytes, this.at(byteOffset, 4), littleEndian === true);
  }
  getFloat64(byteOffset: number, littleEndian?: boolean): number {
    return __bytesGetFloat64(this.__bytes, this.at(byteOffset, 8), littleEndian === true);
  }

  setInt8(byteOffset: number, value: number): void {
    __bytesSet8(this.__bytes, this.at(byteOffset, 1), i32(value | 0), true);
  }
  setUint8(byteOffset: number, value: number): void {
    __bytesSet8(this.__bytes, this.at(byteOffset, 1), i32(value | 0), true);
  }
  setInt16(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet16(this.__bytes, this.at(byteOffset, 2), i32(value | 0), littleEndian === true);
  }
  setUint16(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet16(this.__bytes, this.at(byteOffset, 2), i32(value | 0), littleEndian === true);
  }
  setInt32(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet32(this.__bytes, this.at(byteOffset, 4), i32(value | 0), littleEndian === true);
  }
  setUint32(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSet32(this.__bytes, this.at(byteOffset, 4), i32(value | 0), littleEndian === true);
  }
  setFloat32(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSetFloat32(this.__bytes, this.at(byteOffset, 4), value, littleEndian === true);
  }
  setFloat64(byteOffset: number, value: number, littleEndian?: boolean): void {
    __bytesSetFloat64(this.__bytes, this.at(byteOffset, 8), value, littleEndian === true);
  }
  getBigInt64(byteOffset: number, littleEndian?: boolean): bigint {
    return __loadBig64(this.__bytes, this.at(byteOffset, 8), littleEndian === true, true);
  }
  getBigUint64(byteOffset: number, littleEndian?: boolean): bigint {
    return __loadBig64(this.__bytes, this.at(byteOffset, 8), littleEndian === true, false);
  }
  setBigInt64(byteOffset: number, value: bigint, littleEndian?: boolean): void {
    __storeBig64(this.__bytes, this.at(byteOffset, 8), value, littleEndian === true);
  }
  setBigUint64(byteOffset: number, value: bigint, littleEndian?: boolean): void {
    __storeBig64(this.__bytes, this.at(byteOffset, 8), value, littleEndian === true);
  }
}

/** `ToUint8Clamp`: rounded half to even, clamped to `0..=255` (NaN is 0). */
function __clampByte(v: number): i32 {
  if (!(v > 0)) {
    return 0;
  }
  if (v >= 255) {
    return 255;
  }
  const f = Math.floor(v);
  const d = v - f;
  if (d < 0.5) {
    return i32(f);
  }
  if (d > 0.5) {
    return i32(f) + 1;
  }
  return i32(f) % 2 === 0 ? i32(f) : i32(f) + 1;
}

/** The order of `sort` without a comparator: numbers ascending, `-0`
 * before `+0`, NaN last. */
function __numberOrder(a: number, b: number): number {
  if (a < b) {
    return -1;
  }
  if (a > b) {
    return 1;
  }
  if (a !== a) {
    return b !== b ? 0 : 1;
  }
  if (b !== b) {
    return -1;
  }
  if (a === 0 && b === 0) {
    const na = 1 / a < 0;
    const nb = 1 / b < 0;
    return na === nb ? 0 : na ? -1 : 1;
  }
  return 0;
}

/** The elements of an iterable. */
function __collected<E>(src: Iterable<E>): readonly E[] {
  const out: E[] = [];
  for (const x of src) {
    out.push(x);
  }
  return out;
}

/** The elements of an array (itself) or of another iterable. */
function __elems<E>(src: readonly E[] | Iterable<E>): readonly E[] {
  return Array.isArray(src) ? src : __collected<E>(src);
}

/** As `repeat` of `native:bytes`, for the standard library. */
function __repeatBytes(bytes: u8[], from: i32, end: i32, size: i32): void {
  __bytesRepeat(bytes, from, end, size);
}

/** Copies the elements of `source`, of `size` bytes, to those of `view` from
 * `at` on. */
function __setBytes(view: __ArrayBufferView, at: i32, source: __ArrayBufferView, size: i32): void {
  const count = source.__len;
  if (count > view.__len - at) {
    throw new RangeError("offset is out of bounds");
  }
  __bytesCopy(view.__bytes, view.__offset + at * size, source.__bytes, source.__offset, count * size);
}

/** The offset in a buffer that the constructor of class `name`, with elements
 * of `size` bytes, is given. */
function __viewOffset(name: string, size: i32, byteOffset: number | undefined): i32 {
  const offset: i32 = byteOffset === undefined ? 0 : __asIndex(byteOffset);
  if (offset < 0) {
    throw new RangeError("Start offset " + byteOffset + " is outside the bounds of the buffer");
  }
  if (offset % size !== 0) {
    throw new RangeError("start offset of " + name + " should be a multiple of " + size);
  }
  return offset;
}

/** The number of elements from `offset` on in a buffer of `bytes` bytes: the
 * `length` that constructor is given, or all. */
function __viewLength(name: string, size: i32, bytes: i32, offset: i32, length: number | undefined): i32 {
  if (length !== undefined) {
    const len = __asIndex(length);
    if (len < 0 || f64(offset) + f64(len) * size > bytes) {
      throw new RangeError("Invalid typed array length: " + length);
    }
    return len;
  }
  if (bytes % size !== 0) {
    throw new RangeError("byte length of " + name + " should be a multiple of " + size);
  }
  if (offset > bytes) {
    throw new RangeError("Start offset " + offset + " is outside the bounds of the buffer");
  }
  return (bytes - offset) / size;
}

/** `copyWithin` of `view`, whose elements have `size` bytes. */
function __copyWithin(view: __ArrayBufferView, target: number, start: number, end: number | undefined, size: i32): void {
  const len = view.__len;
  const to = __arrayIndex(target, len);
  const from = __arrayIndex(start, len);
  const last = __relIndex(end, len, len);
  let count: i32 = last - from;
  if (len - to < count) {
    count = len - to;
  }
  if (count > 0) {
    const b = view.__bytes;
    const at = view.__offset;
    __copyBytes(b, at + to * size, b, at + from * size, count * size);
  }
}

/** What `from` gives the constructor: the elements of `source`, each passed
 * through `mapfn` if given. (Of another typed array too: unlike the
 * constructor, `from` uses an iterator that a subclass overrides.) */
function __mapped<T, E>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => E): readonly E[] {
  const xs = __elems<T>(source);
  return mapfn === undefined ? (xs as any as readonly E[]) : xs.map((v, k) => mapfn(v, k));
}

/** 2^32 as a bigint. */
const __BI_2_32: bigint = __bigintLit("4294967296");

/** The 64-bit integer at byte `offset` of `bytes`, signed or not. */
function __loadBig64(bytes: u8[], offset: i32, littleEndian: boolean, signed: boolean): bigint {
  const loAt = littleEndian ? offset : offset + 4;
  const hiAt = littleEndian ? offset + 4 : offset;
  const lo = __bytesGetUint32(bytes, loAt, littleEndian);
  const hi = signed ? f64(__bytesGetInt32(bytes, hiAt, littleEndian)) : __bytesGetUint32(bytes, hiAt, littleEndian);
  return BigInt(hi) * __BI_2_32 + BigInt(lo);
}

/** Stores the low 64 bits of `value` at byte `offset` of `bytes`. */
function __storeBig64(bytes: u8[], offset: i32, value: bigint, littleEndian: boolean): void {
  const w = __bigint.asUintN(64, value);
  const lo = Number(w % __BI_2_32);
  const hi = Number(w / __BI_2_32);
  __bytesSet32(bytes, littleEndian ? offset : offset + 4, i32(lo | 0), littleEndian);
  __bytesSet32(bytes, littleEndian ? offset + 4 : offset, i32(hi | 0), littleEndian);
}

/** The elements of a typed array as `Array.prototype.toLocaleString` writes
 * them. (By `any`: the languages are there only for programs using them.) */
function __typedToLocale(elements: any, locales: any, options: any): string {
  return elements.toLocaleString(locales, options);
}

/** The order of `sort` on bigints. */
function __bigintOrder(a: bigint, b: bigint): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/**
 * The methods shared by the typed arrays; `Self` is the concrete class
 * (each class has its own instance of these methods, so calls between
 * them are direct).
 */
abstract class __TypedArray<Self, E> extends __ArrayBufferView {
  /** The number of elements. */
  readonly length: number;
  /** The size of an element in bytes. */
  readonly BYTES_PER_ELEMENT: number;

  /** Element `i` (internal; `i` in bounds). */
  abstract __get(i: i32): E;
  /** Stores `v` converted to the element type at `i` (internal). */
  abstract __put(i: i32, v: E): void;
  /** The order of `sort` without a comparator (internal). */
  abstract __order(a: E, b: E): number;
  /** A new zeroed array of `len` elements (internal). */
  abstract __make(len: i32): Self;
  /** A view of `len` elements of `buffer` at `byteOffset` (internal). */
  abstract __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Self;
  /** This array (internal). */
  abstract __self(): Self;
  /** `x` when it is an array whose bytes are elements of this one as they
   * are (internal). */
  abstract __alike(x: unknown): __ArrayBufferView | undefined;

  constructor(
    name: string,
    size: i32,
    arg?: number | ArrayBuffer | readonly E[] | Iterable<E>,
    byteOffset?: number,
    length?: number,
    alike?: __ArrayBufferView,
  ) {
    let buffer: ArrayBuffer;
    let offset: i32 = 0;
    let len: i32 = 0;
    let src: readonly E[] = [];
    if (arg === undefined) {
      buffer = new ArrayBuffer(0);
    } else if (typeof arg === "number") {
      len = __asIndex(arg);
      if (len < 0 || f64(len) * size > __MAX_BYTE_LENGTH) {
        throw new RangeError("Invalid typed array length: " + arg);
      }
      buffer = new ArrayBuffer(len * size);
    } else if (arg instanceof ArrayBuffer) {
      offset = __viewOffset(name, size, byteOffset);
      len = __viewLength(name, size, arg.__bytes.length, offset, length);
      buffer = arg;
    } else {
      if (alike !== undefined) {
        len = alike.__len;
      } else {
        src = __elems<E>(arg);
        len = src.length;
      }
      if (f64(len) * size > __MAX_BYTE_LENGTH) {
        throw new RangeError("Invalid typed array length: " + len);
      }
      buffer = new ArrayBuffer(len * size);
    }
    super(buffer, offset, len, size);
    this.length = len;
    if (alike !== undefined && len > 0) {
      __bytesCopy(buffer.__bytes, 0, alike.__bytes, alike.__offset, len * size);
    }
    this.BYTES_PER_ELEMENT = size;
    for (let i: i32 = 0; i < src.length; i++) {
      this.__put(i, src[i]);
    }
  }

  /** Element `index`; `undefined` when out of range or not an integer (as
   * in JavaScript). */
  @__operator("[]")
  __index(index: number): E {
    const i = __bytesElemSlot(index, this.__len);
    if (i < 0) {
      let missing!: E;
      return missing;
    }
    return this.__get(i);
  }

  /** Stores `value` at `index` (ignored when out of range). */
  @__operator("[]=")
  __store(index: number, value: E): void {
    const i = __bytesElemSlot(index, this.__len);
    if (i >= 0) {
      this.__put(i, value);
    }
  }

  /** The element at a relative index (negative: from the end). */
  at(index: number): E | undefined {
    let n = Math.trunc(index);
    if (n !== n) {
      n = 0;
    }
    if (n < 0) {
      n = n + this.__len;
    }
    if (n < 0 || n >= this.__len) {
      return undefined;
    }
    return this.__get(i32(n));
  }

  /** Copies the elements from `start` to before `end` to `target`. */
  copyWithin(target: number, start: number, end?: number): Self {
    __copyWithin(this, target, start, end, i32(this.BYTES_PER_ELEMENT));
    return this.__self();
  }

  /** `[index, value]` pairs. */
  *entries(): Generator<[number, E]> {
    ("Array Iterator");
    for (let i: i32 = 0; i < this.__len; i++) {
      yield [i, this.__get(i)];
    }
  }

  /** The indices. */
  *keys(): Generator<number> {
    ("Array Iterator");
    for (let i: i32 = 0; i < this.__len; i++) {
      yield i;
    }
  }

  /** The elements. */
  *values(): Generator<E> {
    ("Array Iterator");
    for (let i: i32 = 0; i < this.__len; i++) {
      yield this.__get(i);
    }
  }

  [Symbol.iterator](): Generator<E> {
    return this.values();
  }

  /** Whether `predicate` is true for every element. */
  every(predicate: (value: E, index: number, array: Self) => boolean): boolean {
    for (let i: i32 = 0; i < this.__len; i++) {
      if (!predicate(this.__get(i), i, this.__self())) {
        return false;
      }
    }
    return true;
  }

  /** Whether `predicate` is true for some element. */
  some(predicate: (value: E, index: number, array: Self) => boolean): boolean {
    for (let i: i32 = 0; i < this.__len; i++) {
      if (predicate(this.__get(i), i, this.__self())) {
        return true;
      }
    }
    return false;
  }

  /** Sets the elements from `start` to before `end` to `value`. */
  fill(value: E, start?: number, end?: number): Self {
    const len = this.__len;
    const from: i32 = start === undefined ? 0 : __arrayIndex(start, len);
    const to: i32 = end === undefined ? len : __arrayIndex(end, len);
    // (For a few, the runtime is not worth calling.)
    if (to - from <= 12) {
      for (let i: i32 = from; i < to; i++) {
        this.__put(i, value);
      }
    } else {
      this.__put(from, value);
      const size = i32(this.BYTES_PER_ELEMENT);
      __bytesRepeat(this.__bytes, this.__offset + from * size, this.__offset + to * size, size);
    }
    return this.__self();
  }

  /** A new array of the elements for which `predicate` is true. */
  filter(predicate: (value: E, index: number, array: Self) => boolean): Self {
    const kept: E[] = [];
    for (let i: i32 = 0; i < this.__len; i++) {
      const v = this.__get(i);
      if (predicate(v, i, this.__self())) {
        kept.push(v);
      }
    }
    const out = this.__make(kept.length);
    const o = out;
    for (let i: i32 = 0; i < kept.length; i++) {
      o.__put(i, kept[i]);
    }
    return out;
  }

  /** The first element for which `predicate` is true. */
  find(predicate: (value: E, index: number, array: Self) => boolean): E | undefined {
    for (let i: i32 = 0; i < this.__len; i++) {
      const v = this.__get(i);
      if (predicate(v, i, this.__self())) {
        return v;
      }
    }
    return undefined;
  }

  /** The index of the first element for which `predicate` is true (-1: none). */
  findIndex(predicate: (value: E, index: number, array: Self) => boolean): number {
    for (let i: i32 = 0; i < this.__len; i++) {
      if (predicate(this.__get(i), i, this.__self())) {
        return i;
      }
    }
    return -1;
  }

  /** The last element for which `predicate` is true. */
  findLast(predicate: (value: E, index: number, array: Self) => boolean): E | undefined {
    for (let i: i32 = this.__len - 1; i >= 0; i--) {
      const v = this.__get(i);
      if (predicate(v, i, this.__self())) {
        return v;
      }
    }
    return undefined;
  }

  /** The index of the last element for which `predicate` is true (-1: none). */
  findLastIndex(predicate: (value: E, index: number, array: Self) => boolean): number {
    for (let i: i32 = this.__len - 1; i >= 0; i--) {
      if (predicate(this.__get(i), i, this.__self())) {
        return i;
      }
    }
    return -1;
  }

  /** Calls `callbackfn` for each element. */
  forEach(callbackfn: (value: E, index: number, array: Self) => void): void {
    for (let i: i32 = 0; i < this.__len; i++) {
      callbackfn(this.__get(i), i, this.__self());
    }
  }

  /** Whether `searchElement` occurs from `fromIndex` on (NaN is found). */
  includes(searchElement: E, fromIndex?: number): boolean {
    for (let i: i32 = __relIndex(fromIndex, this.__len, 0); i < this.__len; i++) {
      const v = this.__get(i);
      if (v === searchElement || (v !== v && searchElement !== searchElement)) {
        return true;
      }
    }
    return false;
  }

  /** The first index of `searchElement` from `fromIndex` on (-1: none). */
  indexOf(searchElement: E, fromIndex?: number): number {
    for (let i: i32 = __relIndex(fromIndex, this.__len, 0); i < this.__len; i++) {
      if (this.__get(i) === searchElement) {
        return i;
      }
    }
    return -1;
  }

  /** The last index of `searchElement` at or before `fromIndex` (-1: none). */
  lastIndexOf(searchElement: E, fromIndex?: number): number {
    let start: i32 = this.__len - 1;
    if (fromIndex !== undefined) {
      let n = Math.trunc(fromIndex);
      if (n !== n) {
        n = 0;
      }
      if (n < 0) {
        n = n + this.__len;
      }
      if (n < 0) {
        return -1;
      }
      if (n < start) {
        start = i32(n);
      }
    }
    for (let i: i32 = start; i >= 0; i--) {
      if (this.__get(i) === searchElement) {
        return i;
      }
    }
    return -1;
  }

  /** The elements as strings joined by `separator` (default `","`). */
  join(separator?: string): string {
    const sep = separator === undefined ? "," : separator;
    let out = "";
    for (let i: i32 = 0; i < this.__len; i++) {
      if (i > 0) {
        out += sep;
      }
      out += this.__get(i);
    }
    return out;
  }

  /** A new array of the results of `callbackfn` on each element. */
  map(callbackfn: (value: E, index: number, array: Self) => E): Self {
    const out = this.__make(this.__len);
    const o = out;
    for (let i: i32 = 0; i < this.__len; i++) {
      o.__put(i, callbackfn(this.__get(i), i, this.__self()));
    }
    return out;
  }

  /** The elements combined by `callbackfn` from the first to the last,
   * starting with `initialValue` (or the first element). */
  reduce(callbackfn: (previousValue: E, currentValue: E, currentIndex: number, array: Self) => E): E;
  reduce<U>(
    callbackfn: (previousValue: U, currentValue: E, currentIndex: number, array: Self) => U,
    initialValue: U,
  ): U;
  reduce<U = E>(
    callbackfn: (previousValue: U, currentValue: E, currentIndex: number, array: Self) => U,
    ...initialValue: U[]
  ): U {
    for (const init of initialValue) {
      let acc = init;
      for (let i: i32 = 0; i < this.__len; i++) {
        acc = callbackfn(acc, this.__get(i), i, this.__self());
      }
      return acc;
    }
    if (this.__len === 0) {
      throw new TypeError("Reduce of empty array with no initial value");
    }
    let acc = __sameType<U>(this.__get(0));
    for (let i: i32 = 1; i < this.__len; i++) {
      acc = callbackfn(acc, this.__get(i), i, this.__self());
    }
    return acc;
  }

  /** As `reduce`, from the last element to the first. */
  reduceRight(callbackfn: (previousValue: E, currentValue: E, currentIndex: number, array: Self) => E): E;
  reduceRight<U>(
    callbackfn: (previousValue: U, currentValue: E, currentIndex: number, array: Self) => U,
    initialValue: U,
  ): U;
  reduceRight<U = E>(
    callbackfn: (previousValue: U, currentValue: E, currentIndex: number, array: Self) => U,
    ...initialValue: U[]
  ): U {
    for (const init of initialValue) {
      let acc = init;
      for (let i: i32 = this.__len - 1; i >= 0; i--) {
        acc = callbackfn(acc, this.__get(i), i, this.__self());
      }
      return acc;
    }
    if (this.__len === 0) {
      throw new TypeError("Reduce of empty array with no initial value");
    }
    let acc = __sameType<U>(this.__get(this.__len - 1));
    for (let i: i32 = this.__len - 2; i >= 0; i--) {
      acc = callbackfn(acc, this.__get(i), i, this.__self());
    }
    return acc;
  }

  /** Reverses the elements in place. */
  reverse(): Self {
    for (let i: i32 = 0, j: i32 = this.__len - 1; i < j; i++, j--) {
      const t = this.__get(i);
      this.__put(i, this.__get(j));
      this.__put(j, t);
    }
    return this.__self();
  }

  /** Stores the values of `array` from element `offset` on. */
  set(array: readonly E[] | Iterable<E>, offset?: number): void {
    let at: i32 = 0;
    if (offset !== undefined) {
      at = __asIndex(offset);
      if (at < 0) {
        throw new RangeError("offset is out of bounds");
      }
    }
    let src: readonly E[];
    if (Array.isArray(array)) {
      src = array;
    } else {
      const view = this.__alike(array);
      if (view !== undefined) {
        __setBytes(this, at, view, i32(this.BYTES_PER_ELEMENT));
        return;
      }
      src = __collected<E>(array);
    }
    if (src.length > this.__len - at) {
      throw new RangeError("offset is out of bounds");
    }
    for (let i: i32 = 0; i < src.length; i++) {
      this.__put(at + i, src[i]);
    }
  }

  /** A new array with a copy of the elements from `start` to before `end`. */
  slice(start?: number, end?: number): Self {
    const from = __relIndex(start, this.__len, 0);
    const to = __relIndex(end, this.__len, this.__len);
    const n: i32 = to > from ? to - from : 0;
    const out = this.__make(n);
    const size = i32(this.BYTES_PER_ELEMENT);
    const o = out;
    __copyBytes(o.__bytes, 0, this.__bytes, this.__offset + from * size, n * size);
    return out;
  }

  /** Sorts the elements in place by `compareFn`, or numerically. */
  sort(compareFn?: (a: E, b: E) => number): Self {
    const xs: E[] = [];
    for (let i: i32 = 0; i < this.__len; i++) {
      xs.push(this.__get(i));
    }
    xs.sort(compareFn === undefined ? (a: E, b: E): number => this.__order(a, b) : compareFn);
    for (let i: i32 = 0; i < this.__len; i++) {
      this.__put(i, xs[i]);
    }
    return this.__self();
  }

  /** A view of the elements from `begin` to before `end`, sharing this
   * array's buffer. */
  subarray(begin?: number, end?: number): Self {
    const from = __relIndex(begin, this.__len, 0);
    const to = __relIndex(end, this.__len, this.__len);
    const n: i32 = to > from ? to - from : 0;
    return this.__view(this.buffer, this.__offset + from * i32(this.BYTES_PER_ELEMENT), n);
  }

  /** A reversed copy. */
  toReversed(): Self {
    const out = this.__make(this.__len);
    const o = out;
    for (let i: i32 = 0; i < this.__len; i++) {
      o.__put(i, this.__get(this.__len - 1 - i));
    }
    return out;
  }

  /** A sorted copy. */
  toSorted(compareFn?: (a: E, b: E) => number): Self {
    const out = this.slice();
    out.sort(compareFn);
    return out;
  }

  /** The elements joined by `","`. */
  toString(): string {
    return this.join(",");
  }

  /** The elements as people write them, joined by `","`. */
  toLocaleString(locales?: string | readonly string[], options?: any): string {
    return __typedToLocale(Array.from(this), locales, options);
  }

  /** A copy with `value` at `index` (relative); a `RangeError` when out of
   * range. */
  with(index: number, value: E): Self {
    let n = Math.trunc(index);
    if (n !== n) {
      n = 0;
    }
    if (n < 0) {
      n = n + this.__len;
    }
    if (n < 0 || n >= this.__len) {
      throw new RangeError("Invalid typed array index");
    }
    const out = this.slice();
    out.__put(i32(n), value);
    return out;
  }
}

/**
 * An array of 8-bit signed integers in an {@link ArrayBuffer} (little endian),
 * `1` byte each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Int8Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Int8Array extends __TypedArray<Int8Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 1;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Int8Array", 1, arg, byteOffset, length, arg instanceof Int8Array ? arg : undefined);
  }

  __get(i: i32): number {
    return f64(__bytesGetInt8(this.__bytes, this.__offset + i, true));
  }
  __put(i: i32, v: number): void {
    __bytesSet8(this.__bytes, this.__offset + i, i32(v | 0), true);
  }
  __make(len: i32): Int8Array {
    return new Int8Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Int8Array {
    return new Int8Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Int8Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Int8Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Int8Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Int8Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Int8Array {
    return new Int8Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Int8Array {
    return new Int8Array(items);
  }
}

/**
 * An array of 8-bit unsigned integers in an {@link ArrayBuffer} (little endian),
 * `1` byte each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Uint8Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Uint8Array extends __TypedArray<Uint8Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 1;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Uint8Array", 1, arg, byteOffset, length, arg instanceof Uint8Array ? arg : undefined);
  }

  __get(i: i32): number {
    return f64(__bytesGetUint8(this.__bytes, this.__offset + i, true));
  }
  __put(i: i32, v: number): void {
    __bytesSet8(this.__bytes, this.__offset + i, i32(v | 0), true);
  }
  __make(len: i32): Uint8Array {
    return new Uint8Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Uint8Array {
    return new Uint8Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Uint8Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Uint8Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Uint8Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Uint8Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Uint8Array {
    return new Uint8Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Uint8Array {
    return new Uint8Array(items);
  }
}

/**
 * An array of 8-bit unsigned integers, stores clamped to `0..=255` in an {@link ArrayBuffer} (little endian),
 * `1` byte each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Uint8ClampedArray([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Uint8ClampedArray extends __TypedArray<Uint8ClampedArray, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 1;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Uint8ClampedArray", 1, arg, byteOffset, length, arg instanceof Uint8ClampedArray ? arg : undefined);
  }

  __get(i: i32): number {
    return f64(__bytesGetUint8(this.__bytes, this.__offset + i, true));
  }
  __put(i: i32, v: number): void {
    __bytesSet8(this.__bytes, this.__offset + i, __clampByte(v), true);
  }
  __make(len: i32): Uint8ClampedArray {
    return new Uint8ClampedArray(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Uint8ClampedArray {
    return new Uint8ClampedArray(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Uint8ClampedArray {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Uint8ClampedArray ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Uint8ClampedArray;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Uint8ClampedArray;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Uint8ClampedArray {
    return new Uint8ClampedArray(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Uint8ClampedArray {
    return new Uint8ClampedArray(items);
  }
}

/**
 * An array of 16-bit signed integers in an {@link ArrayBuffer} (little endian),
 * `2` bytes each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Int16Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Int16Array extends __TypedArray<Int16Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 2;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Int16Array", 2, arg, byteOffset, length, arg instanceof Int16Array ? arg : undefined);
  }

  __get(i: i32): number {
    return f64(__bytesGetInt16(this.__bytes, this.__offset + i * 2, true));
  }
  __put(i: i32, v: number): void {
    __bytesSet16(this.__bytes, this.__offset + i * 2, i32(v | 0), true);
  }
  __make(len: i32): Int16Array {
    return new Int16Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Int16Array {
    return new Int16Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Int16Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Int16Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Int16Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Int16Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Int16Array {
    return new Int16Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Int16Array {
    return new Int16Array(items);
  }
}

/**
 * An array of 16-bit unsigned integers in an {@link ArrayBuffer} (little endian),
 * `2` bytes each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Uint16Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Uint16Array extends __TypedArray<Uint16Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 2;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Uint16Array", 2, arg, byteOffset, length, arg instanceof Uint16Array ? arg : undefined);
  }

  __get(i: i32): number {
    return f64(__bytesGetUint16(this.__bytes, this.__offset + i * 2, true));
  }
  __put(i: i32, v: number): void {
    __bytesSet16(this.__bytes, this.__offset + i * 2, i32(v | 0), true);
  }
  __make(len: i32): Uint16Array {
    return new Uint16Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Uint16Array {
    return new Uint16Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Uint16Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Uint16Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Uint16Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Uint16Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Uint16Array {
    return new Uint16Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Uint16Array {
    return new Uint16Array(items);
  }
}

/**
 * An array of 32-bit signed integers in an {@link ArrayBuffer} (little endian),
 * `4` bytes each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Int32Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Int32Array extends __TypedArray<Int32Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 4;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Int32Array", 4, arg, byteOffset, length, arg instanceof Int32Array ? arg : undefined);
  }

  __get(i: i32): number {
    return f64(__bytesGetInt32(this.__bytes, this.__offset + i * 4, true));
  }
  __put(i: i32, v: number): void {
    __bytesSet32(this.__bytes, this.__offset + i * 4, i32(v | 0), true);
  }
  __make(len: i32): Int32Array {
    return new Int32Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Int32Array {
    return new Int32Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Int32Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Int32Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Int32Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Int32Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Int32Array {
    return new Int32Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Int32Array {
    return new Int32Array(items);
  }
}

/**
 * An array of 32-bit unsigned integers in an {@link ArrayBuffer} (little endian),
 * `4` bytes each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Uint32Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Uint32Array extends __TypedArray<Uint32Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 4;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Uint32Array", 4, arg, byteOffset, length, arg instanceof Uint32Array ? arg : undefined);
  }

  __get(i: i32): number {
    return __bytesGetUint32(this.__bytes, this.__offset + i * 4, true);
  }
  __put(i: i32, v: number): void {
    __bytesSet32(this.__bytes, this.__offset + i * 4, i32(v | 0), true);
  }
  __make(len: i32): Uint32Array {
    return new Uint32Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Uint32Array {
    return new Uint32Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Uint32Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Uint32Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Uint32Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Uint32Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Uint32Array {
    return new Uint32Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Uint32Array {
    return new Uint32Array(items);
  }
}

/**
 * An array of 32-bit floating-point numbers in an {@link ArrayBuffer} (little endian),
 * `4` bytes each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Float32Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Float32Array extends __TypedArray<Float32Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 4;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Float32Array", 4, arg, byteOffset, length, arg instanceof Float32Array ? arg : undefined);
  }

  __get(i: i32): number {
    return __bytesGetFloat32(this.__bytes, this.__offset + i * 4, true);
  }
  __put(i: i32, v: number): void {
    __bytesSetFloat32(this.__bytes, this.__offset + i * 4, v, true);
  }
  __make(len: i32): Float32Array {
    return new Float32Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Float32Array {
    return new Float32Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Float32Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Float32Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Float32Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Float32Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Float32Array {
    return new Float32Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Float32Array {
    return new Float32Array(items);
  }
}

/**
 * An array of 64-bit floating-point numbers in an {@link ArrayBuffer} (little endian),
 * `8` bytes each. Reading out of range is a `RangeError`; writing
 * out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new Float64Array([1, 2, 3]);
 * a[0] = 7;
 * console.log(a.length, a[0]); // 3 7
 * ```
 */
class Float64Array extends __TypedArray<Float64Array, number> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 8;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly number[] | Iterable<number>,
    byteOffset?: number,
    length?: number,
  ) {
    super("Float64Array", 8, arg, byteOffset, length, arg instanceof Float64Array ? arg : undefined);
  }

  __get(i: i32): number {
    return __bytesGetFloat64(this.__bytes, this.__offset + i * 8, true);
  }
  __put(i: i32, v: number): void {
    __bytesSetFloat64(this.__bytes, this.__offset + i * 8, v, true);
  }
  __make(len: i32): Float64Array {
    return new Float64Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Float64Array {
    return new Float64Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Float64Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Float64Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Float64Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Float64Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Float64Array {
    return new Float64Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Float64Array {
    return new Float64Array(items);
  }
}


/**
 * An array of 64-bit signed integers (`bigint`) in an {@link ArrayBuffer} (little endian),
 * 8 bytes each; stored values wrap to 64 bits. Reading out of range is a
 * `RangeError`; writing out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new BigInt64Array([1n, 2n]);
 * a[0] = 7n;
 * console.log(a.length, a[0]); // 2 7n
 * ```
 */
class BigInt64Array extends __TypedArray<BigInt64Array, bigint> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 8;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly bigint[] | Iterable<bigint>,
    byteOffset?: number,
    length?: number,
  ) {
    super("BigInt64Array", 8, arg, byteOffset, length, arg instanceof BigInt64Array ? arg : undefined);
  }

  __get(i: i32): bigint {
    return __loadBig64(this.__bytes, this.__offset + i * 8, true, true);
  }
  __put(i: i32, v: bigint): void {
    __storeBig64(this.__bytes, this.__offset + i * 8, v, true);
  }
  __make(len: i32): BigInt64Array {
    return new BigInt64Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): BigInt64Array {
    return new BigInt64Array(buffer, byteOffset, len);
  }
  __order(a: bigint, b: bigint): number {
    return __bigintOrder(a, b);
  }
  __self(): BigInt64Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof BigInt64Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly bigint[] | Iterable<bigint>): BigInt64Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => bigint): BigInt64Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => bigint): BigInt64Array {
    return new BigInt64Array(__mapped<T, bigint>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: bigint[]): BigInt64Array {
    return new BigInt64Array(items);
  }
}

/**
 * An array of 64-bit unsigned integers (`bigint`) in an {@link ArrayBuffer} (little endian),
 * 8 bytes each; stored values wrap to 64 bits. Reading out of range is a
 * `RangeError`; writing out of range is ignored.
 *
 * @example
 * ```ts
 * const a = new BigUint64Array([1n, 2n]);
 * a[0] = 7n;
 * console.log(a.length, a[0]); // 2 7n
 * ```
 */
class BigUint64Array extends __TypedArray<BigUint64Array, bigint> {
  /** The size of an element in bytes. */
  static readonly BYTES_PER_ELEMENT: number = 8;

  /**
   * A new array: of `length` zeros, of the given elements, or a view of
   * `length` elements of a buffer from `byteOffset`.
   */
  constructor(
    arg?: number | ArrayBuffer | readonly bigint[] | Iterable<bigint>,
    byteOffset?: number,
    length?: number,
  ) {
    super("BigUint64Array", 8, arg, byteOffset, length, arg instanceof BigUint64Array ? arg : undefined);
  }

  __get(i: i32): bigint {
    return __loadBig64(this.__bytes, this.__offset + i * 8, true, false);
  }
  __put(i: i32, v: bigint): void {
    __storeBig64(this.__bytes, this.__offset + i * 8, v, true);
  }
  __make(len: i32): BigUint64Array {
    return new BigUint64Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): BigUint64Array {
    return new BigUint64Array(buffer, byteOffset, len);
  }
  __order(a: bigint, b: bigint): number {
    return __bigintOrder(a, b);
  }
  __self(): BigUint64Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof BigUint64Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly bigint[] | Iterable<bigint>): BigUint64Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => bigint): BigUint64Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => bigint): BigUint64Array {
    return new BigUint64Array(__mapped<T, bigint>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: bigint[]): BigUint64Array {
    return new BigUint64Array(items);
  }
}
