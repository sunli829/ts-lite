import { inspect, isDeepStrictEqual, _isDeepEqual, _sameValue } from "node:util";

export class AssertionError extends Error {
  actual: any;
  expected: any;
  operator: string;
  generatedMessage: boolean;
  code: string = "ERR_ASSERTION";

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

export function strictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (!_sameValue(actual, expected)) {
    throwAssertion(actual, expected, "strictEqual", message);
  }
}

export function notStrictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (_sameValue(actual, expected)) {
    throwAssertion(actual, expected, "notStrictEqual", message);
  }
}

export function equal(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (actual != expected) {
    throwAssertion(actual, expected, "==", message);
  }
}

export function notEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (actual == expected) {
    throwAssertion(actual, expected, "!=", message);
  }
}

export function deepStrictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (!isDeepStrictEqual(actual, expected)) {
    throwAssertion(actual, expected, "deepStrictEqual", message);
  }
}

export function notDeepStrictEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (isDeepStrictEqual(actual, expected)) {
    throwAssertion(actual, expected, "notDeepStrictEqual", message);
  }
}

export function deepEqual(
  actual: any,
  expected: any,
  message?: string | Error
): void {
  if (!_isDeepEqual(actual, expected)) {
    throwAssertion(actual, expected, "deepEqual", message);
  }
}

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

export function fail(message?: string | Error): void {
  throwAssertion(
    undefined,
    undefined,
    "fail",
    message !== undefined ? message : "Failed"
  );
}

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
