/**
 * Built-in scheduling timers (`setTimeout`, `setInterval`, `clearTimeout`, and
 * `clearInterval`) backed by the host event loop.
 *
 * Each timer callback runs on the host event loop and is followed by draining
 * any microtasks it queues. Delays below `1` ms (or `NaN` / `undefined`) are
 * clamped to `1` ms.
 *
 * @example
 * ```ts
 * const id = setTimeout(() => {
 *   console.log("fired");
 * }, 50);
 * clearTimeout(id);
 * ```
 *
 * @module
 */

let __timerId: number = 0;

/** As in Node, delays below 1 ms (and `NaN`) are 1 ms. */
function __timerDelay(ms: number | undefined): number {
  return ms === undefined || !(ms >= 1) ? 1 : ms;
}

/**
 * Schedules a callback to be invoked once after the specified delay.
 *
 * @param f - Callback function to execute when the timer expires.
 * @param ms - Delay in milliseconds before invocation. Values less than `1`, `NaN`, or omitted default to `1` ms.
 * @returns Numeric timer identifier that can be passed to {@link clearTimeout}.
 *
 * @example
 * ```ts
 * setTimeout(() => console.log("done"), 100);
 * ```
 */
function setTimeout(f: () => void, ms?: number): number {
  __timerId++;
  __timerStart(__timerDelay(ms), __timerId, (_: undefined): void => f());
  return __timerId;
}

/**
 * Schedules a callback to be invoked repeatedly at a fixed delay interval.
 *
 * @param f - Callback function to execute on each interval tick.
 * @param ms - Interval delay in milliseconds. Values less than `1`, `NaN`, or omitted default to `1` ms.
 * @returns Numeric timer identifier that can be passed to {@link clearInterval}.
 *
 * @example
 * ```ts
 * let ticks = 0;
 * const id = setInterval(() => {
 *   ticks++;
 *   if (ticks === 3) clearInterval(id);
 * }, 25);
 * ```
 */
function setInterval(f: () => void, ms?: number): number {
  __timerId++;
  const id = __timerId;
  const d = __timerDelay(ms);
  function tick(_: undefined): void {
    __timerStart(d, id, tick);
    f();
  }
  __timerStart(d, id, tick);
  return id;
}

/**
 * Cancels a pending timeout previously created by {@link setTimeout}.
 *
 * Passing `undefined` or an unrecognized/already-fired ID is a no-op.
 *
 * @param id - Timer identifier returned by {@link setTimeout}.
 */
function clearTimeout(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
}

/**
 * Cancels a repeating interval previously created by {@link setInterval}.
 *
 * Passing `undefined` or an unrecognized ID is a no-op.
 *
 * @param id - Timer identifier returned by {@link setInterval}.
 */
function clearInterval(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
}
