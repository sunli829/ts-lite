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
function _setTimeout<T = void>(delay?: number, value?: T): Promise<T> {
  const ms = delay !== undefined ? delay : 0;
  return new Promise<T>((resolve) => {
    setTimeout(() => {
      // (Without `value`: `undefined`, whatever `T` is, as in Node.js.)
      resolve(value!);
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
 * @returns A promise that resolves with `value` on the next turn of the event loop.
 * @example
 * ```ts
 * import { setImmediate } from "timers/promises";
 *
 * const token = await setImmediate("next-turn");
 * console.log(token); // "next-turn"
 * ```
 */
function _setImmediate<T = void>(value?: T): Promise<T> {
  return _setTimeout<T>(0, value);
}

export { _setTimeout as setTimeout, _setImmediate as setImmediate };

class TimersPromises {
  setTimeout<T = void>(delay?: number, value?: T): Promise<T> {
    return _setTimeout<T>(delay, value);
  }
  setImmediate<T = void>(value?: T): Promise<T> {
    return _setImmediate<T>(value);
  }
}

/** Default export exposing the Promise-based `setTimeout` and `setImmediate` methods. */
export default new TimersPromises();
