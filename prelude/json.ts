// `JSON`: `parse<T>` parses straight into `T` (inferred from the expected
// type when not written; `any` without one, as in TypeScript).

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

class JSON {
  static parse<T = any>(text: string): T {
    return __jsonParse<T>(text);
  }
  static __parseRevived(text: string, reviver: (key: string, value: any) => any): any {
    const raw: any = __jsonParse<any>(text);
    return __jsonRevive("", raw, reviver);
  }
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
