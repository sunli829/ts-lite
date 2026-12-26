/**
 * Built-in {@link Symbol} primitive support, well-known symbols, the global
 * symbol registry (`Symbol.for`, `Symbol.keyFor`), and resource management
 * interfaces ({@link Disposable}, {@link AsyncDisposable}).
 *
 * Each call to `Symbol()` returns a unique symbol compared by identity.
 * Well-known symbols provided on `Symbol` include `Symbol.iterator`,
 * `Symbol.asyncIterator`, `Symbol.dispose`, `Symbol.asyncDispose`, and
 * `Symbol.toStringTag`.
 *
 * @remarks
 * Symbols are guaranteed unique unless retrieved through the global symbol
 * registry (`Symbol.for(key)`). Well-known symbols customize language protocols
 * such as `for...of` iteration, `for await...of` iteration, and explicit
 * resource management (`using` / `await using`).
 *
 * @example
 * ```ts
 * const key = Symbol("secret");
 * const shared = Symbol.for("app.shared");
 * console.log(Symbol.keyFor(shared)); // "app.shared"
 * console.log(Symbol.keyFor(key));    // undefined
 * ```
 *
 * @module
 */

const __symReg = new Map<string, __symbol>();
const __symRev = new Map<__symbol, string>();

class __symbol {
  static readonly iterator: __symbol = new __symbol("Symbol.iterator");
  static readonly asyncIterator: __symbol = new __symbol("Symbol.asyncIterator");
  static readonly dispose: __symbol = new __symbol("Symbol.dispose");
  static readonly asyncDispose: __symbol = new __symbol("Symbol.asyncDispose");
  static readonly toStringTag: __symbol = new __symbol("Symbol.toStringTag");
  constructor(readonly description: string | undefined) {}
  toString(): string {
    return "Symbol(" + (this.description ?? "") + ")";
  }
  static for(key: string): __symbol {
    const existing = __symReg.get(key);
    if (existing !== undefined) {
      return existing;
    }
    const s = new __symbol(key);
    __symReg.set(key, s);
    __symRev.set(s, key);
    return s;
  }
  static keyFor(sym: __symbol): string | undefined {
    return __symRev.get(sym);
  }
}

/**
 * An object holding resources that can be synchronously released via `using`
 * declarations.
 *
 * @remarks
 * When a variable is declared with `using resource = ...`, the runtime invokes
 * `resource[Symbol.dispose]()` automatically in LIFO order when the enclosing
 * block exits, whether normally or via an exception.
 *
 * @example
 * ```ts
 * class Handle implements Disposable {
 *   closed = false;
 *   [Symbol.dispose](): void {
 *     this.closed = true;
 *   }
 * }
 *
 * function run(): void {
 *   using h = new Handle();
 *   // `h[Symbol.dispose]()` runs automatically at the end of `run()`.
 * }
 * ```
 */
interface Disposable {
  /** Releases resources held by this object synchronously. */
  [Symbol.dispose](): void;
}

/**
 * An object holding resources that can be asynchronously released via
 * `await using` declarations.
 *
 * @remarks
 * When a variable is declared with `await using resource = ...` inside an
 * `async` function, the runtime awaits `resource[Symbol.asyncDispose]()`
 * automatically in LIFO order when leaving the enclosing block.
 *
 * @example
 * ```ts
 * class AsyncHandle implements AsyncDisposable {
 *   closed = false;
 *   async [Symbol.asyncDispose](): Promise<void> {
 *     await Promise.resolve();
 *     this.closed = true;
 *   }
 * }
 *
 * async function run(): Promise<void> {
 *   await using h = new AsyncHandle();
 *   // `await h[Symbol.asyncDispose]()` runs automatically on scope exit.
 * }
 * ```
 */
interface AsyncDisposable {
  /**
   * Releases resources held by this object asynchronously.
   *
   * @returns A promise that resolves once cleanup has completed.
   */
  [Symbol.asyncDispose](): Promise<void>;
}

/**
 * Creates a new, unique `symbol` value.
 *
 * Two calls to `Symbol()` always produce distinct symbols, even when given the
 * same description. Use `Symbol.for(key)` to look up or create shared symbols
 * in the global symbol registry.
 *
 * @remarks
 * Static members and properties available on `Symbol`:
 * - `Symbol.for(key: string)` — returns the shared symbol registered under
 *   `key`, creating and storing a new one if none exists yet.
 * - `Symbol.keyFor(sym: symbol)` — returns the string key for a symbol created
 *   via `Symbol.for`, or `undefined` for non-registered symbols (including
 *   symbols created with `Symbol()` and well-known symbols).
 * - `Symbol.iterator` — default synchronous iterator method key (`for...of`).
 * - `Symbol.asyncIterator` — default asynchronous iterator method key (`for await...of`).
 * - `Symbol.dispose` — synchronous resource cleanup method key (`using`).
 * - `Symbol.asyncDispose` — asynchronous resource cleanup method key (`await using`).
 * - `Symbol.toStringTag` — customizes the default string tag of objects.
 *
 * Every symbol exposes a read-only `description: string | undefined` property
 * and a `toString()` method returning `"Symbol(" + (description ?? "") + ")"`.
 *
 * @param description - Optional human-readable description used for debugging and `toString()`.
 * @returns A newly allocated unique symbol.
 *
 * @example
 * Creating distinct local symbols:
 * ```ts
 * const s1 = Symbol("id");
 * const s2 = Symbol("id");
 * console.log(s1 === s2);       // false
 * console.log(s1.description);  // "id"
 * console.log(s1.toString());   // "Symbol(id)"
 * ```
 *
 * @example
 * Sharing symbols through the global symbol registry (`Symbol.for` and `Symbol.keyFor`):
 * ```ts
 * const a = Symbol.for("app.token");
 * const b = Symbol.for("app.token");
 * console.log(a === b);             // true
 * console.log(Symbol.keyFor(a));    // "app.token"
 * console.log(Symbol.keyFor(Symbol("local"))); // undefined
 * ```
 *
 * @example
 * Implementing a custom iterable with `Symbol.iterator`:
 * ```ts
 * class Counter {
 *   constructor(private max: number) {}
 *   *[Symbol.iterator](): Generator<number> {
 *     for (let i = 1; i <= this.max; i++) {
 *       yield i;
 *     }
 *   }
 * }
 * for (const n of new Counter(3)) {
 *   console.log(n); // 1, 2, 3
 * }
 * ```
 */
function Symbol(description?: string): __symbol {
  return new __symbol(description);
}

/**
 * The well-known symbols and the registry functions of {@link Symbol}
 * (`Symbol.for` is `__symbol.for`: `for` cannot name a namespace member).
 */
namespace Symbol {
  /** The method that returns an object's default iterator. */
  export const iterator: __symbol = __symbol.iterator;
  /** The method that returns an object's default async iterator. */
  export const asyncIterator: __symbol = __symbol.asyncIterator;
  /** The method `using` calls to release a resource. */
  export const dispose: __symbol = __symbol.dispose;
  /** The method `await using` calls to release a resource. */
  export const asyncDispose: __symbol = __symbol.asyncDispose;
  /** The property that names an object's type for `toString`. */
  export const toStringTag: __symbol = __symbol.toStringTag;
  /** The key of a symbol from {@link Symbol.for}, else `undefined`. */
  export function keyFor(sym: __symbol): string | undefined {
    return __symbol.keyFor(sym);
  }
}
