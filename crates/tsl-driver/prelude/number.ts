/**
 * `Number`, `Boolean`, the global number functions (`isNaN`, `isFinite`,
 * `parseInt`, `parseFloat`) and `performance.now`.
 *
 * @remarks
 * `Number(x)` is the conversion `f64(x)` and `Boolean(x)` is `!!x`, compiled
 * for the argument's type. `parseInt`, `parseFloat` and `performance.now`
 * are native primitives (`native:number`).
 *
 * @example
 * ```ts
 * console.log(Number("42"), Number.isInteger(4.0), parseInt("ff", 16));
 * ```
 *
 * @module
 */

import {
  parseInt as __number_parseInt,
  parseFloat as __number_parseFloat,
  now as __number_now,
} from "native:number";

/** `value` converted to a `number` (`NaN` when it is not numeric). */
function Number<T>(value: T): number {
  return f64(value);
}

namespace Number {
  /** The largest integer `n` such that `n` and `n + 1` are exact numbers. */
  export const MAX_SAFE_INTEGER = 9007199254740991;
  /** The smallest integer `n` such that `n` and `n - 1` are exact numbers. */
  export const MIN_SAFE_INTEGER = -9007199254740991;
  /** The difference between 1 and the next larger number. */
  export const EPSILON = 2.220446049250313e-16;
  /** The largest finite number. */
  export const MAX_VALUE = 1.7976931348623157e308;
  /** The smallest positive number. */
  export const MIN_VALUE = 5e-324;
  /** Positive infinity. */
  export const POSITIVE_INFINITY = Infinity;
  /** Negative infinity. */
  export const NEGATIVE_INFINITY = -Infinity;
  /** Not a number. */
  export const NaN = 0 / 0;

  /** Whether `number` is the number `NaN` (no conversion). */
  export function isNaN<T>(number: T): boolean {
    return typeof number === "number" && number !== number;
  }

  /** Whether `number` is a finite number (no conversion). */
  export function isFinite<T>(number: T): boolean {
    return typeof number === "number" && number - number === 0;
  }

  /** Whether `number` is a finite number without a fractional part. */
  export function isInteger<T>(number: T): boolean {
    return typeof number === "number" && number - number === 0 && Math.trunc(number) === number;
  }

  /** Whether `number` is an integer that is a safe integer. */
  export function isSafeInteger<T>(number: T): boolean {
    return (
      typeof number === "number" &&
      number - number === 0 &&
      Math.trunc(number) === number &&
      Math.abs(number) <= 9007199254740991
    );
  }

  /** The same as the global `parseFloat`. */
  export function parseFloat(string: string): number {
    return __number_parseFloat(string);
  }

  /** The same as the global `parseInt`. */
  export function parseInt(string: string, radix?: number): number {
    return __number_parseInt(string, radix === undefined ? 0 : radix);
  }
}

/** Whether `number` is `NaN`. */
function isNaN(number: number): boolean {
  return number !== number;
}

/** Whether `number` is finite (not `NaN` or infinite). */
function isFinite(number: number): boolean {
  return number - number === 0;
}

/**
 * The integer at the start of `string` (after white space) in base `radix`
 * (2 to 36; 10, or 16 for a `0x` prefix, when `radix` is omitted or 0), or
 * `NaN`.
 */
function parseInt(string: string, radix?: number): number {
  return __number_parseInt(string, radix === undefined ? 0 : radix);
}

/** The number at the start of `string` (after white space), or `NaN`. */
function parseFloat(string: string): number {
  return __number_parseFloat(string);
}

/** `value` converted to a `boolean` (whether it is truthy). */
function Boolean<T>(value: T): boolean {
  return !!value;
}

namespace performance {
  /** Milliseconds since the program started, with sub-millisecond precision. */
  export function now(): number {
    return __number_now();
  }
}
