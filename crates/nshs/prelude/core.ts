/**
 * Core runtime helpers and tagged template literal support
 * ({@link TemplateStringsArray}).
 *
 * @remarks
 * Tagged template literals pass a {@link TemplateStringsArray} as the first
 * argument to the tag function, followed by each interpolated expression value.
 * Indexing `strings[i]` returns the cooked string segment (escape sequences
 * interpreted), while `strings.raw[i]` preserves escape sequences verbatim.
 *
 * @example
 * ```ts
 * function rawTag(strings: TemplateStringsArray, value: number): string {
 *   return strings.raw[0] + value + strings.raw[1];
 * }
 * console.log(rawTag`a\n${1}b`); // "a\\n1b"
 * ```
 *
 * @module
 */

declare module "native:operator" {
  /**
   * Operator overloading (prelude only): `@operator("+")` on an instance
   * method makes `a + b` call it for instances of its class (see the
   * checker's `operator` module for the operators and their methods).
   */
  export function operator(op: string): void;
}
declare module "native:array" {
  /** The `cooked` strings of a tagged template, with their `raw` ones. */
  export function templateStrings(cooked: string[], raw: string[]): TemplateStringsArray;
}
import { templateStrings as __templateStrings } from "native:array";
import { boundTo as __boundTo } from "native:object";
import { operator as __operator } from "native:operator";

/** `Number(x)` of a value whose kind is known only at run time. */
function __toNumber(x: unknown): number {
  if (typeof x === "number") {
    return x;
  }
  if (typeof x === "string") {
    return Number(x);
  }
  if (typeof x === "boolean") {
    return x ? 1 : 0;
  }
  if (x === null) {
    return 0;
  }
  if (typeof x === "object") {
    const primitive = __primitive(x, "number");
    if (primitive !== x) {
      return __toNumber(primitive);
    }
    const own = __ownValue(x);
    return typeof own === "object" ? Number(`${x}`) : __toNumber(own);
  }
  if (typeof x === "bigint" || typeof x === "symbol") {
    throw new TypeError(`cannot convert a ${typeof x} to a number`);
  }
  return NaN;
}

/** `Number(x)`, which a `bigint` can be given. */
function __numberOf(x: unknown): number {
  return typeof x === "bigint" ? Number(String(x)) : __toNumber(x);
}

/** An `any` given for a `string` of a function of the standard library: its
 * text, as JavaScript converts it. */
function __textArgument(x: any): string {
  return `${x}`;
}

/** An `any` given for a `number | undefined` of such a function. */
function __numberOrMissing(x: any): number | undefined {
  return x === undefined ? undefined : __numberOf(x);
}

/** Whether an `any` given for an array or an iterable has elements (`text`:
 * those of a string too). */
function __iterates(x: any, text: boolean): boolean {
  if (typeof x === "string") return text;
  return __isArray(x) || (typeof x === "object" && x !== null && Symbol.iterator in x);
}

/** An `any` given for an array or an iterable: its elements, each converted
 * (the same array when they all are what they were). */
function __argumentItems<T>(x: any, each: (x: any) => T): T[] {
  const out: T[] = [];
  let same: boolean = __isArray(x);
  for (const item of __anyElems(x)) {
    const converted = each(item);
    if (!Object.is(converted, item)) same = false;
    out.push(converted);
  }
  return same ? (x as T[]) : out;
}

/** An `any` given for a tuple of `least` to `most` elements: these. */
function __argumentTuple(x: any, least: number, most: number): any[] {
  if (!__iterates(x, false)) throw new TypeError("the value is not iterable");
  const items = __anyElems(x);
  if (items.length < least || items.length > most) {
    throw new TypeError(`${items.length} elements given for a tuple of ${most}`);
  }
  return items;
}

