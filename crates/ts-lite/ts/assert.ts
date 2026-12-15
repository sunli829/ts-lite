/**
 * Node.js-compatible runtime assertion utilities for tests and invariant checks.
 *
 * Provides truthiness, equality, deep equality, exception/rejection, and regular
 * expression assertions, as well as the {@link strict} namespace and {@link AssertionError}.
 *
 * @example
 * ```ts
 * import assert, { strictEqual, deepStrictEqual } from "assert";
 *
 * strictEqual(1 + 1, 2);
 * deepStrictEqual({ a: 1 }, { a: 1 });
 * assert.ok(true);
 * ```
 *
 * @module
 */
import { inspect, isDeepStrictEqual, _isDeepEqual, _sameValue } from "util";
import { getField, fieldNames, call1 } from "reflect";

/**
 * Error thrown when an assertion fails.
 *
 * Records the compared `actual` and `expected` values, the assertion `operator`,
 * the Node.js-compatible `code` (`"ERR_ASSERTION"`), and whether the message was
 * automatically generated (`generatedMessage`).
 *
 * @example
 * ```ts
 * import { AssertionError, strictEqual } from "assert";
 *
 * try {
 *   strictEqual(1, 2);
 * } catch (err) {
 *   if (err instanceof AssertionError) {
 *     console.log(err.code, err.operator, err.actual, err.expected);
 *     // "ERR_ASSERTION" "strictEqual" 1 2
 *   }
 * }
 * ```
 */
export class AssertionError extends Error {
  /** The actual value evaluated by the failed assertion. */
  actual: unknown;
  /** The expected value compared against by the failed assertion. */
  expected: unknown;
  /** Name or symbol of the assertion operator (e.g. `"strictEqual"`, `"=="`). */
  operator: string;
  /** `true` if the error message was auto-generated rather than caller-supplied. */
  generatedMessage: boolean;
  /** Node.js-compatible error code (`"ERR_ASSERTION"`). */
  code: string = "ERR_ASSERTION";

  /**
   * Creates a new `AssertionError`.
   *
   * @param options - Configuration specifying `message`, `actual`, `expected`, and `operator`.
   */
  constructor(options: {
    message?: string;
    actual?: unknown;
    expected?: unknown;
    operator?: string;
  }) {
    const op = options.operator !== undefined ? options.operator : "==";
    const generated = options.message === undefined;
    const msg =
      options.message !== undefined
        ? options.message
        : `Expected values to be strictly equal (${op}):\nactual:   ${inspect(options.actual)}\nexpected: ${inspect(options.expected)}`;
    super(msg);
    this.name = "AssertionError";
    this.actual = options.actual;
    this.expected = options.expected;
    this.operator = op;
    this.generatedMessage = generated;
  }
}

function throwAssertion(
  actual: unknown,
  expected: unknown,
  operator: string,
  message?: string | Error
): void {
  if (message instanceof Error) {
    throw message;
  }
  throw new AssertionError({
    message,
    actual,
    expected,
    operator,
  });
}

/**
 * Asserts that `value` is truthy (`Boolean(value) === true`).
 *
 * Throws if `value` is `false`, `0`, `""`, `null`, `undefined`, or `NaN`.
 * If `message` is an `Error` instance, that instance is thrown directly instead
 * of wrapping it in an {@link AssertionError}.
 *
 * @param value - Expression or value to test for truthiness.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `value` is falsy (or throws `message` if it is an `Error`).
 * @example
 * ```ts
 * import { ok } from "assert";
 *
 * ok(1 === 1, "math should work");
 * ok("non-empty");
 * // ok(0, "must be non-zero"); // throws AssertionError
 * ```
 */
export function ok(value: unknown, message?: string | Error): void {
  if (!value) {
    throwAssertion(
      value,
      true,
      "==",
      message !== undefined
        ? message
        : "The expression evaluated to a falsy value"
    );
  }
}

