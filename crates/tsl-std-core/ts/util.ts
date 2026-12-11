import * as _core from "host:tsl_std_core";
import { Buffer } from "node:buffer";

export function stripVTControlCharacters(str: string): string {
  return _core.stripVt(str);
}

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

export function _sameValue(a: any, b: any): boolean {
  if (typeof a === "number" && typeof b === "number") {
    const na: number = a;
    const nb: number = b;
    if (Number.isNaN(na) && Number.isNaN(nb)) return true;
    if (na === 0 && nb === 0) return 1 / na === 1 / nb;
    return na === nb;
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

export function isDeepStrictEqual(val1: any, val2: any): boolean {
  return deepEqualInner(val1, val2, true, 0);
}

export function _isDeepEqual(val1: any, val2: any): boolean {
  return deepEqualInner(val1, val2, false, 0);
}

export class TextEncoder {
  readonly encoding: string = "utf-8";

  encode(input?: string): u8[] {
    const s = input !== undefined ? input : "";
    return _core.strToBytes(s, "utf8");
  }
}

export class TextDecoder {
  readonly encoding: string;
  readonly fatal: boolean;
  readonly ignoreBOM: boolean;

  constructor(
    label?: string,
    options?: { fatal?: boolean; ignoreBOM?: boolean }
  ) {
    const enc = label !== undefined ? label.toLowerCase() : "utf-8";
    if (
      enc !== "utf-8" &&
      enc !== "utf8" &&
      enc !== "ascii" &&
      enc !== "latin1" &&
      enc !== "utf-16le" &&
      enc !== "utf16le"
    ) {
      throw new RangeError(`The "${label}" encoding is not supported`);
    }
    this.encoding = enc === "utf8" ? "utf-8" : enc;
    this.fatal = options !== undefined && options.fatal === true;
    this.ignoreBOM = options !== undefined && options.ignoreBOM === true;
  }

  decode(input?: Buffer | u8[]): string {
    if (input === undefined) return "";
    const bytes: u8[] = input instanceof Buffer ? input._bytes : input;
    let s = _core.bytesToStr(bytes, this.encoding);
    if (!this.ignoreBOM && s.length > 0 && s.charCodeAt(0) === 0xfeff) {
      s = s.slice(1);
    }
    return s;
  }
}

export const types = {
  isArray(v: any): boolean {
    return Array.isArray(v);
  },
  isDate(v: any): boolean {
    return v instanceof Date;
  },
  isRegExp(v: any): boolean {
    return v instanceof RegExp;
  },
  isMap(v: any): boolean {
    return v instanceof Map;
  },
  isSet(v: any): boolean {
    return v instanceof Set;
  },
  isPromise(v: any): boolean {
    return v instanceof Promise;
  },
  isNativeError(v: any): boolean {
    return v instanceof Error;
  },
  isBuffer(v: any): boolean {
    return v instanceof Buffer;
  },
};

export default {
  format,
  inspect,
  isDeepStrictEqual,
  TextEncoder,
  TextDecoder,
  types,
  stripVTControlCharacters,
};