/** An `any` given for a dictionary: the object with its values converted. */
function __argumentRecord<T>(x: any, each: (x: any) => T): Record<string, T> {
  const out: Record<string, T> = {};
  let same = true;
  for (const key of Object.keys(x)) {
    const value: any = x[key];
    const converted = each(value);
    if (!Object.is(converted, value)) same = false;
    out[key] = converted;
  }
  return same ? (x as Record<string, T>) : out;
}

/** An `any` given for what a match is replaced by. */
function __replacementText(x: any): string {
  if (typeof x === "function") throw new TypeError("a replacement function needs a type: `f as (match: string) => string`");
  return `${x}`;
}

/** `groups` of a match, used as strings: all took part in it. */
function __allMatched(groups: (string | undefined)[]): (string | undefined)[] {
  for (let i: i32 = 0; i < groups.length; i++) {
    if (groups[i] === undefined) {
      throw new TypeError(`element ${i} of the match is undefined: its group matched nothing`);
    }
  }
  return groups;
}

/** The elements of an `any[]` spread for the numbers such a function takes. */
function __numberArguments(xs: any[]): number[] {
  const out: number[] = [];
  for (const x of xs) out.push(__numberOf(x));
  return out;
}

/** The elements of an `any[]` spread for the strings such a function takes. */
function __textArguments(xs: any[]): string[] {
  const out: string[] = [];
  for (const x of xs) out.push(`${x}`);
  return out;
}

/** The index that `key`, of any type or a name, is in an array. */
function __elementIndex(key: unknown): number {
  const i = __toNumber(key);
  if (typeof key === "number" || String(i) === key) return i;
  throw new TypeError(`"${String(key)}" is no index of an array`);
}

/** The array the rest parameter of a function gets of `xs`, spread as the
 * arguments. */
function __spreadCopy<T>(xs: T[]): T[] {
  return xs.slice();
}

/**
 * The elements that a tuple `xs` whose elements from `required` on are
 * optional has, made of parameters: without the `undefined` ones at the end.
 */
function __withoutMissing<T>(xs: T[], required: number): T[] {
  while (xs.length > required && xs[xs.length - 1] === undefined) xs.pop();
  return xs;
}

/** What `valueOf` of object `x` gives, `x` when it has none. */
function __ownValue(x: unknown): unknown {
  const of: any = x;
  return typeof of.valueOf === "function" ? of.valueOf() : x;
}

/** What `x` is in `x + y`: an object's own value, but a date as it is (for
 * its text). */
function __added(x: unknown): unknown {
  if (typeof x !== "object" || x === null) {
    return x;
  }
  const primitive = __primitive(x, "default");
  if (primitive !== x) {
    return primitive;
  }
  const of: any = x;
  return typeof of.toISOString === "function" ? x : __ownValue(x);
}

/** `a + b` of values whose kinds are known only at run time (`any`):
 * strings (and objects, as their strings) concatenated, otherwise numbers
 * added. */
function __anyAdd(a: unknown, b: unknown): unknown {
  if (typeof a === "number" && typeof b === "number") {
    return a + b;
  }
  if (typeof a === "string" && typeof b === "string") {
    return a + b;
  }
  return __anyAddOther(a, b);
}

/** The rest of {@link __anyAdd}. (Apart, as a function of fewer variables is
 * quicker to call.) */
function __anyAddOther(a: unknown, b: unknown): unknown {
  a = __added(a);
  b = __added(b);
  const text = (x: unknown): boolean => typeof x === "string" || (typeof x === "object" && x !== null);
  if (text(a) || text(b)) {
    return `${a}${b}`;
  }
  if (typeof a === "bigint" && typeof b === "bigint") {
    const of: any = a;
    return of.add(b);
  }
  return __toNumber(a) + __toNumber(b);
}

/** `a == b` of values that may be of different kinds: converted as JavaScript
 * does before they are compared. */