/**
 * Asserts strict equality between `actual` and `expected` using SameValue
 * semantics (`Object.is`).
 *
 * Unlike `===`, SameValue treats `NaN` as equal to `NaN` and distinguishes
 * `+0` from `-0`. Objects are compared by reference; use {@link deepStrictEqual}
 * for structural comparison.
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are not strictly equal.
 * @example
 * ```ts
 * import { strictEqual } from "assert";
 *
 * strictEqual(2 + 2, 4);
 * strictEqual(NaN, NaN);
 * // strictEqual("1", 1); // throws AssertionError
 * ```
 */
export function strictEqual(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (!_sameValue(actual, expected)) {
    throwAssertion(actual, expected, "strictEqual", message);
  }
}

/**
 * Asserts strict inequality between `actual` and `expected` using SameValue
 * semantics (`Object.is`).
 *
 * Fails when `Object.is(actual, expected)` is `true` (including `NaN` vs `NaN`).
 *
 * @param actual - Actual value.
 * @param expected - Disallowed value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are strictly equal.
 * @example
 * ```ts
 * import { notStrictEqual } from "assert";
 *
 * notStrictEqual(1, "1");
 * notStrictEqual(+0, -0);
 * ```
 */
export function notStrictEqual(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (_sameValue(actual, expected)) {
    throwAssertion(actual, expected, "notStrictEqual", message);
  }
}

/**
 * Asserts loose equality (`==`) between `actual` and `expected`.
 *
 * Performs standard JavaScript type coercion (e.g. `"1" == 1` passes). Prefer
 * {@link strictEqual} for predictable, coercion-free checks.
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual != expected`.
 * @example
 * ```ts
 * import { equal } from "assert";
 *
 * equal(1, "1");
 * equal(null, undefined);
 * ```
 */
export function equal(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (actual != expected) {
    throwAssertion(actual, expected, "==", message);
  }
}

/**
 * Asserts loose inequality (`!=`) between `actual` and `expected`.
 *
 * Prefer {@link notStrictEqual} when type coercion is not desired.
 *
 * @param actual - Actual value.
 * @param expected - Disallowed value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual == expected`.
 * @example
 * ```ts
 * import { notEqual } from "assert";
 *
 * notEqual(1, 2);
 * ```
 */
export function notEqual(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (actual == expected) {
    throwAssertion(actual, expected, "!=", message);
  }
}

/**
 * Asserts deep strict equality between `actual` and `expected`.
 *
 * Recursively compares arrays, plain objects, `Buffer`, `Date`, `RegExp`, `Map`,
 * and `Set` instances, using SameValue (`Object.is`) semantics for primitive
 * leaves (so `1` and `"1"` do not match, while `NaN` matches `NaN`).
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are not deeply strictly equal.
 * @example
 * ```ts
 * import { deepStrictEqual } from "assert";
 *
 * deepStrictEqual({ x: [1, 2], ok: true }, { x: [1, 2], ok: true });
 * deepStrictEqual(new Set([1, 2]), new Set([1, 2]));
 * ```
 */
export function deepStrictEqual(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (!isDeepStrictEqual(actual, expected)) {
    throwAssertion(actual, expected, "deepStrictEqual", message);
  }
}

/**
 * Asserts that `actual` and `expected` are not deeply strictly equal.
 *
 * Passes if any nested property, element, type, or primitive value differs
 * under strict deep comparison.
 *
 * @param actual - Actual value.
 * @param expected - Disallowed value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are deeply strictly equal.
 * @example
 * ```ts
 * import { notDeepStrictEqual } from "assert";
 *
 * notDeepStrictEqual({ a: 1 }, { a: "1" });
 * notDeepStrictEqual([1, 2], [1, 3]);
 * ```
 */
export function notDeepStrictEqual(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (isDeepStrictEqual(actual, expected)) {
    throwAssertion(actual, expected, "notDeepStrictEqual", message);
  }
}

