/**
 * Console logging, formatting, assertions, timers, and counters for `console`.
 *
 * Provides a configurable {@link Console} class that writes to custom output
 * streams or process stdout/stderr, as well as top-level convenience functions
 * backed by a default console instance.
 *
 * @example
 * ```ts
 * import { log, time, timeEnd, Console } from "console";
 *
 * time("work");
 * log("Hello, %s!", "ts-lite");
 * timeEnd("work");
 * ```
 *
 * @module
 */

import * as _core from "native:core";
import { format, inspect } from "util";

/**
 * Minimal writable stream interface accepted by {@link Console} for routing
 * formatted output.
 */
export interface ConsoleOutputStream {
  /**
   * Writes a string chunk to the underlying destination.
   *
   * @param chunk - The text chunk to write.
   * @returns `true` if the stream is ready for more data, or `false` to signal backpressure.
   */
  write(chunk: string): boolean;
}

/**
 * Configurable console logger supporting formatted output, object inspection,
 * assertions, named timers, and named counters.
 *
 * @example
 * ```ts
 * import { Console } from "console";
 *
 * const lines: string[] = [];
 * const custom = new Console({ write: (s) => { lines.push(s); return true; } });
 * custom.log("count=%d", 42);
 * ```
 */
export class Console {
  _stdout: ConsoleOutputStream | null;
  _stderr: ConsoleOutputStream | null;
  _timers: Map<string, number> = new Map<string, number>();
  _counts: Map<string, number> = new Map<string, number>();

  /**
   * Creates a new {@link Console} instance.
   *
   * When `stdout` is omitted, output is written directly to host stdout.
   * When `stderr` is omitted, warning and error output falls back to `stdout`
   * (or host stderr if `stdout` was also omitted).
   *
   * @param stdout - Optional output stream for standard log messages.
   * @param stderr - Optional output stream for warning, error, and assertion messages.
   */
  constructor(stdout?: ConsoleOutputStream, stderr?: ConsoleOutputStream) {
    this._stdout = stdout !== undefined ? stdout : null;
    this._stderr = stderr !== undefined ? stderr : this._stdout;
  }

  private _writeOut(line: string): void {
    const s = line + "\n";
    if (this._stdout !== null) {
      this._stdout.write(s);
    } else {
      _core.writeStdout(s);
    }
  }

  private _writeErr(line: string): void {
    const s = line + "\n";
    if (this._stderr !== null) {
      this._stderr.write(s);
    } else {
      _core.writeStderr(s);
    }
  }

  /**
   * Formats and prints a message followed by a newline to stdout.
   *
   * Supports `printf`-style placeholders (`%s`, `%d`, `%i`, `%f`, `%j`, `%o`,
   * `%O`, `%%`) via `format` from `util`, joining any remaining arguments with
   * spaces. Calling with no arguments prints an empty line.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to interpolate or append.
   * @example
   * ```ts
   * import { Console } from "console";
   *
   * const out: string[] = [];
   * const c = new Console({ write: (s) => { out.push(s); return true; } });
   * c.log("User %s scored %d points", "Ada", 99);
   * // out[0] === "User Ada scored 99 points\n"
   * ```
   */
  log(first?: unknown, ...rest: unknown[]): void {
    if (first === undefined && rest.length === 0) {
      this._writeOut("");
      return;
    }
    this._writeOut(format(first, ...rest));
  }

  /**
   * Alias for {@link Console.log}. Prints a formatted message to stdout.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to format or append.
   */
  info(first?: unknown, ...rest: unknown[]): void {
    this.log(first, ...rest);
  }

  /**
   * Alias for {@link Console.log}. Prints a formatted debug message to stdout.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to format or append.
   */
  debug(first?: unknown, ...rest: unknown[]): void {
    this.log(first, ...rest);
  }

  /**
   * Formats and prints a warning message followed by a newline to stderr.
   *
   * Uses the same `util.format` placeholder interpolation as {@link Console.log}.
   * Calling with no arguments prints an empty line to stderr.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to interpolate or append.
   * @example
   * ```ts
   * import { Console } from "console";
   *
   * const errs: string[] = [];
   * const c = new Console(undefined, { write: (s) => { errs.push(s); return true; } });
   * c.warn("Deprecated option: %s", "--legacy");
   * ```
   */
  warn(first?: unknown, ...rest: unknown[]): void {
    if (first === undefined && rest.length === 0) {
      this._writeErr("");
      return;
    }
    this._writeErr(format(first, ...rest));
  }

