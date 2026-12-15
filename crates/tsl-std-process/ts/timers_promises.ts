/**
 * Promise-based timer utilities (`timers/promises`).
 *
 * Provides async/await-friendly versions of `setTimeout` and `setImmediate`
 * that resolve with an optional value after the requested delay.
 *
 * @module
 * @example
 * ```ts
 * import { setTimeout } from "timers/promises";
 *
 * const result = await setTimeout(50, "ready");
 * ```
 */

/**
 * Returns a promise that resolves with `value` after at least `delay` milliseconds.
 *
 * If `delay` is omitted, it defaults to `0` milliseconds. The resolved value defaults
 * to `undefined` when `value` is not supplied.
 *
 * @template T - Type of the resolved value.
 * @param delay - Delay in milliseconds before the promise resolves (defaults to `0`).
 * @param value - Optional value with which the returned promise resolves.
 * @returns A promise resolving to `value` once the timer elapses.
 * @example
 * ```ts
 * import { setTimeout } from "timers/promises";
 *
 * await setTimeout(50);
 * const msg = await setTimeout(100, "hello");
 * console.log(msg); // "hello"
 * ```
 */
function _setTimeout(delay?: number): Promise<undefined>;
function _setTimeout<T>(delay: number | undefined, value: T): Promise<T>;
function _setTimeout<T = undefined>(delay?: number, value?: T): Promise<T> | Promise<undefined> {
  const ms = delay !== undefined ? delay : 0;
  if (value === undefined) {
    return new Promise<undefined>((resolve) => {
      setTimeout(() => {
        resolve(undefined);
      }, ms);
    });
  }
  const v = value;
  return new Promise<T>((resolve) => {
    setTimeout(() => {
      resolve(v);
    }, ms);
  });
}

/**
 * Returns a promise that resolves with `value` on the next turn of the event loop.
 *
 * Useful for yielding control back to the event loop during long-running async loops
 * so pending I/O and timers can make progress.
 *
 * @template T - Type of the resolved value.
 * @param value - Optional value with which the returned promise resolves.
 * @returns A promise resolving to `value` after pending I/O callbacks.
 * @example
 * ```ts
 * import { setImmediate } from "timers/promises";
 *
 * const token = await setImmediate("next-turn");
 * console.log(token); // "next-turn"
 * ```
 */
function _setImmediate(): Promise<undefined>;
function _setImmediate<T>(value: T): Promise<T>;
function _setImmediate<T = undefined>(value?: T): Promise<T> | Promise<undefined> {
  if (value === undefined) {
    return _setTimeout(0);
  }
  return _setTimeout(0, value);
}

export { _setTimeout as setTimeout, _setImmediate as setImmediate };

class TimersPromises {
  setTimeout(delay?: number): Promise<undefined>;
  setTimeout<T>(delay: number | undefined, value: T): Promise<T>;
  setTimeout<T = undefined>(delay?: number, value?: T): Promise<T> | Promise<undefined> {
    if (value === undefined) {
      return _setTimeout(delay);
    }
    return _setTimeout(delay, value);
  }
  setImmediate(): Promise<undefined>;
  setImmediate<T>(value: T): Promise<T>;
  setImmediate<T = undefined>(value?: T): Promise<T> | Promise<undefined> {
    if (value === undefined) {
      return _setImmediate();
    }
    return _setImmediate(value);
  }
}

/** Default export exposing the Promise-based `setTimeout` and `setImmediate` methods. */
export default new TimersPromises();
