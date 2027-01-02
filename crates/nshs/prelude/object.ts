// The `Object` functions (S5, C7f, design doc 11.14 D4).

import {
  accessor as __objectAccessor,
  attributes as __objectAttributes,
  arrange as __arrange,
  arrangeAs as __arrangeAs,
  classMethods as __classMethods,
  classNames as __classNames,
  blank as __blank,
  define as __objectDefine,
  hasOwn as __hasOwn,
  ownNames as __ownNames,
  ownAre as __ownAre,
  spread as __objectSpread,
  symbolNames as __symbolNames,
} from "native:object";
import { callMethod0 as __callIterator, fieldNames as __fieldNames, getField as __field } from "reflect";

/**
 * Whether `name` is one of `names`. (`includes` in functions every program has
 * would have it checked for their elements each time one starts.)
 */
function __named(names: readonly string[], name: string): boolean {
  for (let i: i32 = 0; i < names.length; i++) {
    if (names[i] === name) return true;
  }
  return false;
}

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
  const done = skip.length === 0 ? __objectSpread(target, src) : 0;
  if (done < 0) {
    return;
  }
  const from: any = src;
  const names = __fieldNames(src);
  for (let i = done; i < names.length; i++) {
    const key = names[i];
    if (!__named(skip, key)) {
      target[key] = from[key];
    }
  }
  for (const key of __symbolNames(src)) {
    if (!__named(skip, key)) {
      target[key] = from[key];
    }
  }
}

/**
 * Whether a spread of `src` gives the properties its static type says:
 * `names` (see the intrinsic `AnyOwnAre`).
 */
function __spreadIs(src: unknown, names: string): boolean {
  return __ownAre(src, names);
}

/**
 * Gives `target`, an object literal made of the static types of the values
 * spread in it (`sources`), the properties the values have at run time, in
 * the order they are written. `parts`: `.name` for a property written, `*`
 * and the names of `__spreadIs` for the next of the sources. Returns it, or
 * an object without declared fields when one of them cannot hold the value a
 * source gives it (`{ a: 1, ...record }` of a record of strings) and `open`.
 */
function __spreadAll(target: any, sources: unknown[], parts: string[], open: boolean): any {
  if (__arrangeAs(target, sources, parts)) {
    return target;
  }
  const order: string[] = [];
  let free: Record<string, any> | undefined;
  const own: (string[] | undefined)[] = [];
  const told: string[][] = [];
  let n = 0;
  for (const part of parts) {
    if (!part.startsWith("*")) {
      own.push(undefined);
      told.push([]);
      continue;
    }
    told.push(part.slice(1).split("\0"));
    const src = sources[n++];
    own.push(src === null || src === undefined ? [] : __fieldNames(src).concat(__symbolNames(src)));
  }
  n = 0;
  for (let i = 0; i < parts.length; i++) {
    const names = own[i];
    if (names === undefined) {
      const name = parts[i].slice(1);
      if (!__named(order, name)) {
        order.push(name);
      }
      continue;
    }
    const src: any = sources[n++];
    const given = told[i];
    for (const key of names) {
      if (__named(given, "-" + key)) {
        continue;
      }
      if (!__named(order, key)) {
        order.push(key);
      }
      // (The object has those its type says, or what is written after it.
      // One that a later source has besides is given its place here.)
      const tells = (names: string[]) => names.some((n) => n.length > key.length && n.slice(1) === key);
      let has = tells(given);
      for (let k = i + 1; k < parts.length && !has; k++) {
        const later = own[k];
        has = later === undefined ? parts[k] === "." + key : __named(later, key) && tells(told[k]);
      }
      if (has) {
        continue;
      }
      const value: any = src[key];
      if (free === undefined && open) {
        try {
          target[key] = value;
          continue;
        } catch {
          free = __asRecord(target);
        }
      }
      (free ?? target)[key] = value;
    }
  }
  if (free === undefined) {
    __arrange(target, order);
    return target;
  }
  const arranged: Record<string, any> = {};
  for (const key of order) {
    if (key in free) {
      arranged[key] = free[key];
    }
  }
  return arranged;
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
  call(o: unknown, key: string | number | symbol): boolean;
  apply(o: unknown, args: [string | number | symbol]): boolean;
}