function __looseEquals(a: unknown, b: unknown): boolean {
  if (a === b) {
    return true;
  }
  if (a === null || a === undefined || b === null || b === undefined) {
    return (a === null || a === undefined) && (b === null || b === undefined);
  }
  const primitive = (x: unknown): boolean => typeof x !== "object" && typeof x !== "function";
  if (!primitive(a)) {
    return primitive(b) && __looseEquals(__defaultValue(a), b);
  }
  if (!primitive(b)) {
    return __looseEquals(a, __defaultValue(b));
  }
  if (typeof a === typeof b || typeof a === "symbol" || typeof b === "symbol") {
    return false;
  }
  if (typeof a === "bigint") {
    return __bigintEquals(String(a), b);
  }
  if (typeof b === "bigint") {
    return __bigintEquals(String(b), a);
  }
  return __toNumber(a) === __toNumber(b);
}

/** Whether the `bigint` written `digits` equals `x`, a primitive value of
 * another kind. */
function __bigintEquals(digits: string, x: unknown): boolean {
  const n = __toNumber(x);
  if (typeof x === "string") {
    return x.trim() === digits || (n === Number(digits) && Math.abs(n) <= Number.MAX_SAFE_INTEGER);
  }
  // (Up to there `toFixed` has every digit.)
  return Math.abs(n) < 1e21 ? Number.isInteger(n) && n.toFixed(0) === digits : n === Number(digits);
}

/** What object `x` is compared as: its own value or its text. */
function __defaultValue(x: unknown): unknown {
  const value = __added(x);
  return typeof value === "object" || typeof value === "function" ? String(value) : value;
}

/** Element `i` of the rest arguments of a call, for a parameter a function
 * called with them has. */
function __restItem<T>(rest: readonly T[], i: number): T | undefined {
  return i < rest.length ? rest[i] : undefined;
}

/** The rest arguments after the first `n`. */
function __restFrom<T>(rest: readonly T[], n: number): T[] {
  return rest.slice(n);
}

/** The rest arguments `first`, then `rest`. */
function __restWith<T>(first: readonly T[], rest: readonly T[]): T[] {
  return [...first, ...rest];
}

/** The rest arguments `given`, those from `least` on being optional ones:
 * the last, where they are `undefined`, were left out. */
function __restGiven<T>(given: T[], least: number): T[] {
  while (given.length > least && given[given.length - 1] === undefined) given.pop();
  return given;
}

/** Writes through an interface to a property with only a getter. */
function __noSetter(name: string): void {
  throw new TypeError(`Cannot set property ${name} which has only a getter`);
}

/** A method an interface calls that is not the one it declares. */
function __signatureMismatch(message: string): void {
  throw new TypeError(message);
}

/** The body of the functions that have none, which nothing calls. */
function __noBody(): void {
  throw new TypeError("internal error: a function without a body was called");
}

/** The methods of arrays and of strings, for `typeof x.m`. */
const __ARRAY_METHODS =
  " at concat copyWithin entries every fill filter find findIndex findLast findLastIndex flat flatMap forEach includes indexOf join keys lastIndexOf map pop push reduce reduceRight reverse shift slice some sort splice toLocaleString toReversed toSorted toSpliced toString unshift values with @@iterator ";
const __STRING_METHODS =
  " at charAt charCodeAt codePointAt concat endsWith includes indexOf isWellFormed lastIndexOf localeCompare match matchAll normalize padEnd padStart repeat replace replaceAll search slice split startsWith substr substring toLocaleLowerCase toLocaleUpperCase toLowerCase toString toUpperCase toWellFormed trim trimEnd trimStart valueOf @@iterator ";
const __NUMBER_METHODS = " toExponential toFixed toLocaleString toPrecision toString valueOf ";

/** What the prototype `o` of a class has as its property `name`, once there is
 * such an object (`prelude/object.ts`). */
let __ofPrototype: ((o: any, name: string) => any) | null = null;

/** `typeof o.name` (`optional`: `typeof o?.name`): a method reads
 * `undefined` from an `any` value, and is a function all the same. */
