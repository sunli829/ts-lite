/**
 * Built-in standard error classes (`Error`, `TypeError`, `AggregateError`,
 * `RangeError`, `SyntaxError`, `ReferenceError`, `EvalError`, and `URIError`).
 *
 * The VM also instantiates `RangeError` and `TypeError` for runtime failures
 * and populates {@link Error.stack} when an error is thrown.
 *
 * @example
 * ```ts
 * function divide(a: number, b: number): number {
 *   if (b === 0) {
 *     throw new RangeError("Division by zero");
 *   }
 *   return a / b;
 * }
 * ```
 *
 * @module
 */

/**
 * Base class for runtime and user-defined exceptions.
 *
 * @example
 * ```ts
 * const err = new Error("Something went wrong");
 * console.log(err.name, err.message);
 * ```
 */
class Error {
  /** The error type name (defaults to `"Error"`). */
  name: string = "Error";
  /** Human-readable description of the error. */
  message: string;
  /** Stack trace populated by the VM when the error is thrown, or `""` before being thrown. */
  stack: string = "";
  /**
   * Creates a new `Error` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string) {
    this.message = message ?? "";
  }
}

/**
 * Represents an error when an operation cannot be performed because a value is
 * not of the expected type.
 */
class TypeError extends Error {
  /**
   * Creates a new `TypeError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string) {
    super(message);
    this.name = "TypeError";
  }
}

/**
 * Represents multiple errors wrapped in a single error object, such as when all
 * promises passed to {@link Promise.any} reject.
 *
 * @example
 * ```ts
 * const err = new AggregateError([new Error("first"), new Error("second")], "Multiple failures");
 * console.log(err.errors.length); // 2
 * ```
 */
class AggregateError extends Error {
  /** The list of underlying errors represented by this aggregate error. */
  errors: Error[];
  /**
   * Creates a new `AggregateError` instance.
   *
   * @param errors - Array of errors to aggregate.
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(errors: Error[], message?: string) {
    super(message);
    this.name = "AggregateError";
    this.errors = errors;
  }
}

/**
 * Represents an error when a numeric or structural value is outside the set or
 * range of allowed values.
 */
class RangeError extends Error {
  /**
   * Creates a new `RangeError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string) {
    super(message);
    this.name = "RangeError";
  }
}

/**
 * Represents an error raised when parsing invalid syntax (for example, in
 * `JSON.parse` or `BigInt`).
 */
class SyntaxError extends Error {
  /**
   * Creates a new `SyntaxError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string) {
    super(message);
    this.name = "SyntaxError";
  }
}

/**
 * Represents an error when referencing a nonexistent or uninitialized binding.
 */
class ReferenceError extends Error {
  /**
   * Creates a new `ReferenceError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string) {
    super(message);
    this.name = "ReferenceError";
  }
}

/**
 * Represents an error regarding the global `eval()` function.
 */
class EvalError extends Error {
  /**
   * Creates a new `EvalError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string) {
    super(message);
    this.name = "EvalError";
  }
}

/**
 * Represents an error raised when a global URI handling function is used with a
 * malformed URI.
 */
class URIError extends Error {
  /**
   * Creates a new `URIError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string) {
    super(message);
    this.name = "URIError";
  }
}