/** `Object.prototype.toString`, used through `call`. */
interface __ObjectToString {
  call(o: unknown): string;
}

/** `Object.prototype.isPrototypeOf`, used through `call`. */
interface __IsPrototypeOf {
  call(prototype: any, o: any): boolean;
}

/** `Object.prototype.valueOf`, used through `call`. */
interface __ObjectValueOf {
  call(o: any): any;
}

/**
 * `Object.prototype`: these methods only (see the differences document).
 */
interface __ObjectPrototype {
  readonly hasOwnProperty: __HasOwnProperty;
  readonly propertyIsEnumerable: __HasOwnProperty;
  readonly isPrototypeOf: __IsPrototypeOf;
  readonly valueOf: __ObjectValueOf;
  readonly toString: __ObjectToString;
}

/**
 * A class as `x.constructor` gives it, with its prototype: one object per
 * class (`__classAt`), so that both can be compared.
 */
class __ClassObject {
  readonly prototype: object;
  /** What the class is as a value, if it is one in the program. */
  value: unknown = undefined;
  /** Whether there are several: a class that uses variables of the function
   * around it is another one in each run of that. Its instances have a method
   * that gives theirs. */
  several: boolean = false;

  constructor(
    readonly name: string,
    readonly base: __ClassObject | null,
    /** Its name in the program. */
    readonly key: string,
  ) {
    this.prototype = base === null ? Object.prototype : new __Prototype(this);
  }
}

/** The prototype of the instances of a class. */
class __Prototype {
  /** An object of the class, whose methods the prototype has; `null`: none
   * can be made, of a built-in class. */
  like: any = undefined;
  /** The methods read from that of a built-in class, by name. */
  readonly methods: Record<string, any> = {};

  constructor(readonly of: __ClassObject) {}
}

/** The prototype of the class `of`, for the program: only one that has some
 * looks for methods in them. */
function __prototypeOf(of: __ClassObject): object {
  __ofPrototype = __prototypeMember;
  return of.prototype;
}

/** The names of the properties that the prototype `o` has itself. */
function __prototypeNames(o: __Prototype): string[] {
  const names = ["constructor"];
  for (const method of __classMethods(o.of.key)) {
    const name = __withoutAccessor(method);
    if (!__named(names, name)) names.push(name);
  }
  return names;
}

/** `x` for the accessor `get#x` or `set#x`, one of `__classMethods`. */
function __withoutAccessor(method: string): string {
  return method.startsWith("get#") || method.startsWith("set#") ? method.slice(4) : method;
}

/** The object whose methods the prototype `o` has, if one can be made. */
function __likeOf(o: __Prototype): any {
  if (o.like === undefined) o.like = __blank(o.of.key, __asked);
  return o.like;
}

/**
 * The method `name` of a built-in class `of`, that of the prototype `o`: a
 * function that calls the one of the object it is called on.
 */
function __builtinMethod(o: __Prototype, of: __ClassObject, name: string): any {
  return (o.methods[name] ??= function (this: any, ...args: any[]): any {
    __checkReceiver(this, of, name);
    return this[name](...args);
  });
}

/** Throws unless `self` is an object of the built-in class `of`, whose `name` was called on it. */
function __checkReceiver(self: any, of: __ClassObject, name: string): void {
  const none = self === undefined || self === null || self instanceof __Prototype;
  let has: __ClassObject | null = none ? null : __constructorOf(self);
  while (has !== null && has !== of) has = has.base;
  if (has === null) {
    throw new TypeError(`Method ${of.name}.prototype.${name} called on incompatible receiver ${none && self ? of.name + ".prototype" : self}`);
  }
}