function __typeofMember(o: any, name: string, optional: boolean): string {
  if (optional && (o === null || o === undefined)) return "undefined";
  const v: any = o[name];
  if (v !== undefined) return typeof v;
  if (__ofPrototype !== null) {
    const of: any = __ofPrototype(o, name);
    if (of !== undefined) return typeof of;
  }
  let methods = "";
  switch (typeof o) {
    case "string":
      methods = __STRING_METHODS;
      break;
    case "number":
      methods = __NUMBER_METHODS;
      break;
    case "object":
    case "function":
      if (Array.isArray(o)) methods = __ARRAY_METHODS;
      else if (name in o) {
        // (A property or a getter that gives `undefined`, or a method.)
        const read = __named(Object.keys(o), name) || `get#${name}` in o;
        return read ? "undefined" : "function";
      }
      break;
  }
  return methods.includes(` ${name} `) ? "function" : "undefined";
}

/** The values `for...of` visits in an `any` value (design doc 11.17), each
 * when the loop gets there: the characters of a string, the elements an array
 * has then, what an iterable object gives (generic, `T` being `any`: only the
 * programs that use it have it). */
function __anyValues<T>(x: any): Generator<T> {
  return __isArray(x) ? __anyElements<T>(x) : __otherValues<T>(x);
}

/** {@link __anyValues} of an array. (Not a step by hand, as those of a `Map`:
 * writing `value` of a `Generator<any>` has to look at what it is, which a
 * `yield` has not.) */
function* __anyElements<T>(x: any): Generator<T> {
  for (let i: i32 = 0; i < __arrayLengthAny(x); i++) yield __arrayAtAny(x, i);
}

/** {@link __anyValues} of a value that is not an array. */
function* __otherValues<T>(x: any): Generator<T> {
  if (typeof x === "string") {
    for (const c of x) yield c as any;
  } else if (typeof x === "object" && x !== null && Symbol.iterator in x) {
    for (const v of x as Iterable<any>) yield v;
  } else {
    throw new TypeError("the value is not iterable");
  }
}

/** All the values of an `any` value: the characters of a string, the elements
 * of an array (or of an array-like object, for `Array.from`), what an iterable
 * object gives. */
function __anyElems(x: any): any[] {
  const out: any[] = [];
  if (typeof x === "string") {
    for (const c of x) {
      out.push(c);
    }
    return out;
  }
  if (!__isArray(x)) {
    if (typeof x !== "object" || x === null) {
      throw new TypeError("the value is not iterable");
    }
    if (Symbol.iterator in x) {
      for (const v of x as Iterable<any>) out.push(v);
      return out;
    }
    if (typeof x.length !== "number") {
      throw new TypeError("the value is not iterable");
    }
  }
  if (__arrayAppendAny(out, x)) {
    return out;
  }
  const n: number = x.length;
  for (let i = 0; i < n; i++) {
    out.push(x[i]);
  }
  return out;
}

/** The elements `for await...of` visits in an `any` value (generic, `T` being
 * `any`: only the programs that use it have it, and with it promises). */
async function* __anyAsyncElems<T>(x: any): AsyncGenerator<T> {
  if (typeof x === "object" && x !== null && Symbol.asyncIterator in x) {
    for await (const v of x as AsyncIterable<T>) yield v;
  } else {
    for (const v of x) yield await v;
  }
}

/** `String(v)` of a value of no class with a `toString()`: an object may have
 * one all the same, a function that is a property of it. */
function __anyText(v: unknown): string {
  if (typeof v === "string") return v;
  if (typeof v === "number") return String(v);
  if (typeof v === "boolean") return v ? "true" : "false";
  if (v === null || v === undefined) return v === null ? "null" : "undefined";
  if (Array.isArray(v)) {
    // (An array in itself is empty there.)
    for (const array of __joining) {
      if (array === v) return "";
    }
    __joining.push(v);
    try {
      return v.join();
    } finally {
      __joining.pop();
    }
  }
  const primitive = __primitive(v, "string");
  if (primitive !== v) return String(primitive);
  const o: any = v;
  const own: any = Object.hasOwn(o, "toString") ? o.toString : undefined;
  if (typeof own === "function") return String(own());
  // (A class: as a function, whose source is not kept either.)
  return typeof o === "function" ? `function ${o.name}() { [native code] }` : __objectTag(o);
}

