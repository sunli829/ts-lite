/**
 * Arbitrary-precision integer (`bigint`) support and the global {@link BigInt}
 * conversion function.
 *
 * The compiler maps the `bigint` primitive type, integer literals (`123n`),
 * `toString(radix?)`, `BigInt.asUintN`, and `BigInt.asIntN` to the runtime
 * implementation in this module; its methods implement the operators
 * (`@__operator(...)`).
 *
 * @remarks
 * Unlike `number` (IEEE-754 double-precision float, exact only up to
 * `2^53 - 1`), `bigint` values represent arbitrarily large signed integers
 * without loss of precision. Arithmetic and bitwise operators cannot mix
 * `bigint` and `number` operands directly; convert explicitly with
 * {@link BigInt} or `Number`. Division (`/`) truncates toward zero, and
 * remainder (`%`) preserves the sign of the dividend.
 *
 * @example
 * ```ts
 * const a = BigInt("9007199254740993");
 * const b = BigInt(42);
 * console.log((a + b).toString()); // "9007199254741035"
 * console.log(BigInt(255).toString(16)); // "ff"
 * ```
 *
 * @module
 */

declare module "native:bigint" {
  /** Operation `op` (see {@link __BigOp}) on two integers, each in the fields
   * of a `__bigint`: the `small` of the result, and in `out`, an empty array,
   * the bytes of its `big` unless it has none. */
  export function binary(op: i32, a: i64, aBig: u8[] | null, b: i64, bBig: u8[] | null, out: u8[]): i64;
  /** -1, 0 or 1. */
  export function compare(a: i64, aBig: u8[] | null, b: i64, bBig: u8[] | null): i32;
  /** The digits in base `radix`. */
  export function text(a: i64, aBig: u8[] | null, radix: i32): string;
  export function toNumber(a: i64, aBig: u8[] | null): number;
  /** An integral number; the result as `binary` gives it. */
  export function fromNumber(x: number, out: u8[]): i64;
  /** The digits in base `radix`; a `SyntaxError` about `text` if they are
   * none. */
  export function parse(digits: string, radix: i32, text: string, out: u8[]): i64;
}

import {
  binary as __bigBinary,
  compare as __bigCompare,
  text as __bigText,
  toNumber as __bigToNumber,
  fromNumber as __bigFromNumber,
  parse as __bigParse,
} from "native:bigint";

/** The numbers of the operations of the runtime (`runtime::bigint::Op`). */
const __BIG_ADD: i32 = 0;
const __BIG_SUB: i32 = 1;
const __BIG_MUL: i32 = 2;
const __BIG_DIV: i32 = 3;
const __BIG_REM: i32 = 4;
const __BIG_POW: i32 = 5;
const __BIG_SHL: i32 = 6;
const __BIG_SHR: i32 = 7;
const __BIG_AND: i32 = 8;
const __BIG_OR: i32 = 9;
const __BIG_XOR: i32 = 10;
const __BIG_AS_UINT: i32 = 11;
const __BIG_AS_INT: i32 = 12;

/** `a op b`, computed by the runtime. */
function __big(op: i32, a: __bigint, b: __bigint): __bigint {
  const big: u8[] = [];
  return __bigResult(__bigBinary(op, a.small, a.big, b.small, b.big, big), big);
}

/** What a function of the runtime gave. */
function __bigResult(small: i64, big: u8[]): __bigint {
  return new __bigint(small, big.length === 0 ? null : big);
}

