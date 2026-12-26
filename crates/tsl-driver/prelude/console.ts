/**
 * `console`: printing values to standard output and standard error.
 *
 * @remarks
 * The arguments are joined by spaces: strings as they are, bigints with an
 * `n` suffix, other values as Node shows them (`util.inspect`). `log`,
 * `info` and `debug` print to standard output, `error` and `warn` to
 * standard error (native primitives, `native:console`).
 *
 * @example
 * ```ts
 * console.log("sum", 1 + 2, [1, 2], { a: 1 });
 * ```
 *
 * @module
 */

import {
  log as __console_log,
  error as __console_error,
  inspect as __console_inspect,
} from "native:console";

/** `value` as `console.log` shows it. */
function __console_text(value: unknown): string {
  return typeof value === "string" ? value : __console_inspect(value);
}

namespace console {
  /** Prints `data` to standard output. */
  export function log(...data: unknown[]): void {
    let s = "";
    let sep = "";
    for (const x of data) {
      s += sep + __console_text(x);
      sep = " ";
    }
    __console_log(s);
  }

  /** Prints `data` to standard output (the same as `log`). */
  export function info(...data: unknown[]): void {
    let s = "";
    let sep = "";
    for (const x of data) {
      s += sep + __console_text(x);
      sep = " ";
    }
    __console_log(s);
  }

  /** Prints `data` to standard output (the same as `log`). */
  export function debug(...data: unknown[]): void {
    let s = "";
    let sep = "";
    for (const x of data) {
      s += sep + __console_text(x);
      sep = " ";
    }
    __console_log(s);
  }

  /** Prints `data` to standard error. */
  export function error(...data: unknown[]): void {
    let s = "";
    let sep = "";
    for (const x of data) {
      s += sep + __console_text(x);
      sep = " ";
    }
    __console_error(s);
  }

  /** Prints `data` to standard error (the same as `error`). */
  export function warn(...data: unknown[]): void {
    let s = "";
    let sep = "";
    for (const x of data) {
      s += sep + __console_text(x);
      sep = " ";
    }
    __console_error(s);
  }
}
