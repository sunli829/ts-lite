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

/** Digits are in base 10^7 (products of two digits stay exact in `number`). */
const __BI_BASE: number = 10000000;

function __biTrim(d: number[]): number[] {
  while (d.length > 0 && d[d.length - 1] === 0) {
    d.pop();
  }
  return d;
}

function __biCmpMag(a: number[], b: number[]): i32 {
  if (a.length !== b.length) {
    return a.length < b.length ? -1 : 1;
  }
  for (let i = a.length - 1; i >= 0; i--) {
    if (a[i] !== b[i]) {
      return a[i] < b[i] ? -1 : 1;
    }
  }
  return 0;
}

function __biAddMag(a: number[], b: number[]): number[] {
  const out: number[] = [];
  let carry = 0;
  const n = a.length > b.length ? a.length : b.length;
  for (let i = 0; i < n; i++) {
    let s = carry;
    if (i < a.length) {
      s += a[i];
    }
    if (i < b.length) {
      s += b[i];
    }
    if (s >= __BI_BASE) {
      out.push(s - __BI_BASE);
      carry = 1;
    } else {
      out.push(s);
      carry = 0;
    }
  }
  if (carry > 0) {
    out.push(carry);
  }
  return out;
}

/** `a - b` for `a >= b`. */
function __biSubMag(a: number[], b: number[]): number[] {
  const out: number[] = [];
  let borrow = 0;
  for (let i = 0; i < a.length; i++) {
    let s = a[i] - borrow;
    if (i < b.length) {
      s -= b[i];
    }
    if (s < 0) {
      out.push(s + __BI_BASE);
      borrow = 1;
    } else {
      out.push(s);
      borrow = 0;
    }
  }
  return __biTrim(out);
}

function __biMulMag(a: number[], b: number[]): number[] {
  if (a.length === 0 || b.length === 0) {
    return [];
  }
  const out: number[] = [];
  for (let i = 0; i < a.length + b.length; i++) {
    out.push(0);
  }
  for (let i = 0; i < a.length; i++) {
    let carry = 0;
    const x = a[i];
    for (let j = 0; j < b.length; j++) {
      const t = out[i + j] + x * b[j] + carry;
      carry = f64(i64(t / __BI_BASE));
      out[i + j] = t - carry * __BI_BASE;
    }
    let k = i + b.length;
    while (carry > 0) {
      const t = out[k] + carry;
      carry = f64(i64(t / __BI_BASE));
      out[k] = t - carry * __BI_BASE;
      k++;
    }
  }
  return __biTrim(out);
}

function __biMulSmall(a: number[], m: number): number[] {
  const out: number[] = [];
  let carry = 0;
  for (let i = 0; i < a.length; i++) {
    const t = a[i] * m + carry;
    carry = f64(i64(t / __BI_BASE));
    out.push(t - carry * __BI_BASE);
  }
  while (carry > 0) {
    const c = f64(i64(carry / __BI_BASE));
    out.push(carry - c * __BI_BASE);
    carry = c;
  }
  return __biTrim(out);
}

/** Quotient and remainder of magnitudes (`b` non-empty). */
function __biDivMod(a: number[], b: number[]): [number[], number[]] {
  const q: number[] = [];
  for (let i = 0; i < a.length; i++) {
    q.push(0);
  }
  let r: number[] = [];
  for (let i = a.length - 1; i >= 0; i--) {
    // r = r * BASE + a[i]
    const shifted: number[] = [a[i]];
    for (const d of r) {
      shifted.push(d);
    }
    r = __biTrim(shifted);
    // The largest digit d with b * d <= r.
    let lo = 0;
    let hi = __BI_BASE - 1;
    while (lo < hi) {
      const mid = f64(i64((lo + hi + 1) / 2));
      if (__biCmpMag(__biMulSmall(b, mid), r) <= 0) {
        lo = mid;
      } else {
        hi = mid - 1;
      }
    }
    q[i] = lo;
    if (lo > 0) {
      r = __biSubMag(r, __biMulSmall(b, lo));
    }
  }
  return [__biTrim(q), r];
}