/**
 * Asserts deep loose equality between `actual` and `expected`.
 *
 * Recursively compares structures using loose (`==`) comparisons on primitive
 * values. Prefer {@link deepStrictEqual} for strict type checking.
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are not deeply equal.
 * @example
 * ```ts
 * import { deepEqual } from "assert";
 *
 * deepEqual({ a: 1 }, { a: "1" });
 * ```
 */
export function deepEqual(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (!_isDeepEqual(actual, expected)) {
    throwAssertion(actual, expected, "deepEqual", message);
  }
}

/**
 * Asserts that `actual` and `expected` are not deeply loosely equal.
 *
 * @param actual - Actual value.
 * @param expected - Disallowed value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are deeply equal.
 * @example
 * ```ts
 * import { notDeepEqual } from "assert";
 *
 * notDeepEqual({ a: 1 }, { a: 2 });
 * ```
 */
export function notDeepEqual(
  actual: unknown,
  expected: unknown,
  message?: string | Error
): void {
  if (_isDeepEqual(actual, expected)) {
    throwAssertion(actual, expected, "notDeepEqual", message);
  }
}

function matchesExpectedError(err: unknown, expected: unknown): boolean {
  if (expected === undefined) return true;
  if (expected instanceof RegExp) {
    const text =
      err instanceof Error ? `${err.name}: ${err.message}` : String(err);
    return expected.test(text);
  }
  if (typeof expected === "function") {
    if (err instanceof Error) {
      const ctorName = getField(expected, "name");
      if (
        typeof ctorName === "string" &&
        (err.name === ctorName || ctorName === "Error")
      ) {
        return true;
      }
    }
    try {
      return call1(expected, err) === true;
    } catch {
      return false;
    }
  }
  if (typeof expected === "object" && expected !== null) {
    const keys = fieldNames(expected);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const want = getField(expected, k);
      const got = getField(err, k);
      if (want instanceof RegExp) {
        if (typeof got !== "string" || !want.test(got)) return false;
      } else if (!Object.is(got, want)) {
        return false;
      }
    }
    return true;
  }
  return Object.is(err, expected);
}

/**
 * Asserts that invoking `fn` synchronously throws an exception.
 *
 * When `expected` is provided, the thrown error is validated against it:
 * - `RegExp`: tested against `"${err.name}: ${err.message}"` (or `String(err)`).
 * - Error constructor (e.g. `TypeError`, `RangeError`): matches `err.name` (or any `Error` for `Error`).
 * - Predicate function `(err) => boolean`: must return `true`.
 * - Plain object: every own property in `expected` must match on the error (`RegExp.test` for regex values, `Object.is` otherwise).
 * - `string`: treated as the failure message when `fn` does not throw (any thrown value passes).
 *
 * @param fn - Synchronous function expected to throw.
 * @param expected - Optional error matcher (`RegExp`, error constructor, predicate function,
 *   object of expected properties, or a failure message string).
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `fn` does not throw or the thrown error does not match `expected`.
 * @example
 * ```ts
 * import { throws } from "assert";
 *
 * throws(() => {
 *   throw new TypeError("bad input");
 * }, /bad input/);
 *
 * throws(() => {
 *   throw new RangeError("out of bounds");
 * }, { name: "RangeError", message: /bounds/ });
 * ```
 */
export function throws(
  fn: () => void,
  expected?: unknown,
  message?: string | Error
): void {
  let threw = false;
  let caught: unknown = undefined;
  try {
    fn();
  } catch (e) {
    threw = true;
    caught = e;
  }
  if (!threw) {
    const msg =
      typeof expected === "string"
        ? expected
        : message !== undefined
          ? message
          : "Missing expected exception.";
    throwAssertion(undefined, expected, "throws", msg);
  }
  if (typeof expected === "string") {
    return;
  }
  if (!matchesExpectedError(caught, expected)) {
    throwAssertion(
      caught,
      expected,
      "throws",
      message !== undefined
        ? message
        : `The error did not match the expected predicate: ${inspect(caught)}`
    );
  }
}

