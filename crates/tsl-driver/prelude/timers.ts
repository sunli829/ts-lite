/**
 * Built-in scheduling timers (`setTimeout`, `setInterval`, `clearTimeout`, and
 * `clearInterval`) backed by the host event loop.
 *
 * Each timer callback runs on the host event loop and is followed by draining
 * any microtasks it queues. Delays below `1` ms (or `NaN` / `undefined`) are
 * clamped to `1` ms.
 *
 * @remarks
 * Timer IDs are monotonically increasing positive numbers shared across
 * `setTimeout` and `setInterval`. Active timers keep the host event loop alive
 * until they fire or are explicitly cancelled with {@link clearTimeout} or
 * {@link clearInterval}.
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
 * @remarks
 * Consistent with Node.js timer semantics, any delay less than `1` ms (including
 * `0`, negative numbers, `NaN`, or omitted) is clamped to `1` ms. Any microtasks
 * (such as promise reactions) queued by `f` are drained immediately after `f`
 * returns.
 *
 * @param f - Callback function to execute when the timer expires, with `args`.
 * @param ms - Delay in milliseconds before invocation. Values less than `1`, `NaN`, or omitted default to `1` ms.
 * @returns Numeric timer identifier that can be passed to {@link clearTimeout}.
 *
 * @example
 * Deferring work and wrapping a delay in a `Promise`:
 * ```ts
 * function delay(ms: number): Promise<void> {
 *   return new Promise<void>((resolve) => {
 *     setTimeout(() => resolve(), ms);
 *   });
 * }
 * await delay(50);
 * ```
 */
function setTimeout(f: (...args: any[]) => void, ms?: number, ...args: any[]): number {
  __timerId++;
  __timerStart(__timerDelay(ms), __timerId, (_: undefined): void => f(...args));
  return __timerId;
}

/**
 * Schedules a callback to be invoked repeatedly at a fixed delay interval.
 *
 * @remarks
 * The next tick is scheduled before `f` executes, and delays below `1` ms (or
 * `NaN` / omitted) are clamped to `1` ms. Always cancel repeating intervals
 * with {@link clearInterval} once finished so the event loop can exit.
 *
 * @param f - Callback function to execute on each interval tick.
 * @param ms - Interval delay in milliseconds. Values less than `1`, `NaN`, or omitted default to `1` ms.
 * @returns Numeric timer identifier that can be passed to {@link clearInterval}.
 *
 * @example
 * Running a periodic task a fixed number of times:
 * ```ts
 * let ticks = 0;
 * const id = setInterval(() => {
 *   ticks++;
 *   console.log("tick", ticks);
 *   if (ticks === 3) {
 *     clearInterval(id);
 *   }
 * }, 25);
 * ```
 */
function setInterval(f: (...args: any[]) => void, ms?: number, ...args: any[]): number {
  __timerId++;
  const id = __timerId;
  const d = __timerDelay(ms);
  function tick(_: undefined): void {
    __timerStart(d, id, tick);
    f(...args);
  }
  __timerStart(d, id, tick);
  return id;
}

/**
 * Cancels a pending timeout previously created by {@link setTimeout}.
 *
 * Passing `undefined`, an already-fired timer ID, or an unrecognized ID is a
 * safe no-op.
 *
 * @param id - Timer identifier returned by {@link setTimeout}.
 *
 * @example
 * ```ts
 * const id = setTimeout(() => {
 *   console.log("will not run");
 * }, 1000);
 * clearTimeout(id);
 * ```
 */
function clearTimeout(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
}

/**
 * Cancels a repeating interval previously created by {@link setInterval}.
 *
 * Passing `undefined` or an unrecognized ID is a safe no-op. Calling
 * `clearInterval` from inside the interval callback prevents any subsequent
 * ticks from firing.
 *
 * @param id - Timer identifier returned by {@link setInterval}.
 *
 * @example
 * ```ts
 * const id = setInterval(() => {
 *   console.log("once");
 *   clearInterval(id);
 * }, 10);
 * ```
 */
function clearInterval(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
}