class __bigint {
  /** -1, 0 or 1. */
  readonly sign: i32;
  /** The magnitude, least significant digit first, without leading zeros. */
  readonly digits: number[];
  constructor(sign: i32, digits: number[]) {
    this.digits = __biTrim(digits);
    this.sign = this.digits.length === 0 ? 0 : sign;
  }
  @__operator("-")
  neg(): __bigint {
    return new __bigint(-this.sign, this.digits);
  }
  @__operator("+")
  add(o: __bigint): __bigint {
    if (this.sign === 0) {
      return o;
    }
    if (o.sign === 0) {
      return this;
    }
    if (this.sign === o.sign) {
      return new __bigint(this.sign, __biAddMag(this.digits, o.digits));
    }
    const c = __biCmpMag(this.digits, o.digits);
    if (c === 0) {
      return new __bigint(0, []);
    }
    return c > 0
      ? new __bigint(this.sign, __biSubMag(this.digits, o.digits))
      : new __bigint(o.sign, __biSubMag(o.digits, this.digits));
  }
  @__operator("-")
  sub(o: __bigint): __bigint {
    return this.add(o.neg());
  }
  @__operator("*")
  mul(o: __bigint): __bigint {
    return new __bigint(this.sign * o.sign, __biMulMag(this.digits, o.digits));
  }
  /** Truncating division, as in JavaScript. */
  @__operator("/")
  div(o: __bigint): __bigint {
    if (o.sign === 0) {
      throw new RangeError("Division by zero");
    }
    const qr = __biDivMod(this.digits, o.digits);
    return new __bigint(this.sign * o.sign, qr[0]);
  }
  /** The remainder takes the sign of the dividend. */
  @__operator("%")
  mod(o: __bigint): __bigint {
    if (o.sign === 0) {
      throw new RangeError("Division by zero");
    }
    const qr = __biDivMod(this.digits, o.digits);
    return new __bigint(this.sign, qr[1]);
  }
  @__operator("**")
  pow(o: __bigint): __bigint {
    if (o.sign < 0) {
      throw new RangeError("Exponent must be non-negative");
    }
    let e = o.toNumber();
    let base: __bigint = this;
    let result = new __bigint(1, [1]);
    while (e > 0) {
      if (e % 2 === 1) {
        result = result.mul(base);
      }
      e = f64(i64(e / 2));
      if (e > 0) {
        base = base.mul(base);
      }
    }
    return result;
  }
  @__operator("<<")
  shl(o: __bigint): __bigint {
    if (o.sign < 0) {
      return this.shr(o.neg());
    }
    return this.mul(new __bigint(1, [2]).pow(o));
  }
  /** Shifting right rounds toward negative infinity. */
  @__operator(">>")
  shr(o: __bigint): __bigint {
    if (o.sign < 0) {
      return this.shl(o.neg());
    }
    const p = new __bigint(1, [2]).pow(o);
    const qr = __biDivMod(this.digits, p.digits);
    const q = new __bigint(this.sign, qr[0]);
    if (this.sign < 0 && qr[1].length > 0) {
      return q.sub(new __bigint(1, [1]));
    }
    return q;
  }
  @__operator("<=>")
  cmp(o: __bigint): i32 {
    if (this.sign !== o.sign) {
      return this.sign < o.sign ? -1 : 1;
    }
    const c = __biCmpMag(this.digits, o.digits);
    return this.sign < 0 ? -c : c;
  }
  @__operator("==")
  eq(o: __bigint): boolean {
    return this.cmp(o) === 0;
  }
  @__operator("~")
  bitNot(): __bigint {
    return this.add(new __bigint(1, [1])).neg();
  }
  @__operator("&")
  bitAnd(o: __bigint): __bigint {
    return __biBitOp(this, o, 0);
  }
  @__operator("|")
  bitOr(o: __bigint): __bigint {
    return __biBitOp(this, o, 1);
  }
  @__operator("^")
  bitXor(o: __bigint): __bigint {
    return __biBitOp(this, o, 2);
  }
  @__operator("++")
  inc(): __bigint {
    return this.add(new __bigint(1, [1]));
  }
  @__operator("--")
  dec(): __bigint {
    return this.sub(new __bigint(1, [1]));
  }
  toNumber(): number {
    let x = 0;
    for (let i = this.digits.length - 1; i >= 0; i--) {
      x = x * __BI_BASE + this.digits[i];
    }
    return this.sign < 0 ? -x : x;
  }
  toString(radix?: number): string {
    const r = radix === undefined ? 10 : Math.trunc(radix);
    if (r < 2 || r > 36 || r !== r) {
      throw new RangeError("toString() radix must be between 2 and 36");
    }
    if (this.sign === 0) {
      return "0";
    }
    if (r === 10) {
      let s = this.sign < 0 ? "-" : "";
      s += "" + this.digits[this.digits.length - 1];
      for (let i = this.digits.length - 2; i >= 0; i--) {
        let part = "" + this.digits[i];
        while (part.length < 7) {
          part = "0" + part;
        }
        s += part;
      }
      return s;
    }
    const chars = "0123456789abcdefghijklmnopqrstuvwxyz";
    const base = new __bigint(1, [r]);
    let mag = new __bigint(1, this.digits);
    const rev: string[] = [];
    while (mag.sign !== 0) {
      const qr = __biDivMod(mag.digits, base.digits);
      const rem = qr[1].length > 0 ? qr[1][0] : 0;
      rev.push(chars[i32(rem)]);
      mag = new __bigint(1, qr[0]);
    }
    let out = this.sign < 0 ? "-" : "";
    for (let i = rev.length - 1; i >= 0; i--) {
      out += rev[i];
    }
    return out;
  }

