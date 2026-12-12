/**
 * Callback-based timer scheduling utilities (`timers`).
 *
 * Provides Node.js-compatible `setTimeout`, `clearTimeout`, `setInterval`,
 * `clearInterval`, `setImmediate`, and `clearImmediate` functions.
 *
 * @module
 * @example
 * ```ts
 * import * as timers from "timers";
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
 * The callback is invoked once after the specified delay has elapsed. Because timers
 * run on the event loop, the actual delay may be slightly longer if synchronous work
 * blocks the thread. Pass the returned identifier to {@link clearTimeout} to cancel
 * execution before it fires.
 *
 * @param callback - Function to invoke when the timer expires.
 * @param delay - Delay in milliseconds before firing (defaults to `0`).
 * @returns Numeric timer identifier that can be passed to {@link clearTimeout}.
 * @example
 * ```ts
 * import { setTimeout, clearTimeout } from "timers";
 *
 * const id = setTimeout(() => {
 *   console.log("done");
 * }, 100);
 * // Cancel if no longer needed:
 * clearTimeout(id);
 * ```
 */
function _setTimeout(callback: () => void, delay?: number): number {
  return setTimeout(callback, delay !== undefined ? delay : 0);
}

/**
 * Cancels a timeout previously created by {@link setTimeout}.
 *
 * Safely does nothing if `id` is `undefined`, invalid, or refers to a timer that
 * has already fired or been cancelled.
 *
 * @param id - Timer identifier returned by {@link setTimeout}.
 * @example
 * ```ts
 * import { setTimeout, clearTimeout } from "timers";
 *
 * const timer = setTimeout(() => console.log("never runs"), 500);
 * clearTimeout(timer);
 * ```
 */
function _clearTimeout(id?: number): void {
  clearTimeout(id);
}

/**
 * Schedules a callback to execute repeatedly every `delay` milliseconds.
 *
 * Continues invoking `callback` on each interval until cancelled with
 * {@link clearInterval}. If `delay` is omitted, defaults to `1` millisecond.
 *
 * @param callback - Function to invoke on each interval tick.
 * @param delay - Interval duration in milliseconds (defaults to `1`).
 * @returns Numeric timer identifier that can be passed to {@link clearInterval}.
 * @example
 * ```ts
 * import { setInterval, clearInterval } from "timers";
 *
 * let count = 0;
 * const id = setInterval(() => {
 *   count++;
 *   if (count >= 3) {
 *     clearInterval(id);
 *   }
 * }, 50);
 * ```
 */
function _setInterval(callback: () => void, delay?: number): number {
  return setInterval(callback, delay !== undefined ? delay : 1);
}

/**
 * Cancels a repeating interval previously created by {@link setInterval}.
 *
 * Safely does nothing if `id` is `undefined` or already cleared.
 *
 * @param id - Interval identifier returned by {@link setInterval}.
 * @example
 * ```ts
 * import { setInterval, clearInterval } from "timers";
 *
 * const id = setInterval(() => console.log("tick"), 100);
 * clearInterval(id);
 * ```
 */
function _clearInterval(id?: number): void {
  clearInterval(id);
}

/**
 * Schedules a callback to execute on the next turn of the event loop.
 *
 * Equivalent to scheduling a `0` ms timer; executes after currently queued
 * microtasks and pending I/O events. Can be cancelled before it runs using
 * {@link clearImmediate}.
 *
 * @param callback - Function to invoke on the next event-loop turn.
 * @returns Numeric timer identifier that can be passed to {@link clearImmediate}.
 * @example
 * ```ts
 * import { setImmediate } from "timers";
 *
 * setImmediate(() => {
 *   console.log("runs on the next event loop turn");
 * });
 * ```
 */
export function setImmediate(callback: () => void): number {
  return setTimeout(callback, 0);
}

/**
 * Cancels an immediate callback previously scheduled by {@link setImmediate}.
 *
 * Safely does nothing if `id` is `undefined` or the callback has already executed.
 *
 * @param id - Immediate identifier returned by {@link setImmediate}.
 * @example
 * ```ts
 * import { setImmediate, clearImmediate } from "timers";
 *
 * const id = setImmediate(() => console.log("cancelled"));
 * clearImmediate(id);
 * ```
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

/** Default export exposing all `timers` functions on a single module object. */
export default new TimersModule();
