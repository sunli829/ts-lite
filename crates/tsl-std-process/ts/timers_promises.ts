/**
 * Promise-based timer utilities (`tsl:timers/promises`).
 *
 * Provides async/await-friendly versions of `setTimeout` and `setImmediate`
 * that resolve with an optional value after the requested delay.
 *
 * @module
 * @example
 * ```ts
 * import { setTimeout } from "tsl:timers/promises";
 *
 * const result = await setTimeout(50, "ready");
 * ```
 */

/**
 * Returns a promise that resolves with `value` after at least `delay` milliseconds.
 *
 * @template T - Type of the resolved value.
 * @param delay - Delay in milliseconds (defaults to `0`).
 * @param value - Value with which the returned promise resolves.
 * @returns A promise resolving to `value` once the timer elapses.
 * @example
 * ```ts
 * const msg = await setTimeout(100, "hello");
 * ```
 */
function _setTimeout<T = undefined>(delay?: number, value?: T): Promise<T> {
  return new Promise<T>((resolve) => {
    setTimeout(() => {
      resolve(value as T);
    }, delay !== undefined ? delay : 0);
  });
}

/**
 * Returns a promise that resolves with `value` on the next turn of the event loop.
 *
 * @template T - Type of the resolved value.
 * @param value - Value with which the returned promise resolves.
 * @returns A promise resolving to `value` after pending I/O callbacks.
 */
function _setImmediate<T = undefined>(value?: T): Promise<T> {
  return _setTimeout<T>(0, value);
}

export { _setTimeout as setTimeout, _setImmediate as setImmediate };

class TimersPromises {
  setTimeout<T = undefined>(delay?: number, value?: T): Promise<T> {
    return _setTimeout<T>(delay, value);
  }
  setImmediate<T = undefined>(value?: T): Promise<T> {
    return _setImmediate<T>(value);
  }
}

/** Default export exposing the Promise-based `setTimeout` and `setImmediate` methods. */
export default new TimersPromises();
