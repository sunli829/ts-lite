/**
 * Built-in {@link JSON} utility for parsing and serializing JSON text.
 *
 * `JSON.parse<T>` parses directly into `T` (inferred from the expected context
 * type when omitted, or `any` otherwise), and also supports an optional
 * `reviver` callback to transform parsed values bottom-up. `JSON.stringify`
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

function __jsonRevive(key: string, val: any, reviver: (k: string, v: any) => any): any {
  if (val !== null && typeof val === "object") {
    const raw: any = val;
    if (Array.isArray(val)) {
      const out: any[] = [];
      const n: i32 = raw.length as i32;
      for (let i: i32 = 0; i < n; i++) {
        out.push(__jsonRevive("" + i, raw[i], reviver));
      }
      return reviver(key, out);
    }
    const out: any = __jsonParse<any>("{}");
    for (const k of Object.keys(raw)) {
      const next = __jsonRevive(k, raw[k], reviver);
      if (next !== undefined) {
        out[k] = next;
      }
    }
    return reviver(key, out);
  }
  return reviver(key, val);
}

function __jsonCallToJson(key: string, val: any): any {
  if (val !== null && typeof val === "object" && !Array.isArray(val) && "toJSON" in val) {
    const prop = val.toJSON;
    if (prop === undefined || typeof prop === "function") {
      return val.toJSON(key);
    }
  }
  return val;
}

/**
 * Copy-on-write walk that invokes `toJSON(key)` methods anywhere in the tree.
 * Returns the original `val` untouched when no `toJSON` is encountered so that
 * tuples, classes, and RegExp preserve their native serialization.
 */
function __jsonResolveToJson(key: string, val: any, stack: any[]): any {
  const cur: any = __jsonCallToJson(key, val);
  if (cur === null || typeof cur !== "object") {
    return cur;
  }
  for (const s of stack) {
    if (s === cur) {
      throw new TypeError("Converting circular structure to JSON");
    }
  }
  stack.push(cur);
  const raw: any = cur;
  if (Array.isArray(cur)) {
    const n: i32 = raw.length as i32;
    let changed = false;
    const out: any[] = [];
    for (let i: i32 = 0; i < n; i++) {
      const orig = raw[i];
      const next = __jsonResolveToJson("" + i, orig, stack);
      if (next !== orig) {
        changed = true;
      }
      out.push(next);
    }
    stack.pop();
    if (changed) {
      return out;
    }
    return raw;
  }
  const keys = Object.keys(raw);
  let changed = false;
  const vals: any[] = [];
  for (const k of keys) {
    const orig = raw[k];
    const next = __jsonResolveToJson(k, orig, stack);
    if (next !== orig) {
      changed = true;
    }
    vals.push(next);
  }
  stack.pop();
  if (!changed) {
    return raw;
  }
  const out: any = __jsonParse<any>("{}");
  for (let i: i32 = 0; i < keys.length; i++) {
    out[keys[i]] = vals[i];
  }
  return out;
}

/**
 * Top-down walk applying `toJSON(key)` and a replacer callback `(key, value) => any`.
 */
function __jsonApplyReplacer(
  key: string,
  val: any,
  replacer: (k: string, v: any) => any,
  stack: any[],
): any {
  const cur: any = replacer(key, __jsonCallToJson(key, val));
  if (cur === null || typeof cur !== "object") {
    return cur;
  }
  for (const s of stack) {
    if (s === cur) {
      throw new TypeError("Converting circular structure to JSON");
    }
  }
  stack.push(cur);
  const raw: any = cur;
  if (Array.isArray(cur)) {
    const n: i32 = raw.length as i32;
    const out: any[] = [];
    for (let i: i32 = 0; i < n; i++) {
      out.push(__jsonApplyReplacer("" + i, raw[i], replacer, stack));
    }
    stack.pop();
    return out;
  }
  const out: any = __jsonParse<any>("{}");
  for (const k of Object.keys(raw)) {
    const next = __jsonApplyReplacer(k, raw[k], replacer, stack);
    if (next !== undefined) {
      out[k] = next;
    }
  }
  stack.pop();
  return out;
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
   * An optional second argument `reviver?: (key: string, value: any) => any` is
   * also supported by the compiler: the parsed tree is walked bottom-up
   * (innermost properties first, ending with key `""` for the root value). If
   * the reviver returns `undefined` for an object property, that property is
   * omitted from the resulting object.
   *
   * @template T - Target type to parse into (defaults to `any`, or inferred from context).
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
   * @example
   * Using a `reviver` callback to transform values and omit properties:
   * ```ts
   * const raw = '{"createdAt":"2026-12-10T00:00:00.000Z","secret":"hide","count":2}';
   * const revived = JSON.parse(raw, (key: string, value: any): any => {
   *   if (key === "secret") return undefined;
   *   if (key === "createdAt" && typeof value === "string") return new Date(value);
   *   return value;
   * });
   * console.log(revived.count); // 2
   * ```
   */
  static parse<T = any>(text: string): T {
    return __jsonParse<T>(text);
  }
  static __parseRevived(text: string, reviver: (key: string, value: any) => any): any {
    const raw: any = __jsonParse<any>(text);
    return __jsonRevive("", raw, reviver);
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
   * @param replacer - Optional function `(key, value) => any` that transforms results, or an array of property names to include.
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
   *   (key: string, val: any): any => {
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
    replacer?: ((key: string, value: any) => any) | string[] | null,
    space?: number | string,
  ): string {
    if (typeof replacer === "function") {
      const prepared: any = __jsonApplyReplacer("", value, replacer, []);
      return __jsonStringify(prepared, space, null);
    }
    const prepared: any = __jsonResolveToJson("", value, []);
    if (Array.isArray(replacer)) {
      return __jsonStringify(prepared, space, replacer);
    }
    return __jsonStringify(prepared, space, null);
  }
}