  /** `BigInt.asUintN(bits, x)`: wraps `x` to an unsigned `bits`-bit integer. */
  static asUintN(bits: number, x: __bigint): __bigint {
    if (bits < 0 || bits > 9007199254740991 || bits % 1 !== 0 || bits - bits !== 0) {
      throw new RangeError("Invalid value: not convertible to a non-negative integer");
    }
    if (bits === 0) {
      return new __bigint(0, []);
    }
    const one = new __bigint(1, [1]);
    const mod = one.shl(BigInt(bits));
    return x.bitAnd(mod.sub(one));
  }

  /** `BigInt.asIntN(bits, x)`: wraps `x` to a signed `bits`-bit integer. */
  static asIntN(bits: number, x: __bigint): __bigint {
    const u = __bigint.asUintN(bits, x);
    if (bits === 0) {
      return u;
    }
    const one = new __bigint(1, [1]);
    const half = one.shl(BigInt(bits - 1));
    if (u.cmp(half) >= 0) {
      return u.sub(one.shl(BigInt(bits)));
    }
    return u;
  }
}

/** Converts a non-negative `__bigint` to little-endian 24-bit limbs. */
function __biToLimbs(digits: number[]): i32[] {
  const limbs: i32[] = [];
  let cur = digits;
  const base24 = [6777216, 1]; // 16777216 = 2^24 in base 10^7
  while (cur.length > 0) {
    const qr = __biDivMod(cur, base24);
    let rem: i32 = 0;
    if (qr[1].length > 0) {
      rem = i32(qr[1][0]);
      if (qr[1].length > 1) {
        rem = rem + i32(qr[1][1]) * i32(10000000);
      }
    }
    limbs.push(rem);
    cur = qr[0];
  }
  return limbs;
}

/** Converts little-endian 24-bit limbs back to a non-negative `__bigint`. */
function __biFromLimbs(limbs: i32[]): __bigint {
  const base = new __bigint(1, [6777216, 1]);
  let acc = new __bigint(0, []);
  for (let i = limbs.length - 1; i >= 0; i--) {
    acc = acc.mul(base);
    const v = limbs[i];
    if (v !== 0) {
      const lo = f64(v % i32(10000000));
      const hi = f64(v / i32(10000000));
      const limbBi = hi > 0 ? new __bigint(1, [lo, hi]) : new __bigint(1, [lo]);
      acc = acc.add(limbBi);
    }
  }
  return acc;
}

