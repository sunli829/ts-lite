/**
 * Built-in {@link JSON} utility for parsing and serializing JSON text.
 *
 * `JSON.parse<T>` parses directly into `T` (inferred from the expected context
 * type when omitted; the type must be known). `JSON.stringify`
 * supports custom `toJSON(key)` methods, replacer functions or property
 * allow-lists, and indentation formatting.
 *
 * @remarks
 * `JSON.stringify` detects circular object graphs and throws a
 * {@link TypeError}. Objects defining a `toJSON(key)` method (such as
 * {@link Date}) have that method invoked before serialization or replacer
 * evaluation.
 *
 * @example
 * ```ts
 * const data = JSON.parse<{ name: string; count: number }>('{"name":"demo","count":3}');
 * const text = JSON.stringify(data, null, 2);
 * console.log(text);
 * ```
 *
 * @module
 */

import {
  getField as __reflectGet,
  lengthOf as __reflectLength,
  callMethod1 as __reflectCall1,
  fieldNames as __reflectKeys,
  hasField as __reflectHas,
} from "reflect";
declare module "native:json" {
  /** Parses `text` into a value of the type described by `type` (from
   * `typeOf<T>()`): a `SyntaxError` for invalid JSON, a `TypeError` for a
   * value of another type or a type that cannot be parsed into. */
  export function parse<T>(text: string, type: i32): T;
}
declare module "native:reflect" {
  /** The index of the description of `T` in the program's type table. */
  export function typeOf<T>(): i32;
}
import { stringify as __jsonStringify, parse as __jsonParse } from "native:json";
import { typeOf as __typeOf } from "native:reflect";

/** The length of an array seen as `unknown`. */
function __jsonLength(a: unknown): number {
  const n = __reflectLength(a);
  return typeof n === "number" ? n : 0;
}

/** Whether `val` is an object (not an array) with a `toJSON` method. */
function __jsonHasToJson(val: unknown): boolean {
  if (val === null || typeof val !== "object" || Array.isArray(val)) {
    return false;
  }
  return __reflectHas(val, "toJSON");
}

/** `val.toJSON(key)` when `val` has such a method, else `val`. */
function __jsonCallToJson(key: string, val: unknown): unknown {
  if (__jsonHasToJson(val)) {
    return __reflectCall1(val, "toJSON", key);
  }
  return val;
}

function __jsonCheckCycle(cur: unknown, stack: unknown[]): void {
  for (const s of stack) {
    if (s === cur) {
      throw new TypeError("Converting circular structure to JSON");
    }
  }
}

/**
 * Whether some value in the tree has a `toJSON` method (then the slow
 * writer runs; otherwise the native serializer does everything).
 */
function __jsonNeedsWriter(val: unknown, stack: unknown[]): boolean {
  if (val === null || typeof val !== "object") {
    return false;
  }
  if (__jsonHasToJson(val)) {
    return true;
  }
  __jsonCheckCycle(val, stack);
  stack.push(val);
  let found = false;
  if (Array.isArray(val)) {
    const n = __jsonLength(val);
    for (let i = 0; i < n && !found; i++) {
      found = __jsonNeedsWriter(__reflectGet(val, i), stack);
    }
  } else {
    for (const k of __reflectKeys(val)) {
      if (__jsonNeedsWriter(__reflectGet(val, k), stack)) {
        found = true;
        break;
      }
    }
  }
  stack.pop();
  return found;
}

/**
 * Serializes `val` (the property `key` of its holder) as JSON text, applying
 * `toJSON(key)` methods and the replacer (ECMAScript `SerializeJSONProperty`);
 * `undefined` when the value is not serializable (functions, `undefined`).
 */
function __jsonWrite(
  key: string,
  val: unknown,
  replacer: ((key: string, value: unknown) => unknown) | null,
  allow: string[] | null,
  gap: string,
  indent: string,
  stack: unknown[],
): string | undefined {
  let cur = __jsonCallToJson(key, val);
  if (replacer !== null) {
    cur = replacer(key, cur);
  }
  if (cur === null) {
    return "null";
  }
  if (typeof cur === "boolean" || typeof cur === "number" || typeof cur === "string") {
    return __jsonStringify(cur, undefined, null);
  }
  if (typeof cur === "bigint") {
    throw new TypeError("Do not know how to serialize a BigInt");
  }
  if (typeof cur !== "object") {
    return undefined;
  }
  __jsonCheckCycle(cur, stack);
  stack.push(cur);
  const inner = indent + gap;
  const parts: string[] = [];
  let out: string;
  if (Array.isArray(cur)) {
    const n = __jsonLength(cur);
    for (let i = 0; i < n; i++) {
      const v = __jsonWrite("" + i, __reflectGet(cur, i), replacer, allow, gap, inner, stack);
      parts.push(v === undefined ? "null" : v);
    }
    if (parts.length === 0) {
      out = "[]";
    } else if (gap === "") {
      out = "[" + parts.join(",") + "]";
    } else {
      out = "[\n" + inner + parts.join(",\n" + inner) + "\n" + indent + "]";
    }
  } else {
    const names = allow !== null ? allow : __reflectKeys(cur);
    for (const k of names) {
      if (allow !== null && !__reflectHas(cur, k)) {
        continue;
      }
      const v = __jsonWrite(k, __reflectGet(cur, k), replacer, allow, gap, inner, stack);
      if (v !== undefined) {
        parts.push(__jsonStringify(k, undefined, null) + (gap === "" ? ":" : ": ") + v);
      }
    }
    if (parts.length === 0) {
      out = "{}";
    } else if (gap === "") {
      out = "{" + parts.join(",") + "}";
    } else {
      out = "{\n" + inner + parts.join(",\n" + inner) + "\n" + indent + "}";
    }
  }
  stack.pop();
  return out;
}

