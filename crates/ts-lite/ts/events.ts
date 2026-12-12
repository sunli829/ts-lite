export type EventListener = any;

class ListenerEntry {
  fn: EventListener;
  once: boolean;
  constructor(fn: EventListener, once: boolean) {
    this.fn = fn;
    this.once = once;
  }
}

export class EventEmitter {
  static defaultMaxListeners: number = 10;

  _events: Map<string, ListenerEntry[]>;
  _maxListeners: number;

  constructor() {
    this._events = new Map<string, ListenerEntry[]>();
    this._maxListeners = -1;
  }

  setMaxListeners(n: number): EventEmitter {
    if (n < 0 || Number.isNaN(n)) {
      throw new RangeError(
        `The value of "n" is out of range. It must be a non-negative number. Received ${n}`
      );
    }
    this._maxListeners = n;
    return this;
  }

  getMaxListeners(): number {
    return this._maxListeners >= 0
      ? this._maxListeners
      : EventEmitter.defaultMaxListeners;
  }

  on(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, false, false);
  }

  addListener(eventName: string, listener: EventListener): EventEmitter {
    return this.on(eventName, listener);
  }

  once(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, true, false);
  }

  prependListener(eventName: string, listener: EventListener): EventEmitter {
    return this._add(eventName, listener, false, true);
  }

  prependOnceListener(
    eventName: string,
    listener: EventListener
  ): EventEmitter {
    return this._add(eventName, listener, true, true);
  }

  _add(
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

  off(eventName: string, listener: EventListener): EventEmitter {
    return this.removeListener(eventName, listener);
  }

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

  removeAllListeners(eventName?: string): EventEmitter {
    if (eventName === undefined) {
      this._events.clear();
    } else {
      this._events.delete(eventName);
    }
    return this;
  }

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

  listeners(eventName: string): EventListener[] {
    const list = this._events.get(eventName);
    if (list === undefined) return [];
    const out: EventListener[] = [];
    for (let i = 0; i < list.length; i++) {
      out.push(list[i].fn);
    }
    return out;
  }

  rawListeners(eventName: string): EventListener[] {
    return this.listeners(eventName);
  }

  listenerCount(eventName: string): number {
    const list = this._events.get(eventName);
    return list === undefined ? 0 : f64(list.length);
  }

  eventNames(): string[] {
    const out: string[] = [];
    for (const k of this._events.keys()) {
      out.push(k);
    }
    return out;
  }
}

export function getEventListeners(
  emitter: EventEmitter,
  eventName: string
): EventListener[] {
  return emitter.listeners(eventName);
}

export function listenerCount(
  emitter: EventEmitter,
  eventName: string
): number {
  return emitter.listenerCount(eventName);
}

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

export default EventEmitter;
