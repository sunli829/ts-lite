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
export type EventListener = any;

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
   * @param n - Non-negative maximum listener count (`0` or `Infinity` for unlimited).
   * @returns This `EventEmitter` instance for chaining.
   * @throws {RangeError} If `n` is negative or `NaN`.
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
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked whenever the event is emitted.
   * @returns This `EventEmitter` instance for chaining.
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
   * Adds a one-time listener for `eventName` that is automatically removed before invocation.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked at most once when the event is next emitted.
   * @returns This `EventEmitter` instance for chaining.
   */
  once(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, true, false);
  }

  /**
   * Prepends a listener to the beginning of the listeners list for `eventName`.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked before subsequently added listeners.
   * @returns This `EventEmitter` instance for chaining.
   */
  prependListener(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, false, true);
  }

  /**
   * Prepends a one-time listener to the beginning of the listeners list for `eventName`.
   *
   * @param eventName - Name of the event to listen for.
   * @param listener - Callback invoked at most once before subsequently added listeners.
   * @returns This `EventEmitter` instance for chaining.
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
   * Alias for {@link removeListener}.
   *
   * @param eventName - Name of the event.
   * @param listener - Listener function to remove.
   * @returns This `EventEmitter` instance for chaining.
   */
  off(eventName: string, listener: EventListener): EventEmitter {
    return this.removeListener(eventName, listener);
  }

  /**
   * Removes the most recently added occurrence of `listener` for `eventName`.
   *
   * Emits a `"removeListener"` event if any `"removeListener"` listeners are registered.
   *
   * @param eventName - Name of the event.
   * @param listener - Listener function to remove.
   * @returns This `EventEmitter` instance for chaining.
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
   * Removes all listeners, or all listeners registered for a specific `eventName`.
   *
   * @param eventName - Optional event name whose listeners should be cleared. When omitted, all events are cleared.
   * @returns This `EventEmitter` instance for chaining.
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
   * Synchronously invokes each listener registered for `eventName` in order, forwarding `args`.
   *
   * @param eventName - Name of the event to emit.
   * @param args - Arguments passed to each listener.
   * @returns `true` if the event had at least one listener; otherwise `false`.
   * @throws {Error} If `eventName` is `"error"` and no `"error"` listeners are registered.
   */
  emit(eventName: string, ...args: any[]): boolean {
    const list = this._events.get(eventName);
    if (list === undefined || list.length === 0) {
      if (eventName === "error") {
        if (args.length > 0 && args[0] instanceof Error) {
          throw args[0];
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
      if (args.length === 0) {
        entry.fn();
      } else if (args.length === 1) {
        entry.fn(args[0]);
      } else if (args.length === 2) {
        entry.fn(args[0], args[1]);
      } else if (args.length === 3) {
        entry.fn(args[0], args[1], args[2]);
      } else if (args.length === 4) {
        entry.fn(args[0], args[1], args[2], args[3]);
      } else if (args.length === 5) {
        entry.fn(args[0], args[1], args[2], args[3], args[4]);
      } else {
        entry.fn(args[0], args[1], args[2], args[3], args[4], args[5]);
      }
    }
    return true;
  }

  /**
   * Returns a copy of the array of listeners currently registered for `eventName`.
   *
   * @param eventName - Name of the event.
   * @returns An array of listener functions.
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
   * Returns an array of event names for which this emitter has registered listeners.
   *
   * @returns An array of registered event names.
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
 * Creates a `Promise` that resolves with an array of the arguments emitted the next
 * time `emitter` emits `eventName`, or rejects if `"error"` is emitted first.
 *
 * @param emitter - Target {@link EventEmitter} instance.
 * @param eventName - Name of the event to await.
 * @returns A promise resolving to the emitted argument list.
 * @example
 * ```ts
 * import { EventEmitter, once } from "events";
 *
 * const ee = new EventEmitter();
 * const wait = once(ee, "done");
 * ee.emit("done", 42);
 * const [value] = await wait; // 42
 * ```
 */
export function once(
  emitter: EventEmitter,
  eventName: string
): Promise<any[]> {
  return new Promise<any[]>((resolve, reject) => {
    let onEvent: EventListener = () => {};
    const onError = (err: any) => {
      emitter.removeListener(eventName, onEvent);
      reject(err);
    };
    onEvent = (...args: any[]) => {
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
