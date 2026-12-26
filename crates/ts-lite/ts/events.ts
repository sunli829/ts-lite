/**
 * Node.js-compatible event emitter and listener utilities.
 *
 * Provides the {@link EventEmitter} class for synchronous publish/subscribe event
 * handling along with standalone helpers such as {@link once}, {@link listenerCount},
 * and {@link getEventListeners}.
 *
 * @example
 * ```ts
 * import { EventEmitter } from "events";
 *
 * const emitter = new EventEmitter();
 * emitter.on("data", (msg: string) => console.log(msg));
 * emitter.emit("data", "hello");
 * ```
 *
 * @module
 */

/** Callback function registered to handle an emitted event. */
import { call0, call1, call2, call3, call4, call5, call6 } from "reflect";

export type EventListener = unknown;

/** @internal Calls a listener with `args` (by reflection: listeners take any arguments). */
export function _callListener(fn: EventListener, args: unknown[]): void {
  const a = args;
  switch (a.length) {
    case 0: call0(fn); break;
    case 1: call1(fn, a[0]); break;
    case 2: call2(fn, a[0], a[1]); break;
    case 3: call3(fn, a[0], a[1], a[2]); break;
    case 4: call4(fn, a[0], a[1], a[2], a[3]); break;
    case 5: call5(fn, a[0], a[1], a[2], a[3], a[4]); break;
    default: call6(fn, a[0], a[1], a[2], a[3], a[4], a[5]); break;
  }
}

class ListenerEntry {
  fn: EventListener;
  once: boolean;
  constructor(fn: EventListener, once: boolean) {
    this.fn = fn;
    this.once = once;
  }
}

/**
 * Publish/subscribe event emitter compatible with Node.js `EventEmitter`.
 *
 * Listeners registered for an event name are invoked synchronously in registration
 * order when {@link emit} is called. Emitting `"error"` without any registered
 * `"error"` listener throws an exception.
 *
 * @example
 * ```ts
 * const ee = new EventEmitter();
 * ee.once("ready", () => console.log("ready"));
 * ee.emit("ready");
 * ```
 */
export class EventEmitter {
  /** Default maximum number of listeners per event for newly created emitters. */
  static defaultMaxListeners: number = 10;

  _events: Map<string, ListenerEntry[]>;
  _maxListeners: number;

  /** Creates a new `EventEmitter` instance with no registered listeners. */
  constructor() {
    this._events = new Map<string, ListenerEntry[]>();
    this._maxListeners = -1;
  }

  /**
   * Sets the maximum number of listeners allowed for this emitter instance.
   *
   * Pass `0` or `Infinity` to indicate an unlimited number of listeners.
   *
   * @param n - Non-negative maximum listener count (`0` or `Infinity` for unlimited).
   * @returns This `EventEmitter` instance for chaining.
   * @throws {RangeError} If `n` is negative or `NaN`.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * ee.setMaxListeners(50);
   * console.log(ee.getMaxListeners()); // 50
   * ```
   */
  setMaxListeners(n: number): EventEmitter {
    if (n < 0 || Number.isNaN(n)) {
      throw new RangeError(
        `The value of "n" is out of range. It must be a non-negative number. Received ${n}`
      );
    }
    this._maxListeners = n;
    return this;
  }

  /**
   * Returns the current maximum listener limit for this emitter.
   *
   * Falls back to {@link EventEmitter.defaultMaxListeners} if not explicitly configured.
   *
   * @returns The effective maximum listener count.
   */
  getMaxListeners(): number {
    return this._maxListeners >= 0
      ? this._maxListeners
      : EventEmitter.defaultMaxListeners;
  }

