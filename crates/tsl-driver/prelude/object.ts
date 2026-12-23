// The `Object` functions (S5, C7f, design doc 11.14 D4).

import { define as __objectDefine, ownKeys as __ownKeys } from "native:object";

/**
 * `{ ...src }` for a value of a type without known properties (`object`,
 * `unknown`; design doc 11.17): the own enumerable properties of `src`
 * copied into `target`, except `skip` (those written after the spread).
 * Declared fields are written converted to their types (a value of another
 * type throws a `TypeError`), other properties go to the dynamic area.
 */
function __spreadInto(target: any, src: unknown, skip: string[]): void {
  if (src === null || src === undefined) {
    return;
  }
  const from: any = src;
  for (const key of __ownKeys(src)) {
    if (!skip.includes(key)) {
      target[key] = from[key];
    }
  }
}

/**
 * A property's description for `Object.defineProperty`: a data property
 * (`value`) or an accessor property (`get` / `set`). `configurable` and
 * `writable` are accepted and not enforced (see the differences document).
 */
interface PropertyDescriptor {
  configurable?: boolean;
  enumerable?: boolean;
  value?: any;
  writable?: boolean;
  get?(): any;
  set?(v: any): void;
}

/** Property descriptions by name, for `Object.defineProperties`. */
type PropertyDescriptorMap = Record<string, PropertyDescriptor>;

/**
 * The `Object` functions, written over the static type of their argument:
 * `for...in` over an object with known fields runs the body once per
 * field (so `o[k]` is a field access), over a dictionary once per key.
 */
/**
 * `Object.prototype.hasOwnProperty`, used through `call` / `apply` (as
 * `Object.prototype.hasOwnProperty.call(o, key)`): whether `o` has an own
 * enumerable property named `key`, a declared one or one of its dynamic
 * area (design doc 11.17).
 */
interface __HasOwnProperty {
  call(o: unknown, key: string | number): boolean;
  apply(o: unknown, args: [string | number]): boolean;
}

/** `Object.prototype`: only `hasOwnProperty` (see the differences document). */
interface __ObjectPrototype {
  readonly hasOwnProperty: __HasOwnProperty;
}

function __hasOwnProperty(o: unknown, key: string | number): boolean {
  if (o === null || o === undefined) {
    throw new TypeError("Cannot convert undefined or null to object");
  }
  const k = typeof key === "number" ? String(key) : key;
  return __ownKeys(o).includes(k);
}

namespace Object {
  /** The prototype of objects: only `hasOwnProperty`, through `call` / `apply`. */
  export const prototype: __ObjectPrototype = {
    hasOwnProperty: {
      call(o: unknown, key: string | number): boolean {
        return __hasOwnProperty(o, key);
      },
      apply(o: unknown, args: [string | number]): boolean {
        return __hasOwnProperty(o, args[0]);
      },
    },
  };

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

  /**
   * Defines property `key` of `o` as `desc` describes, outside the
   * properties its type declares: in the object's dynamic area (design
   * doc 11.17), read by name where a type without the property was given
   * to the object (`{} as T`).
   */
  export function defineProperty<O>(o: O, key: string | number, desc: PropertyDescriptor): O {
    const get = desc.get;
    const set = desc.set;
    const accessor = get !== undefined || set !== undefined;
    const flags = (accessor ? 1 : 0) + (desc.enumerable === true ? 2 : 0);
    __objectDefine(o, typeof key === "number" ? String(key) : key, desc.value, get, set, i32(flags));
    return o;
  }

  /** Defines the properties `props` describes (see `defineProperty`). */
  export function defineProperties<O>(o: O, props: PropertyDescriptorMap): O {
    for (const key of Object.keys(props)) {
      const desc = props[key];
      if (desc !== undefined) {
        defineProperty(o, key, desc);
      }
    }
    return o;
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