  /**
   * Alias for {@link Console.warn}. Prints a formatted error message to stderr.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to format or append.
   */
  error(first?: unknown, ...rest: unknown[]): void {
    this.warn(first, ...rest);
  }

  /**
   * Prints a formatted inspection string of `obj` (produced by `util.inspect`)
   * followed by a newline to stdout.
   *
   * Unlike {@link Console.log}, `dir` does not interpret `printf` format
   * specifiers in strings and always renders the inspected representation.
   *
   * @param obj - The value to inspect and display.
   * @example
   * ```ts
   * import { Console } from "console";
   *
   * const c = new Console();
   * c.dir({ name: "ts-lite", features: ["fast", "typed"] });
   * ```
   */
  dir(obj: unknown): void {
    this._writeOut(inspect(obj));
  }

  /**
   * Writes an assertion failure message to stderr when `value` is `false`.
   *
   * Unlike `assert.ok`, this method does **not** throw an exception on failure;
   * it only logs `"Assertion failed"` (or `"Assertion failed: <message>"`) to
   * stderr. Does nothing when `value` is `true`.
   *
   * @param value - The boolean condition to assert.
   * @param message - Optional failure message appended after `"Assertion failed: "`.
   * @example
   * ```ts
   * import { Console } from "console";
   *
   * const errs: string[] = [];
   * const c = new Console(undefined, { write: (s) => { errs.push(s); return true; } });
   * c.assert(2 + 2 === 5, "unexpected sum");
   * // errs[0] === "Assertion failed: unexpected sum\n"
   * ```
   */
  assert(value: boolean, message?: string): void {
    if (!value) {
      this._writeErr(
        message !== undefined ? `Assertion failed: ${message}` : "Assertion failed"
      );
    }
  }

  /**
   * Starts (or restarts) a timer identified by `label` to measure elapsed
   * wall-clock milliseconds until {@link Console.timeEnd} is called with the
   * same label.
   *
   * @param label - Timer identifier. Defaults to `"default"`.
   * @example
   * ```ts
   * import { Console } from "console";
   *
   * const c = new Console();
   * c.time("parse");
   * JSON.parse('{"a":1}');
   * c.timeEnd("parse"); // prints e.g. "parse: 0ms"
   * ```
   */
  time(label?: string): void {
    const key = label !== undefined ? label : "default";
    this._timers.set(key, Date.now());
  }

  /**
   * Stops a timer started with {@link Console.time}, removes it from the active
   * timers map, and prints `"<label>: <elapsed>ms"` to stdout.
   *
   * Does nothing if no active timer exists for `label`.
   *
   * @param label - Timer identifier. Defaults to `"default"`.
   * @example
   * ```ts
   * import { Console } from "console";
   *
   * const c = new Console();
   * c.time("step");
   * // ... work ...
   * c.timeEnd("step");
   * ```
   */
  timeEnd(label?: string): void {
    const key = label !== undefined ? label : "default";
    const start = this._timers.get(key);
    if (start !== undefined) {
      this._timers.delete(key);
      const elapsed = Date.now() - start;
      this._writeOut(`${key}: ${elapsed}ms`);
    }
  }

  /**
   * Increments an internal counter for `label` (starting from `1` on the first
   * call) and prints `"<label>: <count>"` to stdout.
   *
   * Call {@link Console.countReset} to reset a label back to zero.
   *
   * @param label - Counter identifier. Defaults to `"default"`.
   * @example
   * ```ts
   * import { Console } from "console";
   *
   * const out: string[] = [];
   * const c = new Console({ write: (s) => { out.push(s); return true; } });
   * c.count("hits"); // "hits: 1\n"
   * c.count("hits"); // "hits: 2\n"
   * c.countReset("hits");
   * c.count("hits"); // "hits: 1\n"
   * ```
   */
  count(label?: string): void {
    const key = label !== undefined ? label : "default";
    const cur = this._counts.get(key);
    const next = cur !== undefined ? cur + 1 : 1;
    this._counts.set(key, next);
    this._writeOut(`${key}: ${next}`);
  }

  /**
   * Resets the internal counter for `label`.
   *
   * @param label - Counter identifier. Defaults to `"default"`.
   */
  countReset(label?: string): void {
    const key = label !== undefined ? label : "default";
    this._counts.delete(key);
  }
}

