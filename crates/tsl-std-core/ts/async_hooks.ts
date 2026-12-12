// Strongly-typed `AsyncLocalStorage<T>` for `node:async_hooks`.

export class AsyncLocalStorage<T> {
  _hasStore: boolean = false;
  _store: T | undefined = undefined;
  _enabled: boolean = true;

  getStore(): T | undefined {
    if (!this._enabled || !this._hasStore) {
      return undefined;
    }
    return this._store;
  }

  enterWith(store: T): void {
    this._enabled = true;
    this._hasStore = true;
    this._store = store;
  }

  run<R>(store: T, callback: () => R): R {
    const prevEnabled = this._enabled;
    const prevHas = this._hasStore;
    const prevStore = this._store;
    this._enabled = true;
    this._hasStore = true;
    this._store = store;
    try {
      return callback();
    } finally {
      this._enabled = prevEnabled;
      this._hasStore = prevHas;
      this._store = prevStore;
    }
  }

  exit<R>(callback: () => R): R {
    const prevHas = this._hasStore;
    const prevStore = this._store;
    this._hasStore = false;
    this._store = undefined;
    try {
      return callback();
    } finally {
      this._hasStore = prevHas;
      this._store = prevStore;
    }
  }

  disable(): void {
    this._enabled = false;
    this._hasStore = false;
    this._store = undefined;
  }
}