class __bigint {
  constructor(
    /** The integer if it fits in 64 bits, else its sign: -1 or 1. */
    readonly small: i64,
    /** The bytes of the magnitude of another, the lowest first. */
    readonly big: u8[] | null,
  ) {}
  @__operator("-")
  neg(): __bigint {
    return __BIG_0.sub(this);
  }
  @__operator("+")
  add(o: __bigint): __bigint {
    const a = this.small;
    const b = o.small;
    const value = a + b;
    // (Unless it does not fit.)
    if (this.big === null && o.big === null && value < a === b < i64(0)) {
      return new __bigint(value, null);
    }
    return __big(__BIG_ADD, this, o);
  }
  @__operator("-")
  sub(o: __bigint): __bigint {
    const a = this.small;
    const b = o.small;
    const value = a - b;
    // (Unless it does not fit.)
    if (this.big === null && o.big === null && value < a === b > i64(0)) {
      return new __bigint(value, null);
    }
    return __big(__BIG_SUB, this, o);
  }
  @__operator("*")
  mul(o: __bigint): __bigint {
    const a = this.small;
    const b = o.small;
    // (The product of two integers of 32 bits fits.)
    if (i64(i32(a)) === a && i64(i32(b)) === b && this.big === null && o.big === null) {
      return new __bigint(a * b, null);
    }
    return __big(__BIG_MUL, this, o);
  }
  /** Truncating division, as in JavaScript. */
  @__operator("/")
  div(o: __bigint): __bigint {
    const b = o.small;
    // (The quotient by -1 may not fit.)
    if (this.big === null && o.big === null && b > i64(0)) {
      return new __bigint(this.small / b, null);
    }
    if (b === i64(0)) {
      throw new RangeError("Division by zero");
    }
    return __big(__BIG_DIV, this, o);
  }
  /** The remainder takes the sign of the dividend. */
  @__operator("%")
  mod(o: __bigint): __bigint {
    const b = o.small;
    if (this.big === null && o.big === null && b > i64(0)) {
      return new __bigint(this.small % b, null);
    }
    if (b === i64(0)) {
      throw new RangeError("Division by zero");
    }
    return __big(__BIG_REM, this, o);
  }
  @__operator("**")
  pow(o: __bigint): __bigint {
    if (o.small < i64(0)) {
      throw new RangeError("Exponent must be non-negative");
    }
    return __big(__BIG_POW, this, o);
  }
  @__operator("<<")
  shl(o: __bigint): __bigint {
    return __big(__BIG_SHL, this, o);
  }
  /** Shifting right rounds toward negative infinity. */
  @__operator(">>")
  shr(o: __bigint): __bigint {
    return __big(__BIG_SHR, this, o);
  }
  @__operator("<=>")
  cmp(o: __bigint): i32 {
    const a = this.small;
    const b = o.small;
    if (this.big === null && o.big === null) {
      return a < b ? -1 : a > b ? 1 : 0;
    }
    return __bigCompare(a, this.big, b, o.big);
  }
  @__operator("==")
  eq(o: __bigint): boolean {
    return this.small === o.small && (this.big === null ? o.big === null : this.cmp(o) === 0);
  }
  @__operator("~")
  bitNot(): __bigint {
    return __BIG_MINUS_1.sub(this);
  }
  @__operator("&")
  bitAnd(o: __bigint): __bigint {
    return __big(__BIG_AND, this, o);
  }
  @__operator("|")
  bitOr(o: __bigint): __bigint {
    return __big(__BIG_OR, this, o);
  }
  @__operator("^")
  bitXor(o: __bigint): __bigint {
    return __big(__BIG_XOR, this, o);
  }
  @__operator("++")
  inc(): __bigint {
    return this.sub(__BIG_MINUS_1);
  }
  @__operator("--")
  dec(): __bigint {
    return this.add(__BIG_MINUS_1);
  }
  toNumber(): number {
    return this.big === null ? f64(this.small) : __bigToNumber(this.small, this.big);
  }
  toString(radix?: number): string {
    const r = radix === undefined ? 10 : Math.trunc(radix);
    if (r < 2 || r > 36 || r !== r) {
      throw new RangeError("toString() radix must be between 2 and 36");
    }
    return __bigText(this.small, this.big, i32(r));
  }

  /** `BigInt.asUintN(bits, x)`: wraps `x` to an unsigned `bits`-bit integer. */
  static asUintN(bits: number, x: __bigint): __bigint {
    return __big(__BIG_AS_UINT, x, __bigBits(bits));
  }

  /** `BigInt.asIntN(bits, x)`: wraps `x` to a signed `bits`-bit integer. */
  static asIntN(bits: number, x: __bigint): __bigint {
    return __big(__BIG_AS_INT, x, __bigBits(bits));
  }
}

const __BIG_0 = new __bigint(i64(0), null);
const __BIG_MINUS_1 = new __bigint(i64(-1), null);

/** A number of bits to wrap an integer to. */
function __bigBits(bits: number): __bigint {
  if (bits < 0 || bits > 9007199254740991 || bits % 1 !== 0 || bits - bits !== 0) {
    throw new RangeError("Invalid value: not convertible to a non-negative integer");
  }
  return new __bigint(i64(bits), null);
}

/** A `bigint` literal that fits in 64 bits. */
function __bigintSmall(small: i64): __bigint {
  return new __bigint(small, null);
}

/** Another one: decimal digits, optionally negative. */
function __bigintLit(s: string): __bigint {
  return __bigintDigits(s, 10, s);
}

/** The integer written `digits` in base `radix` in `text`. */
function __bigintDigits(digits: string, radix: i32, text: string): __bigint {
  const negative = digits.charCodeAt(0) === 45;
  const big: u8[] = [];
  const value = __bigResult(__bigParse(negative ? digits.slice(1) : digits, radix, text, big), big);
  return negative ? value.neg() : value;
}

/** `BigInt(s)`: also `+1`, `0xff`, `0o17`, `0b11`, spaces around, and `""` (zero). */
function __bigintText(s: string): __bigint {
  // (Mostly there are only digits.)
  const last = s.charCodeAt(s.length - 1);
  if (s.charCodeAt(0) >= 49 && s.charCodeAt(0) <= 57 && last >= 48 && last <= 57) {
    return __bigintDigits(s, 10, s);
  }
  const text = s.trim();
  if (text === "") {
    return __BIG_0;
  }
  const prefix = text.slice(0, 2).toLowerCase();
  const radix: i32 = prefix === "0x" ? 16 : prefix === "0o" ? 8 : prefix === "0b" ? 2 : 0;
  if (radix === 0) {
    const plus = text.charAt(0) === "+" && text.charAt(1) !== "-";
    return __bigintDigits(plus ? text.slice(1) : text, 10, s);
  }
  return __bigintDigits(text.charAt(2) === "-" ? "" : text.slice(2), radix, s);
}