  /**
   * Appends a listener to the end of the listeners list for `eventName`.
   *
   * No deduplication is performed: adding the same function multiple times
   * causes it to be invoked once per registration on each {@link emit}. If any
   * `"newListener"` listeners are registered, `"newListener"` is emitted with
   * `(eventName, listener)` before the listener is added.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked whenever the event is emitted.
   * @returns This `EventEmitter` instance for chaining.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * ee.on("message", (user: string, text: string) => {
   *   console.log(`${user}: ${text}`);
   * });
   * ee.emit("message", "alice", "hello");
   * ```
   */
  on(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, false, false);
  }

  /**
   * Alias for {@link on}.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked whenever the event is emitted.
   * @returns This `EventEmitter` instance for chaining.
   */
  addListener(eventName: string, listener: EventListener): EventEmitter {
    return this.on(eventName, listener);
  }

  /**
   * Adds a one-time listener to the end of the listeners list for `eventName`.
   *
   * The listener is automatically removed right before it is invoked the next
   * time `eventName` is emitted, ensuring it runs at most once even if it
   * recursively emits the same event.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked at most once when the event is next emitted.
   * @returns This `EventEmitter` instance for chaining.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * let calls = 0;
   * ee.once("connect", () => { calls++; });
   * ee.emit("connect");
   * ee.emit("connect");
   * // calls === 1
   * ```
   */
  once(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, true, false);
  }

  /**
   * Prepends a listener to the beginning of the listeners list for `eventName`
   * so that it executes before any previously registered listeners.
   *
   * Emits `"newListener"` before inserting the listener if any `"newListener"`
   * listeners are attached.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked before previously added listeners.
   * @returns This `EventEmitter` instance for chaining.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * const order: string[] = [];
   * ee.on("tick", () => order.push("second"));
   * ee.prependListener("tick", () => order.push("first"));
   * ee.emit("tick");
   * // order is ["first", "second"]
   * ```
   */
  prependListener(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, false, true);
  }

  /**
   * Prepends a one-time listener to the beginning of the listeners list for
   * `eventName`.
   *
   * Executes before previously registered listeners the next time `eventName`
   * is emitted and is removed automatically before invocation.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked at most once before previously added listeners.
   * @returns This `EventEmitter` instance for chaining.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * ee.on("init", () => console.log("regular"));
   * ee.prependOnceListener("init", () => console.log("first-time setup"));
   * ee.emit("init"); // logs "first-time setup", then "regular"
   * ee.emit("init"); // logs "regular"
   * ```
   */
  prependOnceListener(
    eventName: string,
    listener: EventListener
  ): EventEmitter {
    return this._add(eventName, listener, true, true);
  }

  private _add(
    eventName: string,
    listener: EventListener,
    once: boolean,
    prepend: boolean
  ): EventEmitter {
    if (this._events.has("newListener")) {
      this.emit("newListener", eventName, listener);
    }
    let list = this._events.get(eventName);
    if (list === undefined) {
      list = [];
      this._events.set(eventName, list);
    }
    const entry = new ListenerEntry(listener, once);
    if (prepend) {
      list.unshift(entry);
    } else {
      list.push(entry);
    }
    return this;
  }

  /**
   * Alias for {@link removeListener}. Removes the most recently added occurrence
   * of `listener` for `eventName`.
   *
   * @param eventName - Name of the event.
   * @param listener - Listener function to remove.
   * @returns This `EventEmitter` instance for chaining.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * const handler = (n: number) => console.log(n);
   * ee.on("data", handler);
   * ee.off("data", handler);
   * ee.emit("data", 1); // false (no listeners left)
   * ```
   */
  off(eventName: string, listener: EventListener): EventEmitter {
    return this.removeListener(eventName, listener);
  }

  /**
   * Removes the most recently added occurrence of `listener` for `eventName`.
   *
   * If the same listener was registered multiple times, this removes only the
   * last registration (LIFO order). Emits a `"removeListener"` event with
   * `(eventName, listener)` after removal if any `"removeListener"` listeners
   * are registered. Does nothing if `listener` is not found.
   *
   * @param eventName - Name of the event.
   * @param listener - Listener function to remove.
   * @returns This `EventEmitter` instance for chaining.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * const onPing = () => console.log("pong");
   * ee.on("ping", onPing);
   * ee.removeListener("ping", onPing);
   * ```
   */
  removeListener(eventName: string, listener: EventListener): EventEmitter {
    const list = this._events.get(eventName);
    if (list === undefined) return this;
    let idx = -1;
    for (let i = list.length - 1; i >= 0; i--) {
      if (list[i].fn === listener) {
        idx = i;
        break;
      }
    }
    if (idx === -1) return this;
    list.splice(idx, 1);
    if (list.length === 0) {
      this._events.delete(eventName);
    }
    if (this._events.has("removeListener")) {
      this.emit("removeListener", eventName, listener);
    }
    return this;
  }

  /**
   * Removes all listeners across all events, or all listeners registered for a
   * specific `eventName`.
   *
   * @param eventName - Optional event name whose listeners should be cleared.
   *   When omitted, listeners for every event are removed.
   * @returns This `EventEmitter` instance for chaining.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * ee.on("a", () => {}).on("b", () => {});
   * ee.removeAllListeners("a");
   * console.log(ee.eventNames()); // ["b"]
   * ```
   */
  removeAllListeners(eventName?: string): EventEmitter {
    if (eventName === undefined) {
      this._events.clear();
    } else {
      this._events.delete(eventName);
    }
    return this;
  }

  /**
   * Synchronously invokes each listener registered for `eventName` in
   * registration order, forwarding up to 6 positional arguments from `args`.
   *
   * Listeners are snapshotted before invocation so adding or removing listeners
   * during dispatch does not skip or repeat entries in the current cycle.
   * One-time listeners registered via {@link once} or {@link prependOnceListener}
   * are removed before they are called.
   *
   * If `eventName` is `"error"` and no `"error"` listeners are registered, this
   * method throws `args[0]` (if it is an `Error`) or a newly constructed `Error`.
   *
   * @param eventName - Name of the event to emit.
   * @param args - Positional arguments forwarded to each listener.
   * @returns `true` if the event had at least one listener; otherwise `false`.
   * @throws {Error} If `eventName` is `"error"` and no `"error"` listeners are registered.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * ee.on("sum", (a: number, b: number) => console.log(a + b));
   * const hadListeners = ee.emit("sum", 3, 4); // logs 7, returns true
   * const none = ee.emit("other");             // returns false
   * ```
   */
  emit(eventName: string, ...args: unknown[]): boolean {
    const list = this._events.get(eventName);
    if (list === undefined || list.length === 0) {
      if (eventName === "error") {
        const first = args.length > 0 ? args[0] : undefined;
        if (first instanceof Error) {
          throw first;
        }
        const msg =
          args.length > 0
            ? `Unhandled error. (${String(args[0])})`
            : "Unhandled 'error' event";
        throw new Error(msg);
      }
      return false;
    }
    // Snapshot listeners so removals during emit don't skip entries.
    const snapshot: ListenerEntry[] = [];
    for (let i = 0; i < list.length; i++) {
      snapshot.push(list[i]);
    }
    for (let i = 0; i < snapshot.length; i++) {
      const entry = snapshot[i];
      if (entry.once) {
        this.removeListener(eventName, entry.fn);
      }
      _callListener(entry.fn, args);
    }
    return true;
  }

  /**
   * Returns a shallow copy of the array of listeners currently registered for
   * `eventName` in invocation order.
   *
   * Mutating the returned array does not affect the emitter's internal listener list.
   *
   * @param eventName - Name of the event.
   * @returns An array of listener functions (empty if none are registered).
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * const fn = () => {};
   * ee.on("ready", fn);
   * console.log(ee.listeners("ready").length); // 1
   * ```
   */
  listeners(eventName: string): EventListener[] {
    const list = this._events.get(eventName);
    if (list === undefined) return [];
    const out: EventListener[] = [];
    for (let i = 0; i < list.length; i++) {
      out.push(list[i].fn);
    }
    return out;
  }

  /**
   * Returns a copy of the array of raw listeners registered for `eventName`.
   *
   * @param eventName - Name of the event.
   * @returns An array of listener functions.
   */
  rawListeners(eventName: string): EventListener[] {
    return this.listeners(eventName);
  }

  /**
   * Returns the number of listeners currently registered for `eventName`.
   *
   * @param eventName - Name of the event.
   * @returns The count of registered listeners.
   */
  listenerCount(eventName: string): number {
    const list = this._events.get(eventName);
    return list === undefined ? 0 : f64(list.length);
  }

  /**
   * Returns an array of event names for which this emitter currently has at
   * least one registered listener.
   *
   * @returns An array of registered event names.
   * @example
   * ```ts
   * import { EventEmitter } from "events";
   *
   * const ee = new EventEmitter();
   * ee.on("open", () => {}).on("close", () => {});
   * console.log(ee.eventNames()); // ["open", "close"]
   * ```
   */
  eventNames(): string[] {
    const out: string[] = [];
    for (const k of this._events.keys()) {
      out.push(k);
    }
    return out;
  }
}

