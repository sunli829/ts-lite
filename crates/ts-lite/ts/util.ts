/**
 * Node.js-compatible general-purpose utility functions and classes.
 *
 * Includes printf-style string formatting ({@link format}), object inspection ({@link inspect}),
 * deep strict equality ({@link isDeepStrictEqual}), CLI argument parsing ({@link parseArgs}),
 * UTF-8/text encoding ({@link TextEncoder}, {@link TextDecoder}), callback/promise adapters
 * ({@link promisify}, {@link callbackify}), VT escape stripping ({@link stripVTControlCharacters}),
 * and runtime type checks ({@link types}).
 *
 * @example
 * ```ts
 * import { format, inspect, parseArgs } from "util";
 *
 * const msg = format("Hello %s, count=%d", "world", 3);
 * const { values } = parseArgs({
 *   args: ["--verbose"],
 *   options: { verbose: { type: "boolean", short: "v" } },
 * });
 * ```
 *
 * @module
 */
import * as _core from "native:core";
import { Buffer } from "buffer";

/**
 * Strips ANSI/VT escape sequences (such as SGR color codes and cursor-control
 * sequences) and terminal control characters from `str`.
 *
 * Useful for computing display lengths, normalizing CLI output in tests, or
 * writing plain-text logs from styled terminal strings.
 *
 * @param str - Input string potentially containing terminal escape sequences.
 * @returns The string with VT control sequences removed.
 *
 * @example
 * ```ts
 * import { stripVTControlCharacters } from "util";
 *
 * const colored = "\x1b[31mError:\x1b[0m file not found";
 * stripVTControlCharacters(colored); // "Error: file not found"
 * ```
 */
export function stripVTControlCharacters(str: string): string {
  return _core.stripVt(str);
}

/**
 * Returns a human-readable string representation of `value` intended for
 * debugging and logging.
 *
 * Formatting behavior by type:
 * - `null` / `undefined` / `number` / `boolean`: literal text (`"null"`, `"42"`, etc.).
 * - `string`: wrapped in single quotes with backslashes and `'` escaped.
 * - `function`: `"[Function]"`.
 * - {@link Buffer}: `"<Buffer xx yy ...>"` showing at most 50 hex bytes, appending `... N more bytes` when truncated.
 * - `Date`: ISO-8601 timestamp via `toISOString()`.
 * - `RegExp`: literal pattern string via `toString()`.
 * - `Array`: recursively formatted as `"[ elem1, elem2 ]"`.
 * - Plain objects: `JSON.stringify(value)`, falling back to `String(value)` for circular references.
 *
 * @param value - Any value to inspect.
 * @returns Formatted string representation of `value`.
 *
 * @example
 * ```ts
 * import { Buffer } from "buffer";
 * import { inspect } from "util";
 *
 * inspect("hi");                    // "'hi'"
 * inspect([1, "a", true]);          // "[ 1, 'a', true ]"
 * inspect(Buffer.from([0xde, 0xad])); // "<Buffer de ad>"
 * ```
 */
