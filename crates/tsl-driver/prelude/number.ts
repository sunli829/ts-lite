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
  toString as __number_toString,
  toFixed as __number_toFixed,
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

/** The number in base `radix` (2 to 36; `RangeError` otherwise). */
Number.prototype.toString = function (this: number, radix: number = 10): string {
  return __number_toString(this, radix);
};

/** The number with `fractionDigits` digits after the point (0 to 100). */
Number.prototype.toFixed = function (this: number, fractionDigits: number = 0): string {
  return __number_toFixed(this, fractionDigits);
};

/**
 * The number formatted for people, always as `en-US` does (`locales` is
 * accepted but not used): digits grouped by thousands with `,`, at most
 * `maximumFractionDigits` (3) and at least `minimumFractionDigits` (0)
 * digits after the point.
 */
Number.prototype.toLocaleString = function (
  this: number,
  locales?: string | readonly string[],
  options?: { minimumFractionDigits?: number; maximumFractionDigits?: number },
): string {
  if (this !== this) {
    return "NaN";
  }
  if (this === Infinity || this === -Infinity) {
    return this < 0 ? "-∞" : "∞";
  }
  const min = options?.minimumFractionDigits ?? 0;
  const max = Math.max(options?.maximumFractionDigits ?? Math.max(3, min), min);
  const text = Math.abs(this).toFixed(max);
  const dot = text.indexOf(".");
  let int = dot < 0 ? text : text.slice(0, dot);
  let frac = dot < 0 ? "" : text.slice(dot + 1);
  while (frac.length > min && frac.endsWith("0")) {
    frac = frac.slice(0, frac.length - 1);
  }
  let grouped = "";
  while (int.length > 3) {
    grouped = "," + int.slice(int.length - 3) + grouped;
    int = int.slice(0, int.length - 3);
  }
  grouped = int + grouped;
  const sign = this < 0 ? "-" : "";
  return sign + grouped + (frac.length > 0 ? "." + frac : "");
};

/** The number itself. */
Number.prototype.valueOf = function (this: number): number {
  return this;
};

/** `"true"` or `"false"`. */
Boolean.prototype.toString = function (this: boolean): string {
  return this ? "true" : "false";
};

/** The boolean itself. */
Boolean.prototype.valueOf = function (this: boolean): boolean {
  return this;
};