/** The descriptor of property `name`, one that prototype `o` has itself. */
function __prototypeProperty(o: __Prototype, name: string): PropertyDescriptor {
  const methods = __classMethods(o.of.key);
  const get = __named(methods, `get#${name}`);
  const set = __named(methods, `set#${name}`);
  if (!get && !set) {
    const value: any = name === "constructor" ? (o as any)[name] : __prototypeMember(o, name);
    return { value, writable: true, enumerable: false, configurable: true };
  }
  return {
    get: get
      ? function (this: any): any {
        if (__likeOf(o) === null) __checkReceiver(this, o.of, name);
        return this[name];
      }
      : undefined,
    set: set
      ? function (this: any, v: any): void {
        this[name] = v;
      }
      : undefined,
    enumerable: false,
    configurable: true,
  };
}

// Built-in iterators share the Generator representation but not the
// prototype or the receivers that its `next` accepts.
const __iteratorPrototypes: Record<string, object> = {};

function __iteratorPrototype(kind: string): object {
  const known = __iteratorPrototypes[kind];
  if (known !== undefined) return known;
  const next = function (this: unknown): unknown {
    if (!(this instanceof Generator) || __field(this, "kind") !== kind) {
      throw new TypeError(`incompatible receiver for ${kind}.next`);
    }
    return __callIterator(this, "next");
  };
  // A non-enumerable data slot gives `in`, descriptors and own names
  // the same answer without exposing the rest of Generator.prototype.
  const made = {};
  __objectDefine(made, "next", next, undefined, undefined, i32(0));
  __iteratorPrototypes[kind] = made;
  return made;
}

/** `Object.getPrototypeOf(o)`, for comparing only: what is read from it is not looked for in its class. */
function __above(o: any): any {
  if (o === null || o === undefined) {
    throw new TypeError("Cannot convert undefined or null to object");
  }
  if (o instanceof __Prototype) {
    const base = o.of.base;
    return base === null ? null : base.prototype;
  }
  if (o === Object.prototype) return null;
  if (o instanceof Generator) {
    const kind = __field(o, "kind");
    if (typeof kind === "string" && kind !== "") return __iteratorPrototype(kind);
  }
  __asked = o;
  return __constructorOf(o).prototype;
}

/** What prototype `o` of a class has as its property `name`. */
function __prototypeMember(o: any, name: string): any {
  if (!(o instanceof __Prototype)) return undefined;
  for (let of: __ClassObject | null = o.of; of !== null; of = of.base) {
    const methods = __classMethods(of.key);
    const isMethod = __named(methods, name);
    if (isMethod || __named(methods, `get#${name}`) || __named(methods, `set#${name}`)) {
      const like = __likeOf(o);
      if (like !== null) {
        const read: any = like[name];
        return __methodOr(read, like, name);
      }
      if (isMethod) return __builtinMethod(o, of, name);
      // (As the getter does, called on what is no object of the class.)
      throw new TypeError(`Method get ${of.name}.prototype.${name} called on incompatible receiver [object Object]`);
    }
  }
  return undefined;
}

/** The classes asked for, by the names in the program. */
const __classObjects: Record<string, __ClassObject> = {};

/**
 * The class called `names[from]`, followed by its base classes. Those of the
 * prelude only (`__TypedArray` ...) are not seen by programs.
 */
function __classAt(names: string[], from: number): __ClassObject {
  const key = names[from];
  const known = __classObjects[key];
  if (known !== undefined) {
    return known;
  }
  const last = key.slice(key.lastIndexOf(".") + 1);
  const hidden = last === "__ArrayBufferView" || last === "__AnyPromise";
  const base = from + 1 < names.length ? __classAt(names, from + 1) : null;
  if (hidden && base !== null) {
    return base;
  }
  const name = last === "__bigint" ? "BigInt"
    : last === "__symbol" ? "Symbol"
    : last === "__TypedArray" ? "TypedArray"
    : last;
  if (name !== last) {
    return (__classObjects[name] ??= new __ClassObject(name, base, key));
  }
  const made = new __ClassObject(name, base, key);
  __classObjects[key] = made;
  return made;
}