const defaultConsole = new Console();

/**
 * Formats and prints a message followed by a newline to stdout using the default console.
 *
 * Supports `printf`-style format specifiers (`%s`, `%d`, `%j`, etc.) via `util.format`.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to interpolate or append.
 * @example
 * ```ts
 * import { log } from "console";
 *
 * log("Listening on %s:%d", "127.0.0.1", 8080);
 * ```
 */
export function log(first?: unknown, ...rest: unknown[]): void {
  defaultConsole.log(first, ...rest);
}

/**
 * Prints an informational message to stdout using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function info(first?: unknown, ...rest: unknown[]): void {
  defaultConsole.info(first, ...rest);
}

/**
 * Prints a debug message to stdout using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function debug(first?: unknown, ...rest: unknown[]): void {
  defaultConsole.debug(first, ...rest);
}

/**
 * Formats and prints a warning message to stderr using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function warn(first?: unknown, ...rest: unknown[]): void {
  defaultConsole.warn(first, ...rest);
}

/**
 * Formats and prints an error message to stderr using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function error(first?: unknown, ...rest: unknown[]): void {
  defaultConsole.error(first, ...rest);
}

/**
 * Inspects `obj` with `util.inspect` and prints its formatted representation to
 * stdout using the default console.
 *
 * @param obj - The value to inspect and display.
 * @example
 * ```ts
 * import { dir } from "console";
 *
 * dir({ status: 200, headers: { "content-type": "application/json" } });
 * ```
 */
export function dir(obj: unknown): void {
  defaultConsole.dir(obj);
}

/**
 * Writes an assertion failure message to stderr when `value` is `false` without
 * throwing an error.
 *
 * @param value - The boolean condition to assert.
 * @param message - Optional failure message appended after `"Assertion failed: "`.
 * @example
 * ```ts
 * import { assert } from "console";
 *
 * assert(items.length > 0, "items must not be empty");
 * ```
 */
export function assert(value: boolean, message?: string): void {
  defaultConsole.assert(value, message);
}

/**
 * Starts a named timer on the default console. Call {@link timeEnd} with the
 * same `label` to log the elapsed milliseconds.
 *
 * @param label - Timer identifier. Defaults to `"default"`.
 * @example
 * ```ts
 * import { time, timeEnd } from "console";
 *
 * time("compute");
 * // ... work ...
 * timeEnd("compute");
 * ```
 */
export function time(label?: string): void {
  defaultConsole.time(label);
}

/**
 * Stops a named timer on the default console and prints the elapsed time to stdout.
 *
 * @param label - Timer identifier. Defaults to `"default"`.
 */
export function timeEnd(label?: string): void {
  defaultConsole.timeEnd(label);
}

/**
 * Increments a named counter on the default console and prints `"<label>: <count>"`
 * to stdout.
 *
 * @param label - Counter identifier. Defaults to `"default"`.
 * @example
 * ```ts
 * import { count, countReset } from "console";
 *
 * count("request"); // "request: 1"
 * count("request"); // "request: 2"
 * countReset("request");
 * ```
 */
export function count(label?: string): void {
  defaultConsole.count(label);
}

/**
 * Resets a named counter on the default console.
 *
 * @param label - Counter identifier. Defaults to `"default"`.
 */
export function countReset(label?: string): void {
  defaultConsole.countReset(label);
}

class ConsoleModule {
  Console = Console;
  log(first?: unknown, ...rest: unknown[]): void {
    log(first, ...rest);
  }
  info(first?: unknown, ...rest: unknown[]): void {
    info(first, ...rest);
  }
  debug(first?: unknown, ...rest: unknown[]): void {
    debug(first, ...rest);
  }
  warn(first?: unknown, ...rest: unknown[]): void {
    warn(first, ...rest);
  }
  error(first?: unknown, ...rest: unknown[]): void {
    error(first, ...rest);
  }
  dir(obj: unknown): void {
    dir(obj);
  }
  assert(value: boolean, message?: string): void {
    assert(value, message);
  }
  time(label?: string): void {
    time(label);
  }
  timeEnd(label?: string): void {
    timeEnd(label);
  }
  count(label?: string): void {
    count(label);
  }
  countReset(label?: string): void {
    countReset(label);
  }
}

/** Default console module object exposing {@link Console} and top-level logging helpers. */
export default new ConsoleModule();