/**
 * Asserts that invoking `fn` synchronously completes without throwing an exception.
 *
 * If `fn` throws, the caught exception is captured as `actual` on the thrown
 * {@link AssertionError} (unless `message` is an `Error` instance, which is thrown directly).
 *
 * @param fn - Synchronous function expected to complete without throwing.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `fn` throws an error.
 * @example
 * ```ts
 * import { doesNotThrow } from "assert";
 *
 * doesNotThrow(() => JSON.parse('{"ok":true}'));
 * ```
 */
export function doesNotThrow(fn: () => void, message?: string | Error): void {
  try {
    fn();
  } catch (e) {
    throwAssertion(
      e,
      undefined,
      "doesNotThrow",
      message !== undefined
        ? message
        : `Got unwanted exception: ${inspect(e)}`
    );
  }
}

/**
 * Asserts that an async function or `Promise` rejects.
 *
 * If `asyncFn` is a function, it is invoked and the returned promise (or any
 * synchronous throw) is awaited. When `expected` is provided, the rejection
 * reason is validated using the same matcher rules as {@link throws} (`RegExp`,
 * error constructor, predicate function, expected-properties object, or a
 * failure message string).
 *
 * @param asyncFn - A `Promise` or a zero-argument function returning a `Promise`.
 * @param expected - Optional rejection matcher (`RegExp`, error constructor, predicate function,
 *   object of expected properties, or a failure message string).
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @returns A promise that resolves when the rejection matches `expected`.
 * @throws {AssertionError} Rejects with `AssertionError` if `asyncFn` fulfills or rejects with a non-matching reason.
 * @example
 * ```ts
 * import { rejects } from "assert";
 *
 * await rejects(async () => {
 *   throw new Error("network timeout");
 * }, /timeout/);
 *
 * await rejects(Promise.reject(new RangeError("too big")), RangeError);
 * ```
 */
export async function rejects(
  asyncFn: (() => Promise<unknown>) | Promise<unknown>,
  expected?: unknown,
  message?: string | Error
): Promise<void> {
  let threw = false;
  let caught: unknown = undefined;
  try {
    const p = asyncFn instanceof Promise ? asyncFn : asyncFn();
    await p;
  } catch (e) {
    threw = true;
    caught = e;
  }
  if (!threw) {
    const msg =
      typeof expected === "string"
        ? expected
        : message !== undefined
          ? message
          : "Missing expected rejection.";
    throwAssertion(undefined, expected, "rejects", msg);
  }
  if (typeof expected === "string") {
    return;
  }
  if (!matchesExpectedError(caught, expected)) {
    throwAssertion(
      caught,
      expected,
      "rejects",
      message !== undefined
        ? message
        : `The rejection did not match expected: ${inspect(caught)}`
    );
  }
}

/**
 * Asserts that an async function or `Promise` fulfills without rejecting.
 *
 * If `asyncFn` is a function, it is invoked and its return value is awaited.
 *
 * @param asyncFn - A `Promise` or a zero-argument function returning a `Promise`.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @returns A promise that resolves when `asyncFn` fulfills.
 * @throws {AssertionError} Rejects with `AssertionError` if `asyncFn` rejects or throws.
 * @example
 * ```ts
 * import { doesNotReject } from "assert";
 *
 * await doesNotReject(async () => 42);
 * ```
 */
export async function doesNotReject(
  asyncFn: (() => Promise<unknown>) | Promise<unknown>,
  message?: string | Error
): Promise<void> {
  try {
    const p = asyncFn instanceof Promise ? asyncFn : asyncFn();
    await p;
  } catch (e) {
    throwAssertion(
      e,
      undefined,
      "doesNotReject",
      message !== undefined
        ? message
        : `Got unwanted rejection: ${inspect(e)}`
    );
  }
}

