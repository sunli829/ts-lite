// Timers (C6a).
//
// The host's event loop (tokio timers, `ts-lite` crate) calls the callback
// given to `__timerStart`; each timer callback is followed by the
// microtasks it queues.

let __timerId: number = 0;

/** As in Node, delays below 1 ms (and `NaN`) are 1 ms. */
function __timerDelay(ms: number | undefined): number {
  return ms === undefined || !(ms >= 1) ? 1 : ms;
}

function setTimeout(f: () => void, ms?: number): number {
  __timerId++;
  __timerStart(__timerDelay(ms), __timerId, (_: undefined): void => f());
  return __timerId;
}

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

function clearTimeout(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
}

function clearInterval(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
}
