// Half-precision numbers, for the programs that mention them
// (`uses_float16`).

/** The number the 16 bits `bits` are. */
function __float16Of(bits: number): number {
  const sign = bits & 0x8000 ? -1 : 1;
  const exponent = (bits >> 10) & 31;
  const fraction = bits & 1023;
  if (exponent === 31) {
    return fraction === 0 ? sign * Infinity : NaN;
  }
  return exponent === 0
    ? sign * fraction * 2 ** -24
    : sign * (1 + fraction / 1024) * 2 ** (exponent - 15);
}

/** The bits of the half-precision number nearest to `v` (half to even). */
function __float16Bits(v: number): number {
  if (v !== v) {
    return 0x7e00;
  }
  const sign = v < 0 || Object.is(v, -0) ? 0x8000 : 0;
  const n = Math.abs(v);
  if (n >= 65520) {
    return sign | 0x7c00;
  }
  const even = (x: number): number => {
    const down = Math.floor(x);
    const rest = x - down;
    return rest > 0.5 || (rest === 0.5 && down % 2 === 1) ? down + 1 : down;
  };
  if (n < 2 ** -14) {
    return sign | even(n * 2 ** 24);
  }
  let exponent = Math.floor(Math.log2(n));
  // (The logarithm is rounded.)
  if (2 ** exponent > n) {
    exponent--;
  } else if (2 ** (exponent + 1) <= n) {
    exponent++;
  }
  // (A fraction rounded up to 1024 is the next exponent.)
  return sign | (((exponent + 15) << 10) + even((n / 2 ** exponent - 1) * 1024));
}

namespace Math {
  /** `x` as the nearest half-precision number. */
  export function f16round(x: number): number {
    return __float16Of(__float16Bits(x));
  }
}

DataView.prototype.getFloat16 = function (this: DataView, byteOffset: number, littleEndian?: boolean): number {
  return __float16Of(this.getUint16(byteOffset, littleEndian));
};
DataView.prototype.setFloat16 = function (
  this: DataView,
  byteOffset: number,
  value: number,
  littleEndian?: boolean,
): void {
  this.setUint16(byteOffset, __float16Bits(value), littleEndian);
};

/** The bytes of `a`. */
function __float16View(a: Float16Array): DataView {
  return new DataView(a.buffer, a.byteOffset, a.byteLength);
}

/** An array of 16-bit floating-point numbers in an {@link ArrayBuffer}. */
class Float16Array extends __TypedArray<Float16Array, number> {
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
    super("Float16Array", 2, arg, byteOffset, length, arg instanceof Float16Array ? arg : undefined);
  }

  __get(i: i32): number {
    return __float16Of(__float16View(this).getUint16(i * 2, true));
  }
  __put(i: i32, v: number): void {
    __float16View(this).setUint16(i * 2, __float16Bits(v), true);
  }
  __make(len: i32): Float16Array {
    return new Float16Array(len);
  }
  __view(buffer: ArrayBuffer, byteOffset: i32, len: i32): Float16Array {
    return new Float16Array(buffer, byteOffset, len);
  }
  __order(a: number, b: number): number {
    return __numberOrder(a, b);
  }
  __self(): Float16Array {
    return this;
  }
  __alike(x: unknown): __ArrayBufferView | undefined {
    return x instanceof Float16Array ? x : undefined;
  }

  /** A new array of the elements of `source`, each passed through `mapfn`
   * if given. */
  static from(source: readonly number[] | Iterable<number>): Float16Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn: (v: T, k: number) => number): Float16Array;
  static from<T>(source: readonly T[] | Iterable<T>, mapfn?: (v: T, k: number) => number): Float16Array {
    return new Float16Array(__mapped<T, number>(source, mapfn));
  }

  /** A new array of the arguments. */
  static of(...items: number[]): Float16Array {
    return new Float16Array(items);
  }
}