/** The arrays whose elements are made text. */
const __joining: unknown[] = [];

/** What `[Symbol.toPrimitive]` of object `o` gives, `o` when it has none. */
function __primitive(o: any, hint: string): unknown {
  const convert: any = Symbol.toPrimitive in o ? o[Symbol.toPrimitive] : undefined;
  return typeof convert === "function" ? convert.call(o, hint) : o;
}

/** The order of values whose kinds are known only at run time (`any`):
 * strings by their code units, otherwise as numbers; `NaN` when they are
 * not ordered (so that every comparison is `false`). */
function __anyCompare(a: unknown, b: unknown): number {
  if (typeof a === "string" && typeof b === "string") {
    return a < b ? -1 : a > b ? 1 : 0;
  }
  const x = __numberOf(a);
  const y = __numberOf(b);
  return x < y ? -1 : x > y ? 1 : x === y ? 0 : NaN;
}


/** What the call being made is given as `this` (`f.call(x)`), for functions with a `this` parameter. */
let __receiver: any = undefined;

/** `f`, the function an object has of its own for a method, as one like the method `like` gives. */
function __ownMethod<F>(f: unknown, like: () => F): F {
  // @nshs-allow NSHS-P2005
  return f as F;
}

/** Leaves `x` as `this` for the function called next. */
function __giveReceiver(x: any): void {
  __receiver = x;
}

/** The `this` a method of the object `self` was called with: another object, or `self`. */
function __receiverOr<T>(self: T): T {
  const x = __receiver;
  if (x === undefined) return self;
  __receiver = undefined;
  // @nshs-allow NSHS-P2005
  return x as T;
}

/**
 * The object whose method `name` runs for `of.name.call(self)`: `of` when the function is its own (it
 * takes `self`), or `self` when both are of one class.
 */
function __lender(of: any, self: any, name: string): any {
  if (self === undefined || self === null || Object.hasOwn(of, name)) return of;
  if (of.constructor === self.constructor) return self;
  throw new TypeError(`cannot call the method "${name}" of a class on an object that is not of the class`);
}

/** `read`, what the property or element `name` of `of` reads as: a method of its class as a function of its own. */
function __methodOr(read: any, of: any, name: any): any {
  if (read === undefined && __ofPrototype !== null && typeof name === "string") read = __ofPrototype(of, name);
  if (read !== undefined || typeof name !== "string" || __typeofMember(of, name, true) !== "function") return read;
  return (...args: any[]): any => of[name](...args);
}

/**
 * What a call of `f` on `self` calls when it is not `f` itself: for the method of a class, that of `self`,
 * an object of the class too.
 */
function __rebound(f: any, self: any): any {
  const of: any = __boundTo(f);
  if (of === undefined || of === self || self === undefined || self === null) return undefined;
  if (of.constructor === self.constructor) return __methodOr(undefined, self, f.name);
  throw new TypeError(`cannot call the method "${f.name}" of a class on an object that is not of the class`);
}

/** Whether `f`, no plain function, can be called and has no property `name`. */
function __callableWithout(f: any, name: string): boolean {
  return typeof f === "function" && f[name] === undefined;
}

/** What a function returned as a `boolean`: whether `x` is true, as what calls it asks. */
function __asCondition(x: any): boolean {
  const kept = x === undefined || x === null || typeof x === "boolean";
  return kept ? ((x as any) as boolean) : !!x;
}

/** The `this` a function was called with. */
function __takeReceiver(): any {
  const x = __receiver;
  __receiver = undefined;
  return x;
}
