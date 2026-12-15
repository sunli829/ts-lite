// Object helpers (S5, C7f): dictionary values/entries/assign and overloaded
// `Object.fromEntries`.

class __Object {
  static assignDict<T>(target: Record<string, T>, src: Record<string, T>): void {
    for (const k in src) {
      target[k] = src[k]!;
    }
  }

}

/**
 * The `Object` functions, written over the static type of their argument:
 * `for...in` over an object with known fields runs the body once per
 * field (so `o[k]` is a field access), over a dictionary once per key.
 */
namespace Object {
  /** The names of the own properties of `o`, in order. */
  export function keys<O>(o: O): string[] {
    const out: string[] = [];
    for (const k in o) {
      out.push(k);
    }
    return out;
  }

  /** The values of the own properties of `o`, in order. */
  export function values<O>(o: O): O[keyof O][] {
    const out: O[keyof O][] = [];
    for (const k in o) {
      out.push(o[k]);
    }
    return out;
  }

  /** `[name, value]` pairs of the own properties of `o`, in order. */
  export function entries<O>(o: O): [string, O[keyof O]][] {
    const out: [string, O[keyof O]][] = [];
    for (const k in o) {
      const e: [string, O[keyof O]] = [k, o[k]];
      out.push(e);
    }
    return out;
  }

  /** Whether `o` has an own property named `key`. */
  export function hasOwn<O>(o: O, key: string | number): boolean {
    const k = typeof key === "number" ? String(key) : key;
    return k in o;
  }

  /**
   * `SameValue`: like `===`, except that `NaN` equals itself and `0`
   * differs from `-0`.
   */
  export function is<T>(a: T, b: T): boolean {
    if (typeof a === "number" && typeof b === "number") {
      if (a === b) {
        return a !== 0 || 1 / a === 1 / b;
      }
      return a !== a && b !== b;
    }
    return a === b;
  }

  /** A dictionary of the `[key, value]` pairs. */
  export function fromEntries<V>(entries: [string, V][]): Record<string, V>;
  export function fromEntries<V>(entries: Map<string, V>): Record<string, V>;
  export function fromEntries<V>(entries: [string, V][] | Map<string, V>): Record<string, V> {
    const out: Record<string, V> = {};
    if (Array.isArray(entries)) {
      for (const e of entries) {
        out[e[0]] = e[1];
      }
    } else {
      for (const e of entries) {
        out[e[0]] = e[1];
      }
    }
    return out;
  }

  /** Returns `o`; objects are not frozen (see the differences document). */
  export function freeze<O>(o: O): O {
    return o;
  }

  /** Returns `o`; objects are not sealed. */
  export function seal<O>(o: O): O {
    return o;
  }

  /** Returns `o`; objects stay extensible. */
  export function preventExtensions<O>(o: O): O {
    return o;
  }
}
