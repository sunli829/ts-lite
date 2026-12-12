/**
 * Console logging, formatting, assertions, timers, and counters for `tsl:console`.
 *
 * Provides a configurable {@link Console} class that writes to custom output
 * streams or process stdout/stderr, as well as top-level convenience functions
 * backed by a default console instance.
 *
 * @example
 * ```ts
 * import { log, time, timeEnd, Console } from "tsl:console";
 *
 * time("work");
 * log("Hello, %s!", "ts-lite");
 * timeEnd("work");
 * ```
 *
 * @module
 */

import * as _core from "host:tsl_std_core";
import { format, inspect } from "tsl:util";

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
 * import { Console } from "tsl:console";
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

  _writeOut(line: string): void {
    const s = line + "\n";
    if (this._stdout !== null) {
      this._stdout.write(s);
    } else {
      _core.writeStdout(s);
    }
  }

  _writeErr(line: string): void {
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
   * Supports `printf`-style placeholders via `format` from `tsl:util`.
   * Calling with no arguments prints an empty line.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to format or append.
   */
  log(first?: any, ...rest: any[]): void {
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
  info(first?: any, ...rest: any[]): void {
    this.log(first, ...rest);
  }

  /**
   * Alias for {@link Console.log}. Prints a formatted debug message to stdout.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to format or append.
   */
  debug(first?: any, ...rest: any[]): void {
    this.log(first, ...rest);
  }

  /**
   * Formats and prints a warning message followed by a newline to stderr.
   *
   * Calling with no arguments prints an empty line to stderr.
   *
   * @param first - Optional format string or initial value to log.
   * @param rest - Additional values to format or append.
   */
  warn(first?: any, ...rest: any[]): void {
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
  error(first?: any, ...rest: any[]): void {
    this.warn(first, ...rest);
  }

  /**
   * Prints a string representation of `obj` produced by `inspect` to stdout.
   *
   * @param obj - The value to inspect and display.
   */
  dir(obj: any): void {
    this._writeOut(inspect(obj));
  }

  /**
   * Writes an assertion failure message to stderr when `value` is `false`.
   *
   * Does nothing when `value` is `true`.
   *
   * @param value - The boolean condition to assert.
   * @param message - Optional failure message appended after `"Assertion failed: "`.
   */
  assert(value: boolean, message?: string): void {
    if (!value) {
      this._writeErr(
        message !== undefined ? `Assertion failed: ${message}` : "Assertion failed"
      );
    }
  }

  /**
   * Starts a timer identified by `label` to measure elapsed milliseconds.
   *
   * @param label - Timer identifier. Defaults to `"default"`.
   */
  time(label?: string): void {
    const key = label !== undefined ? label : "default";
    this._timers.set(key, Date.now());
  }

  /**
   * Stops a timer started with {@link Console.time} and prints the elapsed
   * duration in milliseconds to stdout.
   *
   * Does nothing if no active timer exists for `label`.
   *
   * @param label - Timer identifier. Defaults to `"default"`.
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
   * Increments an internal counter for `label` and prints `"<label>: <count>"`
   * to stdout.
   *
   * @param label - Counter identifier. Defaults to `"default"`.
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
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function log(first?: any, ...rest: any[]): void {
  defaultConsole.log(first, ...rest);
}

/**
 * Prints an informational message to stdout using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function info(first?: any, ...rest: any[]): void {
  defaultConsole.info(first, ...rest);
}

/**
 * Prints a debug message to stdout using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function debug(first?: any, ...rest: any[]): void {
  defaultConsole.debug(first, ...rest);
}

/**
 * Formats and prints a warning message to stderr using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function warn(first?: any, ...rest: any[]): void {
  defaultConsole.warn(first, ...rest);
}

/**
 * Formats and prints an error message to stderr using the default console.
 *
 * @param first - Optional format string or initial value to log.
 * @param rest - Additional values to format or append.
 */
export function error(first?: any, ...rest: any[]): void {
  defaultConsole.error(first, ...rest);
}

/**
 * Inspects `obj` and prints its formatted representation to stdout using the default console.
 *
 * @param obj - The value to inspect and display.
 */
export function dir(obj: any): void {
  defaultConsole.dir(obj);
}

/**
 * Writes an assertion failure message to stderr when `value` is `false`.
 *
 * @param value - The boolean condition to assert.
 * @param message - Optional failure message appended after `"Assertion failed: "`.
 */
export function assert(value: boolean, message?: string): void {
  defaultConsole.assert(value, message);
}

/**
 * Starts a named timer on the default console.
 *
 * @param label - Timer identifier. Defaults to `"default"`.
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
 * Increments a named counter on the default console and prints its current value to stdout.
 *
 * @param label - Counter identifier. Defaults to `"default"`.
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
  log(first?: any, ...rest: any[]): void {
    log(first, ...rest);
  }
  info(first?: any, ...rest: any[]): void {
    info(first, ...rest);
  }
  debug(first?: any, ...rest: any[]): void {
    debug(first, ...rest);
  }
  warn(first?: any, ...rest: any[]): void {
    warn(first, ...rest);
  }
  error(first?: any, ...rest: any[]): void {
    error(first, ...rest);
  }
  dir(obj: any): void {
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