/**
 * Converts an integer `number` or decimal `string` into a `bigint` value.
 *
 * @remarks
 * `BigInt` is called as a conversion function (not with `new`). Numeric inputs
 * must be finite whole numbers; fractional numbers, `NaN`, and `±Infinity`
 * throw a `RangeError`. String inputs must consist of base-10 ASCII digits with
 * an optional leading `-` sign; empty strings, whitespace, or non-digit
 * characters throw a `SyntaxError`.
 *
 * Companion static utilities available on `BigInt`:
 * - `BigInt.asUintN(bits, value)` — wraps `value` modulo `2^bits` into an
 *   unsigned integer in `[0, 2^bits - 1]`. Throws `RangeError` if `bits` is
 *   negative, non-integer, non-finite, or exceeds `Number.MAX_SAFE_INTEGER`.
 * - `BigInt.asIntN(bits, value)` — wraps `value` into a two's-complement signed
 *   integer in `[-2^(bits - 1), 2^(bits - 1) - 1]` (or `0n` when `bits === 0`).
 *
 * Instance formatting:
 * - `value.toString(radix?)` — formats the `bigint` in any integer base from
 *   `2` to `36` (default `10`), throwing `RangeError` if `radix` is out of
 *   range.
 *
 * @param x - An integer number or an optionally signed base-10 digit string.
 * @returns The corresponding arbitrary-precision `bigint`.
 * @throws {RangeError} If `x` is a non-integer, `NaN`, or infinite `number`.
 * @throws {SyntaxError} If `x` is a `string` that cannot be parsed as a decimal integer.
 *
 * @example
 * Constructing `bigint` values from numbers and strings:
 * ```ts
 * const n = BigInt(100);
 * const huge = BigInt("-123456789012345678901234567890");
 * console.log((huge + n).toString()); // "-123456789012345678901234567790"
 * ```
 *
 * @example
 * Formatting in binary, hexadecimal, and base-36:
 * ```ts
 * const v = BigInt(255);
 * console.log(v.toString(2));  // "11111111"
 * console.log(v.toString(16)); // "ff"
 * console.log(v.toString(36)); // "73"
 * ```
 *
 * @example
 * Clamping values to fixed bit widths with `BigInt.asIntN` and `BigInt.asUintN`:
 * ```ts
 * const maxI64 = BigInt("9223372036854775807");
 * const wrappedSigned = BigInt.asIntN(64, maxI64 + BigInt(1));
 * console.log(wrappedSigned.toString()); // "-9223372036854775808"
 *
 * const unsigned8 = BigInt.asUintN(8, BigInt(-1));
 * console.log(unsigned8.toString()); // "255"
 * ```
 */
function BigInt(x: number | string | boolean | __bigint): __bigint {
  if (typeof x === "number") {
    return __bigintNumber(x);
  }
  if (typeof x === "string") {
    return __bigintText(x);
  }
  return typeof x === "bigint" ? x : __bigintNumber(x ? 1 : 0);
}

/** `BigInt(x)` of a number. */
function __bigintNumber(x: number): __bigint {
  const small = i64(x);
  // (Of a greater one, a fraction or NaN something else is left.)
  if (f64(small) === x && x < 9007199254740992 && x > -9007199254740992) {
    return new __bigint(small, null);
  }
  if (x % 1 !== 0 || x - x !== 0) {
    throw new RangeError("The number " + x + " cannot be converted to a BigInt because it is not an integer");
  }
  const big: u8[] = [];
  return __bigResult(__bigFromNumber(x, big), big);
}

/** The order of `a` and `b` as numbers: below, above or `0` (`NaN`: none). */
function __bigintCompare(a: __bigint, b: number): number {
  if (b - b !== 0) {
    return b > 0 ? -1 : b < 0 ? 1 : NaN;
  }
  const whole = Math.trunc(b);
  const order = a.cmp(BigInt(whole));
  return order !== 0 ? order : whole - b;
}

/** `BigInt(value)`, where `BigInt` is a value. */
function __builtin_BigInt(value: any): any {
  return BigInt(value);
}

/** The static functions of {@link BigInt}. */
namespace BigInt {
  /** Wraps `x` to an unsigned `bits`-bit integer. */
  export function asUintN(bits: number, x: __bigint): __bigint {
    return __bigint.asUintN(bits, x);
  }
  /** Wraps `x` to a signed `bits`-bit integer. */
  export function asIntN(bits: number, x: __bigint): __bigint {
    return __bigint.asIntN(bits, x);
  }
}
