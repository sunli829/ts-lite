/**
 * Runtime type-checking predicates for built-in JavaScript and ts-lite values.
 *
 * Mirrors Node.js `util/types` and delegates to {@link types} from `util`.
 *
 * @example
 * ```ts
 * import { isDate, isMap, isBuffer } from "util/types";
 *
 * isDate(new Date()); // true
 * isMap(new Map());   // true
 * ```
 *
 * @module
 */
import { types } from "util";

/**
 * Returns `true` if `v` is an `Array` (delegates to `Array.isArray`).
 *
 * @param v - Value to test.
 * @returns `true` when `v` is an array; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isArray } from "util/types";
 *
 * isArray([1, 2, 3]); // true
 * isArray("abc");     // false
 * ```
 */
export function isArray(v: unknown): boolean {
  return types.isArray(v);
}
/**
 * Returns `true` if `v` is a `Date` instance (including invalid `Date`
 * instances such as `new Date(NaN)`).
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Date`; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isDate } from "util/types";
 *
 * isDate(new Date());          // true
 * isDate(Date.now());          // false
 * ```
 */
export function isDate(v: unknown): boolean {
  return types.isDate(v);
}
/**
 * Returns `true` if `v` is a `RegExp` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `RegExp`; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isRegExp } from "util/types";
 *
 * isRegExp(/^foo/i); // true
 * isRegExp("^foo");  // false
 * ```
 */
export function isRegExp(v: unknown): boolean {
  return types.isRegExp(v);
}
/**
 * Returns `true` if `v` is a `Map` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Map`; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isMap } from "util/types";
 *
 * isMap(new Map()); // true
 * isMap({});        // false
 * ```
 */
export function isMap(v: unknown): boolean {
  return types.isMap(v);
}
/**
 * Returns `true` if `v` is a `Set` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Set`; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isSet } from "util/types";
 *
 * isSet(new Set([1, 2])); // true
 * isSet([1, 2]);          // false
 * ```
 */
export function isSet(v: unknown): boolean {
  return types.isSet(v);
}
/**
 * Returns `true` if `v` is a native `Promise` instance.
 *
 * Returns `false` for plain objects that merely define a `.then` method.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Promise`; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isPromise } from "util/types";
 *
 * isPromise(Promise.resolve(1)); // true
 * isPromise({ then() {} });      // false
 * ```
 */
export function isPromise(v: unknown): boolean {
  return types.isPromise(v);
}
/**
 * Returns `true` if `v` is an `Error` instance, including built-in subclasses
 * such as `TypeError`, `RangeError`, and `SyntaxError`.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is an `Error`; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isNativeError } from "util/types";
 *
 * isNativeError(new Error("boom"));      // true
 * isNativeError(new TypeError("bad"));   // true
 * isNativeError({ message: "not err" }); // false
 * ```
 */
export function isNativeError(v: unknown): boolean {
  return types.isNativeError(v);
}
/**
 * Returns `true` if `v` is a `Buffer` instance from `buffer`.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Buffer`; otherwise `false`.
 *
 * @example
 * ```ts
 * import { Buffer } from "buffer";
 * import { isBuffer } from "util/types";
 *
 * isBuffer(Buffer.from("hello")); // true
 * isBuffer("hello");              // false
 * ```
 */
export function isBuffer(v: unknown): boolean {
  return types.isBuffer(v);
}

/** Default export exposing the {@link types} helper object. */
export default types;
