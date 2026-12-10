// Arbitrary-precision integers (M6.3). Compiled only into programs that
// mention `bigint` / `BigInt` or a __bigint literal; the checker maps the
// `bigint` type and its operators to this class.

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
  neg(): __bigint {
    return new __bigint(-this.sign, this.digits);
  }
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
  sub(o: __bigint): __bigint {
    return this.add(o.neg());
  }
  mul(o: __bigint): __bigint {
    return new __bigint(this.sign * o.sign, __biMulMag(this.digits, o.digits));
  }
  /** Truncating division, as in JavaScript. */
  div(o: __bigint): __bigint {
    if (o.sign === 0) {
      throw new RangeError("Division by zero");
    }
    const qr = __biDivMod(this.digits, o.digits);
    return new __bigint(this.sign * o.sign, qr[0]);
  }
  /** The remainder takes the sign of the dividend. */
  mod(o: __bigint): __bigint {
    if (o.sign === 0) {
      throw new RangeError("Division by zero");
    }
    const qr = __biDivMod(this.digits, o.digits);
    return new __bigint(this.sign, qr[1]);
  }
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
  shl(o: __bigint): __bigint {
    if (o.sign < 0) {
      return this.shr(o.neg());
    }
    return this.mul(new __bigint(1, [2]).pow(o));
  }
  /** Shifting right rounds toward negative infinity. */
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
  cmp(o: __bigint): i32 {
    if (this.sign !== o.sign) {
      return this.sign < o.sign ? -1 : 1;
    }
    const c = __biCmpMag(this.digits, o.digits);
    return this.sign < 0 ? -c : c;
  }
  eq(o: __bigint): boolean {
    return this.cmp(o) === 0;
  }
  toNumber(): number {
    let x = 0;
    for (let i = this.digits.length - 1; i >= 0; i--) {
      x = x * __BI_BASE + this.digits[i];
    }
    return this.sign < 0 ? -x : x;
  }
  toString(): string {
    if (this.sign === 0) {
      return "0";
    }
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

/** `BigInt(x)`: from an integer `number` or a decimal string. */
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