/** The class called `names[0]` (`names`: it and its base classes). */
function __classNamed(names: string[]): __ClassObject {
  return __classAt(names, 0);
}

/** `o.constructor`. */
function __constructorOf(o: unknown): __ClassObject {
  if (o instanceof __Prototype) {
    return o.of;
  }
  if (o === null || o === undefined) {
    throw new TypeError(`Cannot read properties of ${o} (reading 'constructor')`);
  }
  return __classNamed(o === Object.prototype ? ["Object"] : __classNames(o));
}

/** The object whose prototype was asked for last: which instance of a generic class. */
let __asked: any = undefined;

/** A new object of the class of which `o` is the prototype. */
function __blankOf(o: any): any {
  if (o instanceof __Prototype) {
    const made = __blank(o.of.key, __asked);
    if (made !== null) return made;
  }
  throw new TypeError("Object.create takes the prototype of a class or null: other objects are no prototypes");
}

/** `o.constructor` of an `any` value, which may have such a property. */
function __anyConstructor(o: any): any {
  const key: string = "constructor";
  return o !== null && o !== undefined && __hasOwn(o, key) ? o[key] : __constructorOf(o);
}

/** The classes that are values in the program, as of the last call. */
let __classesUsed: unknown[] = [];

/** Notes the values of `classes`: the names of each class and of its base
 * classes, its value, and whether it has several. */
function __useClasses(classes: unknown[]): void {
  if (classes === __classesUsed) return;
  __classesUsed = classes;
  for (let i = 0; i < classes.length; i += 3) {
    const of = __classNamed(classes[i] as string[]);
    if (classes[i + 2] === true) of.several = true;
    else if (of.value === undefined) of.value = classes[i + 1];
  }
}

/** Notes `value`, what the built-in class `name` is as a value. */
function __useBuiltin(name: string, value: unknown): void {
  __classNamed(name === "Object" ? ["Object"] : [name, "Object"]).value = value;
}

/** `__constructorOf(o)` as programs see it: the value of the class, so that it
 * is what the class's name gives. */
function __constructorValue(o: unknown, classes: unknown[]): any {
  __useClasses(classes);
  const of = __constructorOf(o);
  if (of.several && !(o instanceof __Prototype)) {
    const x: any = o;
    return x["#itself"]();
  }
  return of.value === undefined ? of : of.value;
}

/** `__anyConstructor(o)` as programs see it. */
function __anyConstructorValue(o: any, classes: unknown[]): any {
  const key: string = "constructor";
  return o !== null && o !== undefined && __hasOwn(o, key) ? o[key] : __constructorValue(o, classes);
}

/** `o.prototype` of an `any` value. */
function __anyPrototype(o: any, classes: unknown[]): any {
  if (typeof o === "function" && !(o instanceof __ClassObject)) {
    __useClasses(classes);
    for (let i = 0; i < classes.length; i += 3) {
      const of = __classNamed(classes[i] as string[]);
      if (of.value === o) return __prototypeOf(of);
    }
  }
  const key: string = "prototype";
  return o[key];
}

/** Whether `value` is the class `object`, or `itself` (the class's value). */
function __isClass(value: unknown, object: __ClassObject, itself: unknown): boolean {
  return value === object || value === itself || (value !== undefined && value === object.value);
}

/** The built-in classes with a tag of their own, as in `[object Map]`. */
const __TAGGED: string[] = [
  "Array", "Function", "Error", "Boolean", "Number", "String", "Date", "RegExp",
  "Map", "Set", "WeakMap", "WeakSet", "WeakRef", "FinalizationRegistry", "Promise", "Symbol", "BigInt",
  "ArrayBuffer", "DataView", "Generator", "AsyncGenerator",
];