/**
 * Asserts that `str` matches the regular expression `regexp` (`regexp.test(str)`).
 *
 * @param str - Input string to test.
 * @param regexp - Regular expression that must match `str`.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `regexp.test(str)` returns `false`.
 * @example
 * ```ts
 * import { match } from "assert";
 *
 * match("ts-lite v1.2.3", /v\d+\.\d+\.\d+/);
 * ```
 */
export function match(
  str: string,
  regexp: RegExp,
  message?: string | Error
): void {
  if (!regexp.test(str)) {
    throwAssertion(
      str,
      regexp,
      "match",
      message !== undefined
        ? message
        : `The input did not match the regular expression ${regexp.toString()}. Input: ${inspect(str)}`
    );
  }
}

/**
 * Asserts that `str` does not match the regular expression `regexp` (`!regexp.test(str)`).
 *
 * @param str - Input string to test.
 * @param regexp - Regular expression that must not match `str`.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `regexp.test(str)` returns `true`.
 * @example
 * ```ts
 * import { doesNotMatch } from "assert";
 *
 * doesNotMatch("hello world", /\d+/);
 * ```
 */
export function doesNotMatch(
  str: string,
  regexp: RegExp,
  message?: string | Error
): void {
  if (regexp.test(str)) {
    throwAssertion(
      str,
      regexp,
      "doesNotMatch",
      message !== undefined
        ? message
        : `The input was expected to not match the regular expression ${regexp.toString()}. Input: ${inspect(str)}`
    );
  }
}

/**
 * Unconditionally throws an {@link AssertionError} (or rethrows `message` if it
 * is an `Error` instance).
 *
 * Useful for marking unreachable code branches or failing tests explicitly.
 *
 * @param message - Optional failure message or `Error` instance. Defaults to `"Failed"`.
 * @throws {AssertionError} Always throws unless `message` is an `Error` instance, which is thrown directly.
 * @example
 * ```ts
 * import { fail } from "assert";
 *
 * function checkStatus(status: number) {
 *   if (status !== 200) {
 *     fail(`Expected HTTP 200, got ${status}`);
 *   }
 * }
 * ```
 */
export function fail(message?: string | Error): void {
  throwAssertion(
    undefined,
    undefined,
    "fail",
    message !== undefined ? message : "Failed"
  );
}

/**
 * Throws if `value` is neither `null` nor `undefined`.
 *
 * Useful for asserting that a Node.js-style error-first callback received no
 * error. If `value` is an `Error` instance it is rethrown directly; any other
 * non-nullish value (including falsy values such as `0`, `false`, or `""`) is
 * wrapped in an {@link AssertionError}.
 *
 * @param value - Error value to check (`null` and `undefined` pass).
 * @throws {AssertionError} If `value` is non-nullish and not an `Error` instance (otherwise throws `value`).
 * @example
 * ```ts
 * import { ifError } from "assert";
 *
 * ifError(null);
 * ifError(undefined);
 * // ifError(new Error("boom")); // rethrows Error("boom")
 * ```
 */
export function ifError(value: unknown): void {
  if (value !== null && value !== undefined) {
    if (value instanceof Error) {
      throw value;
    }
    throwAssertion(
      value,
      null,
      "ifError",
      `ifError got unwanted exception: ${inspect(value)}`
    );
  }
}

/**
 * Strict assertion namespace where `equal`, `notEqual`, `deepEqual`, and
 * `notDeepEqual` alias their strict counterparts ({@link strictEqual},
 * {@link notStrictEqual}, {@link deepStrictEqual}, and {@link notDeepStrictEqual}).
 *
 * @example
 * ```ts
 * import { strict as assert } from "assert";
 *
 * assert.equal(2, 2);
 * assert.deepEqual({ a: 1 }, { a: 1 });
 * ```
 */
export const strict = {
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

/** Default export containing all assertion functions, {@link AssertionError}, and {@link strict}. */
export default {
  AssertionError,
  ok,
  equal,
  notEqual,
  strictEqual,
  notStrictEqual,
  deepEqual,
  notDeepEqual,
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
  strict,
};
