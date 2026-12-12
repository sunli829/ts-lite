/**
 * Strict assertion mode module (`tsl:assert/strict`).
 *
 * Re-exports the assertion utilities from `tsl:assert` with {@link equal},
 * {@link notEqual}, {@link deepEqual}, and {@link notDeepEqual} bound to their
 * strict counterparts (`strictEqual`, `notStrictEqual`, `deepStrictEqual`, and
 * `notDeepStrictEqual`).
 *
 * @example
 * ```ts
 * import assert from "tsl:assert/strict";
 *
 * assert.equal(2 + 2, 4);
 * assert.deepEqual({ a: [1, 2] }, { a: [1, 2] });
 * ```
 *
 * @module
 */
import {
  AssertionError,
  ok,
  strictEqual,
  notStrictEqual,
  deepStrictEqual,
  notDeepStrictEqual,
  throws,
  doesNotThrow,
  rejects,
  doesNotReject,
  match,
  doesNotMatch,
  fail,
  ifError,
} from "tsl:assert";

export {
  AssertionError,
  ok,
  strictEqual,
  notStrictEqual,
  deepStrictEqual,
  notDeepStrictEqual,
  throws,
  doesNotThrow,
  rejects,
  doesNotReject,
  match,
  doesNotMatch,
  fail,
  ifError,
};

/** Strict equality assertion alias for {@link strictEqual}. */
export const equal = strictEqual;
/** Strict inequality assertion alias for {@link notStrictEqual}. */
export const notEqual = notStrictEqual;
/** Deep strict equality assertion alias for {@link deepStrictEqual}. */
export const deepEqual = deepStrictEqual;
/** Deep strict inequality assertion alias for {@link notDeepStrictEqual}. */
export const notDeepEqual = notDeepStrictEqual;

/** Default export containing all strict assertion functions and {@link AssertionError}. */
export default {
  AssertionError,
  ok,
  equal: strictEqual,
  notEqual: notStrictEqual,
  strictEqual,
  notStrictEqual,
  deepEqual: deepStrictEqual,
  notDeepEqual: notDeepStrictEqual,
  deepStrictEqual,
  notDeepStrictEqual,
  throws,
  doesNotThrow,
  rejects,
  doesNotReject,
  match,
  doesNotMatch,
  fail,
  ifError,
};
