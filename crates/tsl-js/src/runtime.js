// The runtime of the JavaScript ts-lite emits: what the language has that
// JavaScript does not.

// ----- mapped expressions: `{ [P in keyof o as N]: e }` -----

/** The keys a mapped expression over `o` goes through. */
const keysOf = (o) => (Array.isArray(o) ? o.map((_, i) => i) : Object.keys(o));

/** `f` of each key of `o` under that key (or `name` of it; `undefined`
 * leaves it out). An array gives an array. */
export function mapped(o, f, name) {
  if (Array.isArray(o) && name === undefined) return o.map((_, i) => f(i));
  const out = {};
  for (const k of keysOf(o)) {
    const as = name === undefined ? k : name(k);
    if (as !== undefined) out[as] = f(k);
  }
  return out;
}

/** {@link mapped} of an `e` that awaits. */
export async function mappedAsync(o, f, name) {
  const array = Array.isArray(o) && name === undefined;
  const out = array ? [] : {};
  for (const k of keysOf(o)) {
    const as = name === undefined ? k : name(k);
    if (as !== undefined) out[as] = await f(k);
  }
  return out;
}

export const without = (k, names) => (k === undefined || names.includes(k) ? undefined : k);
export const only = (k, names) => (names.includes(k) ? k : undefined);
export const capital = (k) => k && k.charAt(0).toUpperCase() + k.slice(1);
export const uncapital = (k) => k && k.charAt(0).toLowerCase() + k.slice(1);

// ----- promises -----

/** `new Promise<T>()`: settled by its `fulfill` or `fail`. */
export function promise() {
  let fulfill, fail;
  const p = new Promise((a, b) => {
    fulfill = a;
    fail = b;
  });
  Object.defineProperties(p, { fulfill: { value: fulfill }, fail: { value: fail } });
  return p;
}

// ----- the module `reflect` -----

export const getField = (o, k) => o?.[k];
export const lengthOf = (o) => o?.length;
export const fieldNames = (o) => (o === null || typeof o !== "object" ? [] : Object.keys(o));
export const hasField = (o, k) => o !== null && o !== undefined && k in Object(o);
export const callMethod0 = (o, k) => o[k]();
export const callMethod1 = (o, k, ...a) => o[k](...a);
export {
  callMethod1 as callMethod2,
  callMethod1 as callMethod3,
  callMethod1 as callMethod4,
};
export const call0 = (f) => f();
export const call1 = (f, ...a) => f(...a);
export { call1 as call2, call1 as call3, call1 as call4, call1 as call5, call1 as call6 };

export function deepEqual(a, b, strict) {
  if (Object.is(a, b) || (!strict && a == b)) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  if (strict && Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  if (a instanceof Date && b instanceof Date) return a.getTime() === b.getTime();
  if (a instanceof RegExp && b instanceof RegExp) return String(a) === String(b);
  if (a instanceof Error && b instanceof Error && (a.message !== b.message || a.name !== b.name)) return false;
  if (a instanceof Map && b instanceof Map) {
    if (a.size !== b.size) return false;
    for (const [k, v] of a) if (!b.has(k) || !deepEqual(v, b.get(k), strict)) return false;
    return true;
  }
  if (a instanceof Set && b instanceof Set) {
    if (a.size !== b.size) return false;
    for (const v of a) if (!b.has(v) && ![...b].some((w) => deepEqual(v, w, strict))) return false;
    return true;
  }
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length &&
    keys.every((k) => Object.hasOwn(b, k) && deepEqual(a[k], b[k], strict))
  );
}

/** A value as `console.log` shows it, shortly. */
export function inspect(v, depth = 0) {
  if (typeof v === "string") return depth === 0 ? v : `'${v.replaceAll("'", "\\'")}'`;
  if (typeof v === "bigint") return `${v}n`;
  if (typeof v === "function") return v.name ? `[Function: ${v.name}]` : "[Function (anonymous)]";
  if (v === null || typeof v !== "object") return Object.is(v, -0) ? "-0" : String(v);
  if (v instanceof Error) return v.stack ?? String(v);
  if (depth > 2) return Array.isArray(v) ? "[Array]" : "[Object]";
  const list = (open, items, close) => (items.length === 0 ? open + close : `${open} ${items.join(", ")} ${close}`);
  if (Array.isArray(v)) return list("[", v.map((x) => inspect(x, depth + 1)), "]");
  const name = v.constructor?.name;
  const items = Object.keys(v).map((k) => `${/^[\w$]+$/.test(k) ? k : `'${k}'`}: ${inspect(v[k], depth + 1)}`);
  return (name && name !== "Object" ? `${name} ` : "") + list("{", items, "}");
}