/** `Object.prototype.toString.call(o)`. */
function __objectTag(o: unknown): string {
  if (o === null || o === undefined) {
    return o === null ? "[object Null]" : "[object Undefined]";
  }
  if (typeof o === "object") {
    const tag: any = (o as any)[Symbol.toStringTag];
    if (typeof tag === "string") return `[object ${tag}]`;
  }
  let of: __ClassObject | null = __constructorOf(o);
  while (of !== null) {
    if (of.base !== null && of.base.name === "TypedArray") {
      break;
    }
    if (__named(__TAGGED, of.name)) {
      break;
    }
    of = of.base;
  }
  return `[object ${of === null ? "Object" : of.name}]`;
}

/** The name of the property whose key is `sym` (`prelude/symbol.ts` sets
 * it). */
let __nameOfSymbol: (sym: unknown) => string = () => "";

function __propertyName(key: string | number | symbol): string {
  if (typeof key === "number") {
    return String(key);
  }
  return typeof key === "string" ? key : __nameOfSymbol(key);
}

function __hasOwnProperty(o: unknown, key: string | number | symbol): boolean {
  if (o === null || o === undefined) {
    throw new TypeError("Cannot convert undefined or null to object");
  }
  if (o instanceof __Prototype) return __named(__prototypeNames(o), __propertyName(key));
  return __hasOwn(o, __propertyName(key));
}

Object.prototype.hasOwnProperty = function (this: unknown, key: string | number | symbol): boolean {
  return __hasOwnProperty(this, key);
};
Object.prototype.toString = function (this: unknown): string {
  return String(this);
};

/** Gives `target` the getter `f`, or the setter, of the property `key` of an object literal. */
function __putAccessor(target: any, key: any, f: any, setter: boolean): void {
  __objectDefine(target, __propertyName(key), undefined, setter ? undefined : f, setter ? f : undefined, i32(3));
}

/** What an object of a class or a namespace does where `name`, a function the
 * program calls as one, is assigned. */
function __refuseWrite(name: string): never {
  throw new TypeError(`cannot assign to \`${name}\`: it is not a variable`);
}

/** `Object(value)`, where `Object` is a value. */
function __builtin_Object(value?: any): any {
  if (value === undefined || value === null) {
    return {};
  }
  if (typeof value !== "object" && typeof value !== "function") {
    throw new TypeError("objects of primitive values are not supported");
  }
  return value;
}

/** `new Object(value)`. */
function __newObject(value?: any): any {
  return __builtin_Object(value);
}

/** `value instanceof Object`. */
function __instanceOfObject(value: any): boolean {
  return value !== null && (typeof value === "object" || typeof value === "function");
}

/** The global object as a value: the properties programs add to it, and the
 * globals a program may ask it for (`prelude/globals.ts`). */
const __globalObject: any = {};

/** Sets the own properties of `source` on `target`. */
function __assign(target: any, source: any): void {
  if (source === null || source === undefined) return;
  for (const key of __fieldNames(source)) {
    target[key] = source[key];
  }
  for (const key of __symbolNames(source)) {
    target[key] = source[key];
  }
}

/** `{ ...source }`, of a value whose properties are known only at run time. */
function __asRecord(source: any): Record<string, any> {
  const out: Record<string, any> = {};
  __assign(out, source);
  return out;
}

namespace Object {
  /** The prototype of objects: its methods through `call` / `apply`. */
  export const prototype: __ObjectPrototype = {
    hasOwnProperty: {
      call(o: unknown, key: string | number | symbol): boolean {
        return __hasOwnProperty(o, key);
      },
      apply(o: unknown, args: [string | number | symbol]): boolean {
        return __hasOwnProperty(o, args[0]);
      },
    },
    propertyIsEnumerable: {
      call(o: unknown, key: string | number | symbol): boolean {
        return __isEnumerable(o, key);
      },
      apply(o: unknown, args: [string | number | symbol]): boolean {
        return __isEnumerable(o, args[0]);
      },
    },
    isPrototypeOf: {
      call(prototype: any, o: any): boolean {
        if (o === null || (typeof o !== "object" && typeof o !== "function")) {
          return false;
        }
        let of: any = __above(o);
        while (of !== null && of !== prototype) {
          of = __above(of);
        }
        return of !== null;
      },
    },
    valueOf: {
      call(o: any): any {
        return o;
      },
    },
    toString: {
      call(o: unknown): string {
        return __objectTag(o);
      },
    },
  };