/** The indentation unit of `JSON.stringify`'s `space` argument. */
function __jsonGap(space: number | string | undefined): string {
  if (typeof space === "number") {
    const n = Math.min(10, Math.floor(space));
    return n >= 1 ? " ".repeat(n) : "";
  }
  if (typeof space === "string") {
    return space.slice(0, 10);
  }
  return "";
}

/**
 * Built-in namespace providing methods for parsing JSON strings and serializing
 * values to JSON text.
 */
class JSON {
  /**
   * Parses a JSON string and constructs the value described by the text.
   *
   * @remarks
   * When a type argument `T` is supplied (or inferred from an assignment target
   * or return type), ts-lite parses directly into `T` and validates the JSON
   * structure against it.
   *
   * Without a type argument or a context to infer it from, `T` is `any` (as
   * TypeScript's result): the value read at run time. A `reviver` argument
   * is not supported.
   *
   * @template T - Target type to parse into (explicit, or inferred from context; `any` otherwise).
   * @param text - Valid JSON string to parse.
   * @returns The parsed value typed as `T`.
   * @throws {SyntaxError} If `text` is not valid JSON or does not match the expected structure.
   *
   * @example
   * Parsing JSON into a strongly typed object:
   * ```ts
   * interface Config {
   *   host: string;
   *   port: number;
   * }
   * const cfg = JSON.parse<Config>('{"host":"localhost","port":8080}');
   * console.log(cfg.host, cfg.port);
   * ```
   *
   */
  static parse<T = any>(text: string): T {
    return __jsonParse<T>(text, __typeOf<T>());
  }
  /**
   * Converts a value to a JSON string, optionally replacing values or filtering
   * object properties and inserting whitespace for readability.
   *
   * Objects implementing a `toJSON(key)` method (such as {@link Date}) are
   * transformed via `toJSON(key)` before serialization.
   *
   * @remarks
   * - **Function replacer**: Called top-down starting with `("", value)`. For
   *   each object property, returning `undefined` omits the property from the
   *   output.
   * - **Array replacer**: Acts as an allow-list of property names to include
   *   when serializing objects (arrays are unaffected).
   * - **Indentation (`space`)**: A positive number indents each nesting level by
   *   that many spaces; a non-empty string indents using that string (for
   *   example `"\t"`). Passing `0`, `""`, or omitting `space` produces compact
   *   single-line JSON.
   * - **Circular references**: Encountering an object that is already an
   *   ancestor in the current traversal stack throws a {@link TypeError}.
   *
   * @template T - Type of the value being serialized.
   * @param value - The value to convert to a JSON string.
   * @param replacer - Optional function `(key, value) => unknown` that transforms results, or an array of property names to include.
   * @param space - Optional number of spaces (or indentation string) used for pretty-printing.
   * @returns JSON-formatted string representation of `value`.
   * @throws {TypeError} If a circular object reference is encountered.
   *
   * @example
   * Pretty-printing with indentation and filtering keys with an allow-list:
   * ```ts
   * const user = { id: 1, name: "Ada", password: "secret" };
   * console.log(JSON.stringify(user, ["id", "name"], 2));
   * ```
   *
   * @example
   * Transforming values with a replacer function:
   * ```ts
   * const payload = { amount: 10, internal: true };
   * const text = JSON.stringify(
   *   payload,
   *   (key: string, val: unknown): unknown => {
   *     if (key === "internal") return undefined;
   *     if (typeof val === "number") return val * 100;
   *     return val;
   *   },
   *   "\t",
   * );
   * console.log(text);
   * ```
   */
  // Generic so that an object literal argument keeps its own type.
  static stringify<T>(
    value: T,
    replacer?: ((key: string, value: unknown) => unknown) | string[] | null,
    space?: number | string,
  ): string {
    const allow = Array.isArray(replacer) ? replacer : null;
    let text: string | undefined;
    if (typeof replacer === "function") {
      text = __jsonWrite("", value, replacer, null, __jsonGap(space), "", []);
    } else if (__jsonNeedsWriter(value, [])) {
      text = __jsonWrite("", value, null, allow, __jsonGap(space), "", []);
    } else {
      text = __jsonStringify(value, space, allow);
    }
    // (Nothing to write, `undefined` or a function: `undefined`, as in
    // JavaScript, though typed `string` as in TypeScript.)
    if (text === undefined || text === "undefined") {
      let missing!: string;
      return missing;
    }
    return text;
  }
}