export function inspect(value: any): string {
  if (value === null) return "null";
  if (value === undefined) return "undefined";
  if (typeof value === "string") {
    return `'${value.replace(/\\/g, "\\\\").replace(/'/g, "\\'")}'`;
  }
  const t = typeof value;
  if (t === "number" || t === "boolean") {
    return String(value);
  }
  if (t === "function") {
    return "[Function]";
  }
  if (value instanceof Buffer) {
    const hex = value.toString("hex");
    const pairs: string[] = [];
    for (let i = 0; i < hex.length && pairs.length < 50; i += 2) {
      pairs.push(hex.slice(i, i + 2));
    }
    const suffix = value.length > 50 ? ` ... ${value.length - 50} more bytes` : "";
    return pairs.length === 0 ? "<Buffer >" : `<Buffer ${pairs.join(" ")}${suffix}>`;
  }
  if (value instanceof Date) {
    return value.toISOString();
  }
  if (value instanceof RegExp) {
    return value.toString();
  }
  const isArr = Array.isArray(value);
  if (isArr) {
    const n: number = value.length;
    const parts: string[] = [];
    for (let i = 0; i < n; i++) {
      parts.push(inspect(value[i]));
    }
    return `[ ${parts.join(", ")} ]`;
  }
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

/**
 * Returns a formatted string using `fmt` as a printf-style template.
 *
 * Supported format specifiers:
 * - `%s` — String conversion (`String(arg)`).
 * - `%d`, `%f` — Number conversion (`Number(arg)`).
 * - `%i` — Integer conversion (`Math.trunc(Number(arg))`).
 * - `%j` — JSON serialization (`JSON.stringify(arg)`, or `"[Circular]"` if serialization throws).
 * - `%o`, `%O` — Detailed object formatting via {@link inspect}.
 * - `%%` — Literal `"%"` (consumes no argument).
 *
 * If a specifier has no remaining argument, it is left verbatim. Any extra
 * arguments beyond the specifiers are appended separated by spaces (using
 * {@link inspect} for non-strings). If `fmt` is not a string, all arguments
 * are formatted with {@link inspect} and joined by spaces.
 *
 * @param fmt - Format template string, or an arbitrary value if not a string.
 * @param args - Substitution values for format specifiers and trailing arguments.
 * @returns The formatted string.
 *
 * @example
 * ```ts
 * import { format } from "util";
 *
 * format("Hello %s, count=%d (100%%)", "world", 3); // "Hello world, count=3 (100%)"
 * format("payload=%j", { ok: true }, "extra");      // 'payload={"ok":true} extra'
 * ```
 */
export function format(fmt: any, ...args: any[]): string {
  if (typeof fmt !== "string") {
    const parts: string[] = [inspect(fmt)];
    for (let i = 0; i < args.length; i++) {
      parts.push(inspect(args[i]));
    }
    return parts.join(" ");
  }
  let out = "";
  let argIdx = 0;
  let i = 0;
  while (i < fmt.length) {
    if (fmt[i] === "%" && i + 1 < fmt.length) {
      const spec = fmt[i + 1];
      if (spec === "%") {
        out += "%";
        i += 2;
        continue;
      }
      if (argIdx < args.length) {
        if (spec === "s") {
          out += String(args[argIdx++]);
          i += 2;
          continue;
        }
        if (spec === "d") {
          out += String(Number(args[argIdx++]));
          i += 2;
          continue;
        }
        if (spec === "i") {
          out += String(Math.trunc(Number(args[argIdx++])));
          i += 2;
          continue;
        }
        if (spec === "f") {
          out += String(Number(args[argIdx++]));
          i += 2;
          continue;
        }
        if (spec === "j") {
          try {
            out += JSON.stringify(args[argIdx++]);
          } catch {
            out += "[Circular]";
          }
          i += 2;
          continue;
        }
        if (spec === "o" || spec === "O") {
          out += inspect(args[argIdx++]);
          i += 2;
          continue;
        }
      }
    }
    out += fmt[i];
    i++;
  }
  while (argIdx < args.length) {
    const v = args[argIdx++];
    out += " " + (typeof v === "string" ? v : inspect(v));
  }
  return out;
}

/**
 * @internal Compares two values using ECMAScript SameValue semantics (`NaN === NaN`, `+0 !== -0`).
 */
export function _sameValue(a: any, b: any): boolean {
  if (typeof a === "number" && typeof b === "number") {
    const na: number = a;
    const nb: number = b;
    if (Number.isNaN(na) && Number.isNaN(nb)) return true;
    if (na === 0 && nb === 0) return 1 / na === 1 / nb;
    return na === nb;
  }
  if (typeof a === "bigint" && typeof b === "bigint") {
    const ba: bigint = a;
    const bb: bigint = b;
    return ba === bb;
  }
  return a === b;
}

function deepEqualInner(a: any, b: any, strict: boolean, depth: number): boolean {
  if (strict ? _sameValue(a, b) : a == b) {
    return true;
  }
  if (depth > 64) return false;
  if (
    a === null ||
    b === null ||
    a === undefined ||
    b === undefined ||
    typeof a !== "object" ||
    typeof b !== "object"
  ) {
    return false;
  }
  if (a instanceof Buffer || b instanceof Buffer) {
    if (!(a instanceof Buffer && b instanceof Buffer)) return false;
    return a.equals(b);
  }
  if (a instanceof Date || b instanceof Date) {
    if (!(a instanceof Date && b instanceof Date)) return false;
    return Object.is(a.getTime(), b.getTime());
  }
  if (a instanceof RegExp || b instanceof RegExp) {
    if (!(a instanceof RegExp && b instanceof RegExp)) return false;
    return a.source === b.source && a.flags === b.flags;
  }
  const isArrA = Array.isArray(a);
  const isArrB = Array.isArray(b);
  if (isArrA || isArrB) {
    if (!(isArrA && isArrB)) return false;
    const na: number = a.length;
    const nb: number = b.length;
    if (na !== nb) return false;
    for (let i = 0; i < na; i++) {
      if (!deepEqualInner(a[i], b[i], strict, depth + 1)) return false;
    }
    return true;
  }
  if (a instanceof Map || b instanceof Map) {
    if (!(a instanceof Map && b instanceof Map)) return false;
    const ma: any = a;
    const mb: any = b;
    if (ma.size !== mb.size) return false;
    let ok = true;
    ma.forEach((v: any, k: any) => {
      if (!ok) return;
      if (!mb.has(k) || !deepEqualInner(v, mb.get(k), strict, depth + 1)) {
        ok = false;
      }
    });
    return ok;
  }
  if (a instanceof Set || b instanceof Set) {
    if (!(a instanceof Set && b instanceof Set)) return false;
    const sa: any = a;
    const sb: any = b;
    if (sa.size !== sb.size) return false;
    let ok = true;
    sa.forEach((v: any) => {
      if (!ok) return;
      if (!sb.has(v)) {
        ok = false;
      }
    });
    return ok;
  }
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  if (ka.length !== kb.length) return false;
  for (let i = 0; i < ka.length; i++) {
    const key = ka[i];
    if (!Object.hasOwn(b, key)) return false;
    if (!deepEqualInner(a[key], b[key], strict, depth + 1)) return false;
  }
  return true;
}

/**
 * Returns `true` if `val1` and `val2` are deeply strictly equal.
 *
 * Comparison rules:
 * - Primitives use ECMAScript SameValue semantics (`NaN` equals `NaN`, `+0` does not equal `-0`, no type coercion).
 * - {@link Buffer}: byte-for-byte equality via `Buffer.prototype.equals`.
 * - `Date`: timestamp equality via `Object.is(a.getTime(), b.getTime())`.
 * - `RegExp`: identical `source` and `flags`.
 * - `Array`: identical length and deeply equal elements at every index.
 * - `Map`: identical size, matching keys, and deeply equal values.
 * - `Set`: identical size and matching members.
 * - Plain objects: identical own enumerable keys and deeply equal property values.
 *
 * Stops descending and returns `false` if nesting depth exceeds 64 levels.
 *
 * @param val1 - First value to compare.
 * @param val2 - Second value to compare.
 * @returns `true` if both values are deeply strictly equal; otherwise `false`.
 *
 * @example
 * ```ts
 * import { isDeepStrictEqual } from "util";
 *
 * isDeepStrictEqual({ a: [1, 2], b: NaN }, { a: [1, 2], b: NaN }); // true
 * isDeepStrictEqual({ a: 1 }, { a: "1" });                         // false
 * isDeepStrictEqual(+0, -0);                                       // false
 * ```
 */
export function isDeepStrictEqual(val1: any, val2: any): boolean {
  return deepEqualInner(val1, val2, true, 0);
}

/**
 * @internal Recursively checks deep loose equality between `val1` and `val2`.
 */
export function _isDeepEqual(val1: any, val2: any): boolean {
  return deepEqualInner(val1, val2, false, 0);
}

/**
 * WHATWG-compatible UTF-8 text encoder.
 *
 * Encodes JavaScript strings into UTF-8 byte arrays (`u8[]`).
 */
export class TextEncoder {
  /** Encoding name supported by this encoder (always `"utf-8"`). */
  readonly encoding: string = "utf-8";

  /**
   * Encodes `input` into a UTF-8 byte array (`u8[]`).
   *
   * Returns an empty byte array when `input` is omitted or `""`.
   *
   * @param input - String to encode. Defaults to `""`.
   * @returns The UTF-8 encoded bytes.
   *
   * @example
   * ```ts
   * import { TextEncoder } from "util";
   *
   * const encoder = new TextEncoder();
   * const bytes = encoder.encode("hi!"); // [104, 105, 33]
   * ```
   */
  encode(input?: string): u8[] {
    const s = input !== undefined ? input : "";
    return _core.strToBytes(s, "utf8");
  }
}

/** Options for configuring a {@link TextDecoder} instance. */
export interface TextDecoderOptions {
  /** When `true`, decoding invalid byte sequences throws a `TypeError` instead of inserting replacement characters. */
  fatal?: boolean;
  /** When `true`, preserves a leading UTF byte-order mark (BOM) instead of stripping it. */
  ignoreBOM?: boolean;
}

/**
 * WHATWG-compatible binary text decoder.
 *
 * Decodes `Buffer` or `u8[]` byte sequences into strings using the configured character encoding.
 */
export class TextDecoder {
  /** Canonical name of the character encoding (e.g. `"utf-8"`). */
  encoding: string;
  /** Whether invalid byte sequences cause `decode` to throw. */
  fatal: boolean;
  /** Whether a leading byte-order mark is retained in decoded output. */
  ignoreBOM: boolean;

  /**
   * Creates a new `TextDecoder` for the given encoding label and options.
   *
   * `label` is normalized to its canonical WHATWG encoding name (defaulting to
   * `"utf-8"`). Both `options.fatal` and `options.ignoreBOM` default to `false`.
   *
   * @param label - Character encoding label (e.g. `"utf-8"`, `"latin1"`, `"utf-16le"`). Defaults to `"utf-8"`.
   * @param options - Optional decoder flags (`fatal`, `ignoreBOM`).
   * @throws {RangeError} If `label` is not a supported WHATWG encoding label.
   *
   * @example
   * ```ts
   * import { TextDecoder } from "util";
   *
   * const strictUtf8 = new TextDecoder("utf-8", { fatal: true });
   * const keepBom = new TextDecoder("utf-8", { ignoreBOM: true });
   * ```
   */
  constructor(label?: string, options?: TextDecoderOptions) {
    this.encoding = _core.textDecoderCanonical(label !== undefined ? label : "utf-8");
    this.fatal = options !== undefined && options.fatal === true;
    this.ignoreBOM = options !== undefined && options.ignoreBOM === true;
  }

  /**
   * Decodes a {@link Buffer} or `u8[]` byte sequence into a string using this
   * decoder's configured {@link TextDecoder.encoding}, {@link TextDecoder.fatal},
   * and {@link TextDecoder.ignoreBOM} settings.
   *
   * Returns `""` if `input` is omitted.
   *
   * @param input - Bytes to decode. Returns `""` if omitted.
   * @returns The decoded string.
   * @throws {TypeError} When {@link TextDecoder.fatal} is `true` and `input` contains invalid byte sequences.
   *
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   * import { TextEncoder, TextDecoder } from "util";
   *
   * const bytes = new TextEncoder().encode("café");
   * const decoder = new TextDecoder("utf-8");
   * decoder.decode(bytes);              // "café"
   * decoder.decode(Buffer.from("ok"));  // "ok"
   * ```
   */
  decode(input?: Buffer | u8[]): string {
    if (input === undefined) return "";
    const bytes: u8[] = input instanceof Buffer ? input._bytes : input;
    return _core.textDecode(bytes, this.encoding, this.fatal, this.ignoreBOM);
  }
}

/** Definition of a single command-line option for {@link parseArgs}. */
export interface ParseArgsOptionConfig {
  /** Value type for the option (`"string"` or `"boolean"`). */
  type: string; // "string" | "boolean"
  /** Optional single-character short alias (e.g. `"v"` for `-v`). */
  short?: string;
  /** When `true`, allows the option to be specified multiple times and collects values in an array. */
  multiple?: boolean;
  /** Default value assigned when the option is not provided on the command line. */
  default?: string | boolean | string[] | boolean[];
}

/** Configuration object passed to {@link parseArgs}. */
export interface ParseArgsConfig {
  /** Argument vector to parse. Defaults to `[]`. */
  args?: string[];
  /** Map of long option names to their {@link ParseArgsOptionConfig} definitions. */
  options?: Record<string, ParseArgsOptionConfig>;
  /** When `true` (default), throws a `TypeError` on unknown options or unexpected positional arguments. */
  strict?: boolean;
  /** Whether positional arguments are permitted. Defaults to `!strict`. */
  allowPositionals?: boolean;
}

/** Parsed command-line options and positional arguments returned by {@link parseArgs}. */
export interface ParseArgsResult {
  /** Map of parsed option names to their resolved values. */
  values: Record<string, any>;
  /** Remaining positional arguments in order of appearance. */
  positionals: string[];
}

/**
 * Parses command-line arguments according to the supplied option schema.
 *
 * Supported syntax:
 * - Long flags: `--flag` (boolean), `--key=value`, or `--key value` (string).
 * - Short flags: `-f` (boolean), `-kvalue`, or `-k value` (string), mapped via `options[name].short`.
 * - Option terminator: `--` treats all subsequent tokens as positional arguments.
 * - Repeated options: when `multiple: true`, values are collected into an array (`string[]` or `boolean[]`).
 * - Defaults: `config.args` defaults to `[]`, `config.strict` defaults to `true`, and
 *   `config.allowPositionals` defaults to `!strict` (`false` in strict mode, `true` in non-strict mode).
 *
 * In non-strict mode (`strict: false`), unknown options are recorded on `values`
 * rather than throwing.
 *
 * @param config - Optional parsing configuration and option definitions.
 * @returns An object containing parsed `values` and `positionals`.
 * @throws {TypeError} When a string option's value is missing, or in strict mode
 *   when an unknown option or disallowed positional argument is encountered.
 *
 * @example
 * ```ts
 * import { parseArgs } from "util";
 *
 * const { values, positionals } = parseArgs({
 *   args: ["-v", "-o", "dist/out.js", "--define=DEV", "--define=DEBUG", "src/index.ts"],
 *   options: {
 *     verbose: { type: "boolean", short: "v", default: false },
 *     output: { type: "string", short: "o" },
 *     define: { type: "string", multiple: true },
 *   },
 *   allowPositionals: true,
 * });
 * // values === { verbose: true, output: "dist/out.js", define: ["DEV", "DEBUG"] }
 * // positionals === ["src/index.ts"]
 * ```
 */
export function parseArgs(config?: ParseArgsConfig): ParseArgsResult {
  const args: string[] = config !== undefined && config.args !== undefined ? config.args : [];
  const emptyOpts: Record<string, ParseArgsOptionConfig> = {};
  const opts: Record<string, ParseArgsOptionConfig> =
    config !== undefined && config.options !== undefined ? config.options : emptyOpts;
  const strict = config === undefined || config.strict !== false;
  const allowPos =
    config !== undefined && config.allowPositionals !== undefined
      ? config.allowPositionals
      : !strict;

  const shortToLong: Record<string, string> = {};
  const values: Record<string, any> = {};
  const optKeys = Object.keys(opts);
  for (let i = 0; i < optKeys.length; i++) {
    const name = optKeys[i];
    const spec = opts[name];
    if (spec !== undefined) {
      if (spec.short !== undefined) {
        shortToLong[spec.short] = name;
      }
      if (spec.default !== undefined) {
        values[name] = spec.default;
      }
    }
  }

  const positionals: string[] = [];
  let stopFlags = false;
  let i = 0;
  while (i < args.length) {
    const tok = args[i];
    if (stopFlags) {
      positionals.push(tok);
      i++;
      continue;
    }
    if (tok === "--") {
      stopFlags = true;
      i++;
      continue;
    }
    if (tok.startsWith("--")) {
      const rest = tok.slice(2);
      const eq = rest.indexOf("=");
      const name = eq !== -1 ? rest.slice(0, eq) : rest;
      const inlineVal = eq !== -1 ? rest.slice(eq + 1) : null;
      const spec = opts[name];
      if (spec === undefined) {
        if (strict) throw new TypeError(`Unknown option '--${name}'`);
        values[name] = inlineVal !== null ? inlineVal : true;
        i++;
        continue;
      }
      if (spec.type === "boolean") {
        if (spec.multiple === true) {
          const cur: any = values[name];
          const arr: boolean[] = [];
          if (Array.isArray(cur)) {
            for (let k = 0; k < cur.length; k++) arr.push(Boolean(cur[k]));
          }
          arr.push(true);
          values[name] = arr;
        } else {
          values[name] = true;
        }
        i++;
      } else {
        let v: string;
        if (inlineVal !== null) {
          v = inlineVal;
          i++;
        } else if (i + 1 < args.length) {
          v = args[i + 1];
          i += 2;
        } else {
          throw new TypeError(`Option '--${name}' argument missing`);
        }
        if (spec.multiple === true) {
          const cur: any = values[name];
          const arr: string[] = [];
          if (Array.isArray(cur)) {
            for (let k = 0; k < cur.length; k++) arr.push(String(cur[k]));
          }
          arr.push(v);
          values[name] = arr;
        } else {
          values[name] = v;
        }
      }
      continue;
    }
    if (tok.startsWith("-") && tok.length > 1) {
      const shortKey = tok.slice(1, 2);
      const longName = shortToLong[shortKey];
      if (longName === undefined) {
        if (strict) throw new TypeError(`Unknown option '-${shortKey}'`);
        values[shortKey] = true;
        i++;
        continue;
      }
      const spec = opts[longName]!;
      if (spec.type === "boolean") {
        values[longName] = true;
        i++;
      } else {
        let v: string;
        if (tok.length > 2) {
          v = tok.slice(2);
          i++;
        } else if (i + 1 < args.length) {
          v = args[i + 1];
          i += 2;
        } else {
          throw new TypeError(`Option '-${shortKey}' argument missing`);
        }
        if (spec.multiple === true) {
          const cur: any = values[longName];
          const arr: string[] = [];
          if (Array.isArray(cur)) {
            for (let k = 0; k < cur.length; k++) arr.push(String(cur[k]));
          }
          arr.push(v);
          values[longName] = arr;
        } else {
          values[longName] = v;
        }
      }
      continue;
    }
    if (!allowPos && strict) {
      throw new TypeError(`Unexpected argument '${tok}'`);
    }
    positionals.push(tok);
    i++;
  }

  return { values, positionals };
}

/**
 * Wraps a single-argument Node.js error-first callback function `(arg, cb)` so
 * that it returns a `Promise<R>`.
 *
 * The returned promise rejects with `err` if the callback receives a non-`null`
 * error, and resolves with `res` when `err === null`.
 *
 * @template A - Argument type accepted by `fn`.
 * @template R - Resolved result type passed to the callback.
 * @param fn - Function taking `(arg, callback)` where `callback` receives `(err, result)`.
 * @returns A function taking `arg` and returning a `Promise<R>`.
 *
 * @example
 * ```ts
 * import { promisify } from "util";
 *
 * function doubleAsync(n: number, cb: (err: Error | null, res: number) => void): void {
 *   cb(null, n * 2);
 * }
 *
 * const doublePromise = promisify(doubleAsync);
 * const result = await doublePromise(21); // 42
 * ```
 */
export function promisify<A, R>(
  fn: (arg: A, cb: (err: Error | null, res: R) => void) => void
): (arg: A) => Promise<R> {
  return (arg: A): Promise<R> => {
    return new Promise<R>((resolve, reject) => {
      fn(arg, (err: Error | null, res: R) => {
        if (err !== null) {
          reject(err);
        } else {
          resolve(res);
        }
      });
    });
  };
}

/**
 * Wraps a single-argument `Promise`-returning function so that it invokes a
 * Node.js error-first callback `(err, res)`.
 *
 * When the returned promise fulfills with `res`, invokes `cb(null, res)`.
 * When it rejects with `err`, invokes `cb(err, undefined)`.
 *
 * @template A - Argument type accepted by `fn`.
 * @template R - Resolved result type of the promise returned by `fn`.
 * @param fn - Async function returning a `Promise<R>`.
 * @returns A function taking `(arg, callback)` where `callback` receives `(err, result)`.
 *
 * @example
 * ```ts
 * import { callbackify } from "util";
 *
 * async function fetchGreeting(name: string): Promise<string> {
 *   return `Hello, ${name}!`;
 * }
 *
 * const greetCb = callbackify(fetchGreeting);
 * greetCb("Ada", (err, greeting) => {
 *   if (err === null) console.log(greeting); // "Hello, Ada!"
 * });
 * ```
 */
export function callbackify<A, R>(
  fn: (arg: A) => Promise<R>
): (arg: A, cb: (err: Error | null, res: R | undefined) => void) => void {
  return (arg: A, cb: (err: Error | null, res: R | undefined) => void): void => {
    fn(arg)
      .then((res: R) => {
        cb(null, res);
      })
      .catch((err: Error) => {
        cb(err, undefined);
      });
  };
}

/**
 * Collection of runtime type-checking predicates exposed as {@link types} and
 * via the `util/types` module.
 *
 * @example
 * ```ts
 * import { Buffer } from "buffer";
 * import { types } from "util";
 *
 * types.isDate(new Date());          // true
 * types.isBuffer(Buffer.from("hi")); // true
 * types.isNativeError(new TypeError("bad")); // true
 * ```
 */
export class UtilTypes {
  /**
   * Returns `true` if `v` is an `Array`.
   *
   * @param v - Value to test.
   * @returns `true` when `v` is an array; otherwise `false`.
   */
  isArray(v: any): boolean {
    return Array.isArray(v);
  }
  /**
   * Returns `true` if `v` is a `Date` instance (including invalid `Date` objects such as `new Date(NaN)`).
   *
   * @param v - Value to test.
   * @returns `true` when `v` is a `Date`; otherwise `false`.
   */
  isDate(v: any): boolean {
    return v instanceof Date;
  }
  /**
   * Returns `true` if `v` is a `RegExp` instance.
   *
   * @param v - Value to test.
   * @returns `true` when `v` is a `RegExp`; otherwise `false`.
   */
  isRegExp(v: any): boolean {
    return v instanceof RegExp;
  }
  /**
   * Returns `true` if `v` is a `Map` instance.
   *
   * @param v - Value to test.
   * @returns `true` when `v` is a `Map`; otherwise `false`.
   */
  isMap(v: any): boolean {
    return v instanceof Map;
  }
  /**
   * Returns `true` if `v` is a `Set` instance.
   *
   * @param v - Value to test.
   * @returns `true` when `v` is a `Set`; otherwise `false`.
   */
  isSet(v: any): boolean {
    return v instanceof Set;
  }
  /**
   * Returns `true` if `v` is a `Promise` instance (returns `false` for plain thenable objects).
   *
   * @param v - Value to test.
   * @returns `true` when `v` is a `Promise`; otherwise `false`.
   */
  isPromise(v: any): boolean {
    return v instanceof Promise;
  }
  /**
   * Returns `true` if `v` is an `Error` instance (including built-in subclasses like `TypeError` and `RangeError`).
   *
   * @param v - Value to test.
   * @returns `true` when `v` is an `Error`; otherwise `false`.
   */
  isNativeError(v: any): boolean {
    return v instanceof Error;
  }
  /**
   * Returns `true` if `v` is a {@link Buffer} instance.
   *
   * @param v - Value to test.
   * @returns `true` when `v` is a `Buffer`; otherwise `false`.
   */
  isBuffer(v: any): boolean {
    return v instanceof Buffer;
  }
}

/** Singleton {@link UtilTypes} instance providing runtime type-checking predicates. */
export const types: UtilTypes = new UtilTypes();

class UtilModule {
  TextEncoder = TextEncoder;
  TextDecoder = TextDecoder;
  types: UtilTypes = types;

  format(fmt: any, ...args: any[]): string {
    return format(fmt, ...args);
  }
  inspect(value: any): string {
    return inspect(value);
  }
  isDeepStrictEqual(a: any, b: any): boolean {
    return isDeepStrictEqual(a, b);
  }
  parseArgs(config?: ParseArgsConfig): ParseArgsResult {
    return parseArgs(config);
  }
  promisify<A, R>(
    fn: (arg: A, cb: (err: Error | null, res: R) => void) => void
  ): (arg: A) => Promise<R> {
    return promisify<A, R>(fn);
  }
  callbackify<A, R>(
    fn: (arg: A) => Promise<R>
  ): (arg: A, cb: (err: Error | null, res: R | undefined) => void) => void {
    return callbackify<A, R>(fn);
  }
  stripVTControlCharacters(str: string): string {
    return stripVTControlCharacters(str);
  }
}

/** Default export exposing all `util` utilities, classes, and {@link types}. */
export default new UtilModule();
