/**
 * Built-in standard error classes ({@link Error}, {@link TypeError},
 * {@link AggregateError}, {@link RangeError}, {@link SyntaxError},
 * {@link ReferenceError}, {@link EvalError}, and {@link URIError}).
 *
 * The VM also instantiates `RangeError`, `SyntaxError`, and `TypeError` for
 * runtime failures and populates {@link Error.stack}.
 *
 * @remarks
 * All built-in error subclasses inherit from {@link Error}, so `e instanceof
 * Error` is `true` for every standard exception, while `instanceof` against a
 * specific subclass (or inspecting `e.name`) narrows to the exact error
 * category. You can also extend {@link Error} to define custom domain error
 * classes.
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
 * Options of the `Error` constructors (ES2022).
 *
 * @example
 * ```ts
 * try {
 *   JSON.parse<number>("x");
 * } catch (e) {
 *   const err = new Error("bad config", { cause: e });
 *   console.log(err.cause instanceof SyntaxError); // true
 * }
 * ```
 */
interface ErrorOptions {
  /** The error (or other value) that caused the new error. */
  cause?: unknown;
}

/**
 * Base class for runtime and user-defined exceptions.
 *
 * @remarks
 * The VM populates {@link stack} where the error is constructed. Custom
 * subclasses should override {@link name} in their constructor for clear
 * diagnostics.
 *
 * @example
 * Creating, catching, and subclassing `Error`:
 * ```ts
 * class NotFoundError extends Error {
 *   constructor(readonly id: string) {
 *     super("Resource not found: " + id);
 *     this.name = "NotFoundError";
 *   }
 * }
 *
 * try {
 *   throw new NotFoundError("user_42");
 * } catch (err) {
 *   console.log(err.name, err.message);
 * }
 * ```
 */
class Error {
  /** The error type name (defaults to `"Error"`). */
  name: string = "Error";
  /** Human-readable description of the error. */
  message: string;
  /** Where the error was made: `Name: message`, and the calls. */
  stack: string = "";
  /** The error that caused this one, from `options.cause` (ES2022). */
  cause?: unknown;
  /**
   * Creates a new `Error` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   * @param options - Optional {@link ErrorOptions}: the `cause`.
   */
  constructor(message?: string, options?: ErrorOptions) {
    this.message = message ?? "";
    if (options !== undefined) {
      this.cause = options.cause;
    }
    // (Thrown, it gets the stack it asks for.)
    this.stack = "\n";
    try {
      throw this;
    } catch {}
  }

  /** Whether `value` is an error. */
  static isError(value: unknown): value is Error {
    return value instanceof Error;
  }

  /** How many calls V8's stacks have at most; not used. */
  static stackTraceLimit: number = 10;

  /** Gives `error`, any object, a `stack`: where this is called. */
  static captureStackTrace(error: object, _constructor?: unknown): void {
    if (!(error instanceof Error)) {
      const to: any = error;
      to.stack = new Error().stack;
    }
  }

  /** `name: message` (just one of them when the other is empty). */
  toString(): string {
    if (this.name === "") {
      return this.message;
    }
    if (this.message === "") {
      return this.name;
    }
    return this.name + ": " + this.message;
  }
}

/**
 * Represents an error when an operation cannot be performed because a value is
 * not of the expected type.
 *
 * @remarks
 * Sets {@link name} to `"TypeError"`. Raised by runtime operations such as
 * reducing an empty array without an initial value, serializing circular
 * structures with {@link JSON.stringify}, calling `replaceAll` with a
 * non-global {@link RegExp}, or passing a primitive to {@link WeakMap},
 * {@link WeakSet}, or {@link WeakRef}.
 *
 * @example
 * ```ts
 * function requireNonEmpty(value: string): string {
 *   if (value.length === 0) {
 *     throw new TypeError("Expected a non-empty string");
 *   }
 *   return value;
 * }
 * ```
 */