  /**
   * The prototype of `o`'s class: `C.prototype` for an instance of `C`,
   * `Object.prototype` for an object literal, of which it is `null`.
   */
  export function getPrototypeOf(o: any): any {
    __ofPrototype = __prototypeMember;
    return __above(o);
  }

  /**
   * `target`, given the properties of `source`: those it does not declare
   * in its dynamic area (design doc 11.17).
   */
  export function assign<F extends (...args: never[]) => unknown, U>(
    target: F,
    source: U,
  ): F & U;
  export function assign<T extends object, U>(target: T, source: U): T & U;
  export function assign<T extends object, U, V>(
    target: T,
    source1: U,
    source2: V,
  ): T & U & V;
  export function assign<T extends object, U, V, W>(
    target: T,
    source1: U,
    source2: V,
    source3: W,
  ): T & U & V & W;
  export function assign<
    T extends object, U, V, W, X,
  >(target: T, source1: U, source2: V, source3: W, source4: X): T & U & V & W & X;
  export function assign(target: object, ...sources: any[]): any;
  export function assign(target: unknown, ...sources: any[]): any {
    for (const source of sources) {
      __assign(target, source);
    }
    return target;
  }

  /** The names of the own properties of `o`, in order. */
  export function keys<O>(o: O): string[] {
    if (o === null || o === undefined) {
      throw new TypeError("Cannot convert undefined or null to object");
    }
    return __fieldNames(o);
  }

  /**
   * The values of the own properties of `o`, in order. One of another type
   * than those of `o` have (`JSON.parse` gave it) is a `TypeError`.
   */
  export function values<O>(o: O): __ValueOf<O>[] {
    return entries(o).map((e) => e[1]);
  }

  /** `[name, value]` pairs of the own properties of `o`, as {@link values}. */
  export function entries<O>(o: O): [string, __ValueOf<O>][] {
    const out: [string, __ValueOf<O>][] = [];
    const from: any = o;
    for (const k of keys(o)) {
      const value: any = from[k];
      let e: [string, __ValueOf<O>] | undefined;
      try {
        e = [k, value as __ValueOf<O>];
      } catch (error) {
        if (!(error instanceof TypeError)) throw error;
      }
      const got: any = e?.[1];
      if (e === undefined || typeof got !== typeof value) {
        const is = value === null ? "null" : typeof value;
        throw new TypeError(`property \`${k}\` (${is}) is of another type than the object's properties: take the object as \`any\``);
      }
      out.push(e);
    }
    return out;
  }

  /** Whether `o` has an own property named `key`. */
  export function hasOwn<O>(o: O, key: string | number | symbol): boolean {
    return __hasOwnProperty(o, key);
  }

