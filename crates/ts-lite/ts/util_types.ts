/**
 * Runtime type-checking predicates for built-in JavaScript and ts-lite values.
 *
 * Mirrors Node.js `util/types` and delegates to {@link types} from `tsl:util`.
 *
 * @example
 * ```ts
 * import { isDate, isMap, isBuffer } from "tsl:util/types";
 *
 * isDate(new Date()); // true
 * isMap(new Map());   // true
 * ```
 *
 * @module
 */
import { types } from "tsl:util";

/**
 * Returns `true` if `v` is an `Array`.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is an array; otherwise `false`.
 */
export function isArray(v: any): boolean {
  return types.isArray(v);
}
/**
 * Returns `true` if `v` is a `Date` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Date`; otherwise `false`.
 */
export function isDate(v: any): boolean {
  return types.isDate(v);
}
/**
 * Returns `true` if `v` is a `RegExp` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `RegExp`; otherwise `false`.
 */
export function isRegExp(v: any): boolean {
  return types.isRegExp(v);
}
/**
 * Returns `true` if `v` is a `Map` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Map`; otherwise `false`.
 */
export function isMap(v: any): boolean {
  return types.isMap(v);
}
/**
 * Returns `true` if `v` is a `Set` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Set`; otherwise `false`.
 */
export function isSet(v: any): boolean {
  return types.isSet(v);
}
/**
 * Returns `true` if `v` is a `Promise` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Promise`; otherwise `false`.
 */
export function isPromise(v: any): boolean {
  return types.isPromise(v);
}
/**
 * Returns `true` if `v` is an `Error` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is an `Error`; otherwise `false`.
 */
export function isNativeError(v: any): boolean {
  return types.isNativeError(v);
}
/**
 * Returns `true` if `v` is a `Buffer` instance.
 *
 * @param v - Value to test.
 * @returns `true` when `v` is a `Buffer`; otherwise `false`.
 */
export function isBuffer(v: any): boolean {
  return types.isBuffer(v);
}

/** Default export exposing the {@link types} helper object. */
export default types;
