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
 * @example
 * ```ts
 * const key = Symbol("secret");
 * const shared = Symbol.for("app.shared");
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
 * @example
 * ```ts
 * class Handle implements Disposable {
 *   [Symbol.dispose](): void {
 *     // release resource
 *   }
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
 * @example
 * ```ts
 * class AsyncHandle implements AsyncDisposable {
 *   async [Symbol.asyncDispose](): Promise<void> {
 *     // release resource asynchronously
 *   }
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
 * @param description - Optional human-readable description used for debugging and `toString()`.
 * @returns A newly allocated unique symbol.
 *
 * @example
 * ```ts
 * const s1 = Symbol("id");
 * const s2 = Symbol("id");
 * // s1 !== s2
 * ```
 */
function Symbol(description?: string): __symbol {
  return new __symbol(description);
}