  /**
   * `SameValue`: like `===`, except that `NaN` equals itself and `0`
   * differs from `-0`.
   */
  export function is(a: unknown, b: unknown): boolean {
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
  export function fromEntries<V>(entries: Iterable<readonly [string, V]>): Record<string, V>;
  export function fromEntries<V>(entries: Iterable<readonly [string | number | symbol, V]>): Record<string, V>;
  export function fromEntries(entries: Iterable<any>): any;
  export function fromEntries(entries: any): any;
  export function fromEntries<V>(entries: any): Record<string, V> {
    const out: Record<string, V> = {};
    // (A map is not looked for: every map of the program would be made to
    // be used as a `Map<any, any>`.)
    if (__isArray(entries)) {
      for (let i: i32 = 0; i < __arrayLengthAny(entries); i++) {
        const e: any = __arrayAtAny(entries, i);
        const name: any = e[0];
        // (Most are texts as they are.)
        if (typeof name === "string") {
          out[name] = e[1] as V;
        } else {
          out[name] = e[1] as V;
        }
      }
      return out;
    }
    for (const e of entries) {
      const name: any = e[0];
      out[name] = e[1] as V;
    }
    return out;
  }

  /**
   * Defines property `key` of `o` as `desc` describes, outside the
   * properties its type declares: in the object's dynamic area (design
   * doc 11.17), read by name where a type without the property was given
   * to the object (`{} as T`).
   */
  export function defineProperty<O>(o: O, key: string | number | symbol, desc: PropertyDescriptor): O {
    const refused = __define(o, key, desc);
    if (refused !== undefined) throw new TypeError(refused);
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

  /** Returns `o`, noted as frozen: writes to it do not fail (see the
   * differences document). */
  export function freeze<O>(o: O): O {
    return __fix(o, 3);
  }

  /** Returns `o`, noted as sealed. */
  export function seal<O>(o: O): O {
    return __fix(o, 2);
  }

  /** Returns `o`, noted as one that gets no more properties. */
  export function preventExtensions<O>(o: O): O {
    return __fix(o, 1);
  }

  /** Whether the properties of `o` are not to change. */
  export function isFrozen(o: unknown): boolean {
    return __isFixed(o, 3);
  }

  /** Whether `o` is to keep the properties it has. */
  export function isSealed(o: unknown): boolean {
    return __isFixed(o, 2);
  }

  /** Whether `o` can get properties. */
  export function isExtensible(o: unknown): boolean {
    return !__isFixed(o, 1);
  }

  /** Whether `o` is an object or a function (`o instanceof Object`). */
  export function __isObject(o: unknown): boolean {
    return (typeof o === "object" && o !== null) || typeof o === "function";
  }
}

/** What a property is, as the bits of `__attributes`. */
const __WRITABLE = 1;
const __ENUMERABLE = 2;
const __CONFIGURABLE = 4;

/**
 * What own property `name` of `o` is, as `Object.getOwnPropertyDescriptor`
 * says: the bits `__WRITABLE` (of one that is no accessor), `__ENUMERABLE`
 * and `__CONFIGURABLE`; -1 when it has none.
 */
function __attributes(o: unknown, name: string): number {
  if (o instanceof __Prototype) {
    return __named(__prototypeNames(o), name) ? __WRITABLE | __CONFIGURABLE : -1;
  }
  const are = __objectAttributes(o, name);
  if (are < 0 || __fixed === undefined || !__isFixed(o, 2)) return are;
  return are & (__isFixed(o, 3) ? __ENUMERABLE : __WRITABLE | __ENUMERABLE);
}

/** Whether the own property `key` of `o` is enumerable. */
function __isEnumerable(o: unknown, key: string | number | symbol): boolean {
  if (o === null || o === undefined) {
    throw new TypeError("Cannot convert undefined or null to object");
  }
  const are = __attributes(o, __propertyName(key));
  return are >= 0 && (are & __ENUMERABLE) !== 0;
}

/** Defines property `key` of `o` as `desc` says, or gives why it cannot. */
function __define(o: any, key: string | number | symbol, desc: PropertyDescriptor): string | undefined {
  const get = desc.get;
  const set = desc.set;
  const name = __propertyName(key);
  const is = Object.__isObject(o) ? __attributes(o, name) : -1;
  const gives = desc.value !== undefined || desc.writable !== undefined || __hasOwn(desc, "value");
  let accessor = get !== undefined || set !== undefined;
  if (accessor && (desc.value !== undefined || desc.writable !== undefined)) {
    throw new TypeError("Invalid property descriptor. Cannot both specify accessors and a value or writable attribute");
  }
  if (is < 0 && !Object.isExtensible(o) && Object.__isObject(o)) {
    return `Cannot define property ${name}, object is not extensible`;
  }
  // What is not said stays as it is, and is `false` for a new property.
  const was = is < 0 ? 0 : is;
  const attribute = (said: boolean | undefined, bit: number): number => said === undefined ? was & bit : said ? bit : 0;
  const enumerable = attribute(desc.enumerable, __ENUMERABLE);
  const configurable = attribute(desc.configurable, __CONFIGURABLE);
  const functions: any = is < 0 ? undefined : __objectAccessor(o, name);
  const wasAccessor = functions !== undefined;
  const keeps = !accessor && !gives;
  if (keeps) accessor = wasAccessor;
  const writable = accessor ? 0 : wasAccessor ? (desc.writable === true ? __WRITABLE : 0) : attribute(desc.writable, __WRITABLE);
  const hasValue = desc.value !== undefined || __hasOwn(desc, "value");
  const value: any = accessor || hasValue || is < 0 || wasAccessor ? desc.value : o[name];
  if (is >= 0 && (is & __CONFIGURABLE) === 0) {
    const same = configurable === 0 && enumerable === (is & __ENUMERABLE) && accessor === wasAccessor &&
      (accessor
        ? (get === undefined || get === functions[0]) && (set === undefined || set === functions[1])
        : (is & __WRITABLE) !== 0 || (writable === 0 && Object.is(value, o[name])));
    if (!same) return `Cannot redefine property: ${name}`;
  }
  const flags = (accessor ? 1 : 0) | enumerable | (accessor || writable !== 0 ? 0 : 4) | (configurable !== 0 ? 0 : 8);
  if (!__objectDefine(o, name, value, get, set, i32(flags)) && hasValue) {
    o[name] = value;
  }
  return undefined;
}

/** The objects given to `Object.preventExtensions` (1), `seal` (2) and
 * `freeze` (3). */
let __fixed: WeakMap<any, i32> | undefined = undefined;

function __fix<O>(o: O, level: i32): O {
  if (Object.__isObject(o)) {
    const all = (__fixed ??= new WeakMap<any, i32>());
    if (level > (all.get(o) ?? 0)) {
      all.set(o, level);
    }
  }
  return o;
}

function __isFixed(o: unknown, level: i32): boolean {
  if (!Object.__isObject(o)) {
    return true;
  }
  const has = __fixed?.get(o) ?? 0;
  return has >= level || (has > 0 && Object.keys(o as any).length === 0);
}

/** `Object.setPrototypeOf(this, C.prototype)` in the constructor of `C`:
 *  `same` when the object is one of `C` itself, which keeps what it has. */
function __keepsPrototype(same: boolean): void {
  if (!same) {
    throw new TypeError("the prototype of an object cannot change: use `new.target.prototype`");
  }
}

/** `rest` of `const { a, b, ...rest } = o`, with `taken` the names before. */
function __anyRest(o: any, taken: string[]): any {
  const rest: Record<string, any> = {};
  for (const key of Object.keys(o)) {
    if (!__named(taken, key)) {
      rest[key] = o[key];
    }
  }
  return rest;
}

// What dictionaries do, for another object used as one: `{ a: 1 }` as a
// `Record<string, any>` is the same object, and what is written to one is there
// in the other (called by the code of `d[k]`, see `ExprKind::DictGet`).

function __entryGet<V>(object: any, key: string): V | undefined {
  const value = object[key];
  const entry: V | undefined = value;
  // (An array made of the value, as from `JSON.parse`, is the entry then.)
  if (typeof value === "object" && (entry as any) !== value) {
    object[key] = entry;
  }
  return entry;
}

function __entrySet<V>(object: any, key: string, value: V): void {
  object[key] = value;
}

function __entryDelete(object: any, key: string): boolean {
  return delete object[key];
}

function __entryHas(object: any, key: string): boolean {
  return key in object;
}

function __entryKeys(object: any): string[] {
  const keys: string[] = [];
  for (const key in object) {
    keys.push(key);
  }
  return keys;
}

// `object` as a dictionary, for the host.
function __entriesCopied<V>(object: any): Record<string, V> | null | undefined {
  if (object === null || object === undefined) {
    return object;
  }
  const entries: Record<string, V> = {};
  for (const key in object) {
    entries[key] = object[key];
  }
  return entries;
}
