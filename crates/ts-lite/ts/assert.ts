/**
 * Node.js-compatible runtime assertion utilities for tests and invariant checks.
 *
 * Provides truthiness, equality, deep equality, exception/rejection, and regular
 * expression assertions, as well as the {@link strict} namespace and {@link AssertionError}.
 *
 * @example
 * ```ts
 * import assert, { strictEqual, deepStrictEqual } from "tsl:assert";
 *
 * strictEqual(1 + 1, 2);
 * deepStrictEqual({ a: 1 }, { a: 1 });
 * assert.ok(true);
 * ```
 *
 * @module
 */
import { inspect, isDeepStrictEqual, _isDeepEqual, _sameValue } from "tsl:util";

/**
 * Error thrown when an assertion fails.
 *
 * Records the compared `actual` and `expected` values, the assertion `operator`,
 * and whether the message was automatically generated.
 */
export class AssertionError extends Error {
  /** The actual value evaluated by the failed assertion. */
  actual: any;
  /** The expected value compared against by the failed assertion. */
  expected: any;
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
    actual?: any;
    expected?: any;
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
  actual: any,
  expected: any,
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
 * Asserts that `value` is truthy.
 *
 * @param value - Expression or value to test for truthiness.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `value` is falsy (or throws `message` if it is an `Error`).
 * @example
 * ```ts
 * ok(1 === 1, "math should work");
 * ```
 */
export function ok(value: any, message?: string | Error): void {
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
 * Asserts strict equality between `actual` and `expected` using SameValue semantics (`Object.is`).
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are not strictly equal.
 * @example
 * ```ts
 * strictEqual(NaN, NaN);
 * ```
 */
export function strictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (!_sameValue(actual, expected)) {
    throwAssertion(actual, expected, "strictEqual", message);
  }
}

/**
 * Asserts strict inequality between `actual` and `expected` using SameValue semantics (`Object.is`).
 *
 * @param actual - Actual value.
 * @param expected - Disallowed value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are strictly equal.
 */
export function notStrictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (_sameValue(actual, expected)) {
    throwAssertion(actual, expected, "notStrictEqual", message);
  }
}

/**
 * Asserts loose equality (`==`) between `actual` and `expected`.
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual != expected`.
 */
export function equal(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (actual != expected) {
    throwAssertion(actual, expected, "==", message);
  }
}

/**
 * Asserts loose inequality (`!=`) between `actual` and `expected`.
 *
 * @param actual - Actual value.
 * @param expected - Disallowed value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual == expected`.
 */
export function notEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (actual == expected) {
    throwAssertion(actual, expected, "!=", message);
  }
}

/**
 * Asserts deep strict equality between `actual` and `expected`.
 *
 * Recursively compares arrays, plain objects, `Buffer`, `Date`, `RegExp`, `Map`, and `Set`
 * instances using strict SameValue comparisons for primitives.
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are not deeply strictly equal.
 * @example
 * ```ts
 * deepStrictEqual({ x: [1, 2] }, { x: [1, 2] });
 * ```
 */
export function deepStrictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (!isDeepStrictEqual(actual, expected)) {
    throwAssertion(actual, expected, "deepStrictEqual", message);
  }
}

/**
 * Asserts that `actual` and `expected` are not deeply strictly equal.
 *
 * @param actual - Actual value.
 * @param expected - Disallowed value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are deeply strictly equal.
 */
export function notDeepStrictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (isDeepStrictEqual(actual, expected)) {
    throwAssertion(actual, expected, "notDeepStrictEqual", message);
  }
}

/**
 * Asserts deep loose equality between `actual` and `expected`.
 *
 * @param actual - Actual value.
 * @param expected - Expected value.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `actual` and `expected` are not deeply equal.
 */
export function deepEqual(
  actual: any,
  expected: any,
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
 */
export function notDeepEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (_isDeepEqual(actual, expected)) {
    throwAssertion(actual, expected, "notDeepEqual", message);
  }
}

function matchesExpectedError(err: any, expected: any): boolean {
  if (expected === undefined) return true;
  if (expected instanceof RegExp) {
    const text =
      err instanceof Error ? `${err.name}: ${err.message}` : String(err);
    return expected.test(text);
  }
  if (typeof expected === "function") {
    if (err instanceof Error) {
      const ctorName: any = expected.name;
      if (
        typeof ctorName === "string" &&
        (err.name === ctorName || ctorName === "Error")
      ) {
        return true;
      }
    }
    try {
      return expected(err) === true;
    } catch {
      return false;
    }
  }
  if (typeof expected === "object" && expected !== null) {
    const keys = Object.keys(expected);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const want = expected[k];
      const got = err[k];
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
 * Asserts that invoking `fn` synchronously throws an error.
 *
 * @param fn - Function expected to throw.
 * @param expected - Optional error matcher (`RegExp`, error constructor, predicate function,
 *   object of expected properties, or a failure message string).
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `fn` does not throw or the thrown error does not match `expected`.
 * @example
 * ```ts
 * throws(() => {
 *   throw new TypeError("bad input");
 * }, /bad input/);
 * ```
 */
export function throws(
  fn: () => void,
  expected?: any,
  message?: string | Error
): void {
  let threw = false;
  let caught: any = undefined;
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
 * Asserts that invoking `fn` does not throw an exception.
 *
 * @param fn - Function expected to complete without throwing.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `fn` throws an error.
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
 * @param asyncFn - A `Promise` or a zero-argument function returning a `Promise`.
 * @param expected - Optional rejection matcher (`RegExp`, error constructor, predicate function,
 *   object of expected properties, or a failure message string).
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @returns A promise that resolves when the rejection matches `expected`.
 * @throws {AssertionError} If `asyncFn` resolves or rejects with a non-matching reason.
 */
export async function rejects(
  asyncFn: any,
  expected?: any,
  message?: string | Error
): Promise<void> {
  let threw = false;
  let caught: any = undefined;
  try {
    const p = typeof asyncFn === "function" ? asyncFn() : asyncFn;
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
 * Asserts that an async function or `Promise` does not reject.
 *
 * @param asyncFn - A `Promise` or a zero-argument function returning a `Promise`.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @returns A promise that resolves when `asyncFn` fulfills.
 * @throws {AssertionError} If `asyncFn` rejects.
 */
export async function doesNotReject(
  asyncFn: any,
  message?: string | Error
): Promise<void> {
  try {
    const p = typeof asyncFn === "function" ? asyncFn() : asyncFn;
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
 * Asserts that `str` matches the regular expression `regexp`.
 *
 * @param str - Input string to test.
 * @param regexp - Regular expression that must match `str`.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `regexp.test(str)` returns `false`.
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
 * Asserts that `str` does not match the regular expression `regexp`.
 *
 * @param str - Input string to test.
 * @param regexp - Regular expression that must not match `str`.
 * @param message - Optional custom error message or `Error` instance to throw on failure.
 * @throws {AssertionError} If `regexp.test(str)` returns `true`.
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
 * Unconditionally throws an {@link AssertionError} (or the supplied `Error`).
 *
 * @param message - Optional failure message or `Error` instance. Defaults to `"Failed"`.
 * @throws {AssertionError} Always throws unless `message` is an `Error` instance, which is thrown directly.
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
 * Useful for asserting that a Node.js-style error-first callback received no error.
 *
 * @param value - Error value to check.
 * @throws {AssertionError} If `value` is non-nullish and not an `Error` instance (otherwise throws `value`).
 */
export function ifError(value: any): void {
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
 * Strict assertion namespace where `equal`, `notEqual`, `deepEqual`, and `notDeepEqual`
 * alias their strict counterparts.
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