/** Converts signed `__bigint` into two's-complement 24-bit limbs of length `n`. */
function __biTwos(x: __bigint, n: i32): i32[] {
  const mask: i32 = 16777215; // 2^24 - 1
  if (x.sign >= 0) {
    const limbs = __biToLimbs(x.digits);
    while (limbs.length < n) {
      limbs.push(0);
    }
    return limbs;
  }
  // Two's complement of `-m`: `(~m) + 1`, sign-extended with `mask`.
  const limbs = __biToLimbs(x.digits);
  const out: i32[] = [];
  let carry: i32 = 1;
  for (let i: i32 = 0; i < n; i++) {
    const v = i < limbs.length ? limbs[i] : 0;
    const inv = (v ^ mask) + carry;
    out.push(inv & mask);
    carry = inv >> 24;
  }
  return out;
}

/** Bitwise op on two `__bigint` values: 0 = &, 1 = |, 2 = ^. */
function __biBitOp(a: __bigint, b: __bigint, op: i32): __bigint {
  const la = __biToLimbs(a.digits);
  const lb = __biToLimbs(b.digits);
  const n: i32 = (la.length > lb.length ? la.length : lb.length) + 1;
  const ta = __biTwos(a, n);
  const tb = __biTwos(b, n);
  const sa: i32 = a.sign < 0 ? 1 : 0;
  const sb: i32 = b.sign < 0 ? 1 : 0;
  const neg =
    op === 0 ? (sa & sb) === 1 : op === 1 ? (sa | sb) === 1 : (sa ^ sb) === 1;
  const mask: i32 = 16777215;
  const res: i32[] = [];
  for (let i: i32 = 0; i < n; i++) {
    let v: i32 = 0;
    if (op === 0) {
      v = ta[i] & tb[i];
    } else if (op === 1) {
      v = ta[i] | tb[i];
    } else {
      v = ta[i] ^ tb[i];
    }
    res.push(v & mask);
  }
  if (!neg) {
    return __biFromLimbs(res);
  }
  // Convert negative two's complement back to magnitude: `(~res) + 1`.
  const mag: i32[] = [];
  let carry: i32 = 1;
  for (let i: i32 = 0; i < n; i++) {
    const inv = (res[i] ^ mask) + carry;
    mag.push(inv & mask);
    carry = inv >> 24;
  }
  if (carry > 0) {
    mag.push(carry);
  }
  return __biFromLimbs(mag).neg();
}

function __biSyntax(s: string): Error {
  const e = new Error("Cannot convert " + s + " to a BigInt");
  e.name = "SyntaxError";
  return e;
}

/** A __bigint literal: decimal digits, optionally negative. */
function __bigintLit(s: string): __bigint {
  let start: i32 = 0;
  let sign: i32 = 1;
  if (s.length > 0 && s.charCodeAt(0) === 45) {
    sign = -1;
    start = 1;
  }
  if (s.length === start) {
    throw __biSyntax(s);
  }
  const digits: number[] = [];
  let end = s.length;
  while (end > start) {
    const from = end - 7 > start ? end - 7 : start;
    let d = 0;
    for (let i = from; i < end; i++) {
      const c = s.charCodeAt(i);
      if (c < 48 || c > 57) {
        throw __biSyntax(s);
      }
      d = d * 10 + (c - 48);
    }
    digits.push(d);
    end = from;
  }
  return new __bigint(sign, digits);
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
function BigInt(x: number | string): __bigint {
  if (typeof x === "string") {
    return __bigintLit(x);
  }
  let n = x;
  // Not an integer, NaN or infinite.
  if (n % 1 !== 0 || n - n !== 0) {
    throw new RangeError("The number " + n + " cannot be converted to a BigInt because it is not an integer");
  }
  const sign: i32 = n < 0 ? -1 : 1;
  if (n < 0) {
    n = -n;
  }
  const digits: number[] = [];
  while (n > 0) {
    const d = n % __BI_BASE;
    digits.push(d);
    n = (n - d) / __BI_BASE;
  }
  return new __bigint(sign, digits);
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