class TypeError extends Error {
  /**
   * Creates a new `TypeError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "TypeError";
  }
}

/**
 * Represents multiple errors wrapped in a single error object, such as when all
 * promises passed to {@link Promise.any} reject.
 *
 * @remarks
 * Sets {@link name} to `"AggregateError"` and stores the underlying error list
 * on {@link errors} in the order provided.
 *
 * @example
 * Inspecting individual failures inside an `AggregateError`:
 * ```ts
 * const err = new AggregateError(
 *   [new Error("primary timed out"), new Error("fallback refused")],
 *   "All backends failed",
 * );
 * for (const cause of err.errors) {
 *   console.log(cause.message);
 * }
 * ```
 */
class AggregateError extends Error {
  /** The list of underlying errors represented by this aggregate error. */
  errors: any[];
  /**
   * Creates a new `AggregateError` instance.
   *
   * @param errors - The errors to aggregate (or what else was thrown).
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(errors: Iterable<any>, message?: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "AggregateError";
    // (A spread would have every program check what spreads iterators.)
    const all: any[] = [];
    for (const e of errors) {
      all.push(e);
    }
    this.errors = all;
  }
}

/**
 * Represents an error when a numeric or structural value is outside the set or
 * range of allowed values.
 *
 * @remarks
 * Sets {@link name} to `"RangeError"`. Raised by operations such as invalid
 * array lengths, out-of-range `toString(radix)` bases, `BigInt` division by
 * zero or negative exponents, and {@link Date.toISOString} on an invalid date.
 *
 * @example
 * ```ts
 * function setPort(port: number): void {
 *   if (port < 1 || port > 65535) {
 *     throw new RangeError("Port must be between 1 and 65535");
 *   }
 * }
 * ```
 */
class RangeError extends Error {
  /**
   * Creates a new `RangeError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "RangeError";
  }
}

/**
 * Represents an error raised when parsing invalid syntax (for example, in
 * {@link JSON.parse}, {@link RegExp}, or {@link BigInt}).
 *
 * @remarks
 * Sets {@link name} to `"SyntaxError"`.
 *
 * @example
 * ```ts
 * try {
 *   JSON.parse("{invalid json}");
 * } catch (err) {
 *   if (err instanceof SyntaxError) {
 *     console.log("Malformed input:", err.message);
 *   }
 * }
 * ```
 */
class SyntaxError extends Error {
  /**
   * Creates a new `SyntaxError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "SyntaxError";
  }
}

/**
 * Represents an error when referencing a nonexistent or uninitialized binding.
 *
 * @remarks
 * Sets {@link name} to `"ReferenceError"`.
 *
 * @example
 * ```ts
 * function lookup(name: string, env: Map<string, string>): string {
 *   const val = env.get(name);
 *   if (val === undefined) {
 *     throw new ReferenceError("Undefined variable: " + name);
 *   }
 *   return val;
 * }
 * ```
 */
class ReferenceError extends Error {
  /**
   * Creates a new `ReferenceError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "ReferenceError";
  }
}

/**
 * Represents an error regarding the global `eval()` function.
 *
 * @remarks
 * Sets {@link name} to `"EvalError"`. Retained for ECMAScript compatibility.
 *
 * @example
 * ```ts
 * const err = new EvalError("Dynamic evaluation is disabled");
 * console.log(err.name); // "EvalError"
 * ```
 */
class EvalError extends Error {
  /**
   * Creates a new `EvalError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "EvalError";
  }
}

/**
 * Represents an error raised when a global URI handling function (such as
 * `decodeURI` or `decodeURIComponent`) is given a malformed URI or incomplete
 * percent-encoding sequence.
 *
 * @remarks
 * Sets {@link name} to `"URIError"`.
 *
 * @example
 * ```ts
 * function requireValidPercentEncoding(raw: string): string {
 *   if (raw.includes("%ZZ")) {
 *     throw new URIError("Malformed percent-encoding in URI");
 *   }
 *   return raw;
 * }
 * ```
 */
class URIError extends Error {
  /**
   * Creates a new `URIError` instance.
   *
   * @param message - Optional human-readable error description (defaults to `""`).
   */
  constructor(message?: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "URIError";
  }
}

/** What is thrown for a `value` that is not an error; `catch` gives the value
 * itself. As an error nobody caught, it says what the value is. */
class __Thrown extends Error {
  constructor(public value: any) {
    super();
    this.name = "";
    // (It has none; an empty one would be filled in.)
    this.stack = " ";
  }

  /** What the value is, as text: called by the VM once nobody caught it (it
   * may run code of the program, which throwing a value does not). */
  describe(): string {
    const value: any = this.value;
    try {
      const has = typeof value === "object" && value !== null ? JSON.stringify(value) : undefined;
      return has ?? String(value);
    } catch {
      // (A cycle, or what a `toJSON` or a `toString` threw.)
      return __objectTag(value);
    }
  }
}

/** The error to throw for `throw value`. */
function __thrown(value: any): Error {
  return value instanceof Error ? value : new __Thrown(value);
}

/** The value a `catch` that caught `error` gets. */
function __caught(error: Error): any {
  return error instanceof __Thrown ? error.value : error;
}