/**
 * Returns a copy of the listeners registered for `eventName` on `emitter`.
 *
 * @param emitter - Target {@link EventEmitter} instance.
 * @param eventName - Name of the event.
 * @returns An array of listener functions.
 */
export function getEventListeners(
  emitter: EventEmitter,
  eventName: string
): EventListener[] {
  return emitter.listeners(eventName);
}

/**
 * Returns the number of listeners registered for `eventName` on `emitter`.
 *
 * @param emitter - Target {@link EventEmitter} instance.
 * @param eventName - Name of the event.
 * @returns The count of registered listeners.
 */
export function listenerCount(
  emitter: EventEmitter,
  eventName: string
): number {
  return emitter.listenerCount(eventName);
}

/**
 * Creates a `Promise` that resolves with an array of the arguments emitted the
 * next time `emitter` emits `eventName`, or rejects if an `"error"` event is
 * emitted first.
 *
 * When `eventName` is `"error"`, the promise resolves (rather than rejects)
 * with the emitted error arguments. Temporary listeners on both `eventName` and
 * `"error"` are automatically cleaned up once the promise settles.
 *
 * @param emitter - Target {@link EventEmitter} instance.
 * @param eventName - Name of the event to await.
 * @returns A promise resolving to an array of all arguments passed to `emit(eventName, ...)`.
 * @example
 * ```ts
 * import { EventEmitter, once } from "events";
 *
 * const ee = new EventEmitter();
 * const wait = once(ee, "done");
 * ee.emit("done", 42, "ok");
 * const [code, status] = await wait; // 42, "ok"
 * ```
 */
export function once(
  emitter: EventEmitter,
  eventName: string
): Promise<unknown[]> {
  return new Promise<unknown[]>((resolve, reject) => {
    let onEvent: EventListener = () => {};
    const onError = (err: Error) => {
      emitter.removeListener(eventName, onEvent);
      reject(err);
    };
    onEvent = (...args: unknown[]) => {
      if (eventName !== "error") {
        emitter.removeListener("error", onError);
      }
      resolve(args);
    };
    emitter.once(eventName, onEvent);
    if (eventName !== "error") {
      emitter.once("error", onError);
    }
  });
}

/** Default export referencing {@link EventEmitter}. */
export default EventEmitter;
