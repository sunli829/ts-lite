/**
 * Callback-based timer scheduling utilities (`tsl:timers`).
 *
 * Provides Node.js-compatible `setTimeout`, `clearTimeout`, `setInterval`,
 * `clearInterval`, `setImmediate`, and `clearImmediate` functions.
 *
 * @module
 * @example
 * ```ts
 * import * as timers from "tsl:timers";
 *
 * const id = timers.setTimeout(() => {
 *   console.log("fired");
 * }, 50);
 * timers.clearTimeout(id);
 * ```
 */

/**
 * Schedules a one-shot callback to execute after at least `delay` milliseconds.
 *
 * @param callback - Function to invoke when the timer expires.
 * @param delay - Delay in milliseconds (defaults to `0`).
 * @returns Numeric timer identifier that can be passed to {@link clearTimeout}.
 * @example
 * ```ts
 * setTimeout(() => console.log("done"), 100);
 * ```
 */
function _setTimeout(callback: () => void, delay?: number): number {
  return setTimeout(callback, delay !== undefined ? delay : 0);
}

/**
 * Cancels a timeout previously created by {@link setTimeout}.
 *
 * @param id - Timer identifier to cancel. No-op if `undefined` or already completed.
 */
function _clearTimeout(id?: number): void {
  clearTimeout(id);
}

/**
 * Schedules a callback to execute repeatedly every `delay` milliseconds.
 *
 * @param callback - Function to invoke on each interval tick.
 * @param delay - Interval duration in milliseconds (defaults to `1`).
 * @returns Numeric timer identifier that can be passed to {@link clearInterval}.
 */
function _setInterval(callback: () => void, delay?: number): number {
  return setInterval(callback, delay !== undefined ? delay : 1);
}

/**
 * Cancels a repeating interval previously created by {@link setInterval}.
 *
 * @param id - Interval identifier to cancel. No-op if `undefined` or already cleared.
 */
function _clearInterval(id?: number): void {
  clearInterval(id);
}

/**
 * Schedules a callback to execute on the next turn of the event loop.
 *
 * @param callback - Function to invoke immediately after pending I/O events.
 * @returns Numeric timer identifier that can be passed to {@link clearImmediate}.
 */
export function setImmediate(callback: () => void): number {
  return setTimeout(callback, 0);
}

/**
 * Cancels an immediate callback previously scheduled by {@link setImmediate}.
 *
 * @param id - Immediate identifier to cancel. No-op if `undefined` or already executed.
 */
export function clearImmediate(id?: number): void {
  clearTimeout(id);
}

export {
  _setTimeout as setTimeout,
  _clearTimeout as clearTimeout,
  _setInterval as setInterval,
  _clearInterval as clearInterval,
};

class TimersModule {
  setTimeout(callback: () => void, delay?: number): number {
    return _setTimeout(callback, delay);
  }
  clearTimeout(id?: number): void {
    _clearTimeout(id);
  }
  setInterval(callback: () => void, delay?: number): number {
    return _setInterval(callback, delay);
  }
  clearInterval(id?: number): void {
    _clearInterval(id);
  }
  setImmediate(callback: () => void): number {
    return setImmediate(callback);
  }
  clearImmediate(id?: number): void {
    clearImmediate(id);
  }
}

/** Default export exposing all `tsl:timers` functions on a single module object. */
export default new TimersModule();
