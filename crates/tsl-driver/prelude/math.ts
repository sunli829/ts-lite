/**
 * The `Math` object: mathematical constants and functions on `number`.
 *
 * @remarks
 * Each function is a native primitive (`native:math`, bound with
 * `HostSig::prim`): a call compiles to a single instruction or a direct
 * `libm` call, not a host call.
 *
 * @example
 * ```ts
 * console.log(Math.sqrt(2), Math.max(1, 5, 3), Math.PI);
 * ```
 *
 * @module
 */

import {
  sqrt as __math_sqrt,
  floor as __math_floor,
  ceil as __math_ceil,
  trunc as __math_trunc,
  abs as __math_abs,
  round as __math_round,
  sign as __math_sign,
  sin as __math_sin,
  cos as __math_cos,
  tan as __math_tan,
  asin as __math_asin,
  acos as __math_acos,
  atan as __math_atan,
  sinh as __math_sinh,
  cosh as __math_cosh,
  tanh as __math_tanh,
  asinh as __math_asinh,
  acosh as __math_acosh,
  atanh as __math_atanh,
  exp as __math_exp,
  expm1 as __math_expm1,
  log as __math_log,
  log2 as __math_log2,
  log10 as __math_log10,
  log1p as __math_log1p,
  cbrt as __math_cbrt,
  fround as __math_fround,
  atan2 as __math_atan2,
  pow as __math_pow,
  random as __math_random,
  min as __math_min,
  max as __math_max,
  hypot as __math_hypot,
} from "native:math";

namespace Math {
  /** Euler's number `e`. */
  export const E = 2.718281828459045;
  /** The natural logarithm of 10. */
  export const LN10 = 2.302585092994046;
  /** The natural logarithm of 2. */
  export const LN2 = 0.6931471805599453;
  /** The base-2 logarithm of `e`. */
  export const LOG2E = 1.4426950408889634;
  /** The base-10 logarithm of `e`. */
  export const LOG10E = 0.4342944819032518;
  /** The ratio of a circle's circumference to its diameter. */
  export const PI = 3.141592653589793;
  /** The square root of 1/2. */
  export const SQRT1_2 = 0.7071067811865476;
  /** The square root of 2. */
  export const SQRT2 = 1.4142135623730951;

  /** The square root of `x`. */
  export function sqrt(x: number): number {
    return __math_sqrt(x);
  }

  /** The greatest integer less than or equal to `x`. */
  export function floor(x: number): number {
    return __math_floor(x);
  }

  /** The smallest integer greater than or equal to `x`. */
  export function ceil(x: number): number {
    return __math_ceil(x);
  }

  /** The integer part of `x` (fractional digits removed). */
  export function trunc(x: number): number {
    return __math_trunc(x);
  }

  /** The absolute value of `x`. */
  export function abs(x: number): number {
    return __math_abs(x);
  }

  /** `x` rounded to the nearest integer (halves round up). */
  export function round(x: number): number {
    return __math_round(x);
  }

  /** The sign of `x`: `1`, `-1`, `0`, `-0` or `NaN`. */
  export function sign(x: number): number {
    return __math_sign(x);
  }

  /** The sine of `x` (radians). */
  export function sin(x: number): number {
    return __math_sin(x);
  }

  /** The cosine of `x` (radians). */
  export function cos(x: number): number {
    return __math_cos(x);
  }

  /** The tangent of `x` (radians). */
  export function tan(x: number): number {
    return __math_tan(x);
  }

  /** The arcsine of `x`, in radians. */
  export function asin(x: number): number {
    return __math_asin(x);
  }

  /** The arccosine of `x`, in radians. */
  export function acos(x: number): number {
    return __math_acos(x);
  }

  /** The arctangent of `x`, in radians. */
  export function atan(x: number): number {
    return __math_atan(x);
  }

  /** The hyperbolic sine of `x`. */
  export function sinh(x: number): number {
    return __math_sinh(x);
  }

  /** The hyperbolic cosine of `x`. */
  export function cosh(x: number): number {
    return __math_cosh(x);
  }

  /** The hyperbolic tangent of `x`. */
  export function tanh(x: number): number {
    return __math_tanh(x);
  }

  /** The inverse hyperbolic sine of `x`. */
  export function asinh(x: number): number {
    return __math_asinh(x);
  }

  /** The inverse hyperbolic cosine of `x`. */
  export function acosh(x: number): number {
    return __math_acosh(x);
  }

  /** The inverse hyperbolic tangent of `x`. */
  export function atanh(x: number): number {
    return __math_atanh(x);
  }

  /** `e` raised to the power `x`. */
  export function exp(x: number): number {
    return __math_exp(x);
  }

  /** `e ** x - 1`, accurate for small `x`. */
  export function expm1(x: number): number {
    return __math_expm1(x);
  }

  /** The natural logarithm of `x`. */
  export function log(x: number): number {
    return __math_log(x);
  }

  /** The base-2 logarithm of `x`. */
  export function log2(x: number): number {
    return __math_log2(x);
  }

  /** The base-10 logarithm of `x`. */
  export function log10(x: number): number {
    return __math_log10(x);
  }

  /** `log(1 + x)`, accurate for small `x`. */
  export function log1p(x: number): number {
    return __math_log1p(x);
  }

  /** The cube root of `x`. */
  export function cbrt(x: number): number {
    return __math_cbrt(x);
  }

  /** The 32-bit integer product of `a` and `b` (as C's `int32_t` multiplication). */
  export function imul(a: number, b: number): number {
    const ah = (a >>> 16) & 0xffff;
    const al = a & 0xffff;
    const bh = (b >>> 16) & 0xffff;
    const bl = b & 0xffff;
    return (al * bl + (((ah * bl + al * bh) << 16) >>> 0)) | 0;
  }

  /** The number of leading zero bits of `x` as a 32-bit unsigned integer. */
  export function clz32(x: number): number {
    let v = x >>> 0;
    if (v === 0) {
      return 32;
    }
    let n = 0;
    while (v < 0x80000000) {
      v = v * 2;
      n++;
    }
    return n;
  }

  /** `x` rounded to the nearest 32-bit float. */
  export function fround(x: number): number {
    return __math_fround(x);
  }

  /** The angle (radians) from the x axis to the point `(x, y)`. */
  export function atan2(y: number, x: number): number {
    return __math_atan2(y, x);
  }

  /** `x` raised to the power `y`. */
  export function pow(x: number, y: number): number {
    return __math_pow(x, y);
  }

  /** A pseudo-random number in `[0, 1)`. */
  export function random(): number {
    return __math_random();
  }

  /** The smallest of `values` (`Infinity` for none, `NaN` if any is). */
  export function min(...values: number[]): number {
    let r = Infinity;
    for (const v of values) {
      r = __math_min(r, v);
    }
    return r;
  }

  /** The largest of `values` (`-Infinity` for none, `NaN` if any is). */
  export function max(...values: number[]): number {
    let r = -Infinity;
    for (const v of values) {
      r = __math_max(r, v);
    }
    return r;
  }

  /** The square root of the sum of squares of `values`. */
  export function hypot(...values: number[]): number {
    let r = 0;
    for (const v of values) {
      r = __math_hypot(r, v);
    }
    return r;
  }
}
