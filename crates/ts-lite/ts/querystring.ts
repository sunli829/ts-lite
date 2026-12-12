import * as _core from "host:tsl_std_core";

function hexDigit(ch: number): number {
  if (ch >= 48 && ch <= 57) return ch - 48;
  if (ch >= 65 && ch <= 70) return ch - 55;
  if (ch >= 97 && ch <= 102) return ch - 87;
  return -1;
}

export function escape(str: string): string {
  const bytes = _core.strToBytes(str, "utf8");
  const hex = "0123456789ABCDEF";
  let out = "";
  for (let i: i32 = 0; i < bytes.length; i++) {
    const b = f64(bytes[i]);
    if (
      (b >= 0x41 && b <= 0x5a) ||
      (b >= 0x61 && b <= 0x7a) ||
      (b >= 0x30 && b <= 0x39) ||
      b === 0x21 ||
      b === 0x27 ||
      b === 0x28 ||
      b === 0x29 ||
      b === 0x2a ||
      b === 0x2d ||
      b === 0x2e ||
      b === 0x5f ||
      b === 0x7e
    ) {
      out += String.fromCharCode(b);
    } else {
      out += "%" + hex[i32(Math.trunc(b / 16))] + hex[i32(b % 16)];
    }
  }
  return out;
}

export function unescape(str: string): string {
  const bytes: u8[] = [];
  let i = 0;
  while (i < str.length) {
    const ch = str.charCodeAt(i);
    if (ch === 43) {
      bytes.push(u8(32));
      i++;
    } else if (ch === 37 && i + 2 < str.length) {
      const hi = hexDigit(str.charCodeAt(i + 1));
      const lo = hexDigit(str.charCodeAt(i + 2));
      if (hi >= 0 && lo >= 0) {
        bytes.push(u8(hi * 16 + lo));
        i += 3;
        continue;
      }
      bytes.push(u8(37));
      i++;
    } else {
      const sub = _core.strToBytes(str[i], "utf8");
      for (let j: i32 = 0; j < sub.length; j++) {
        bytes.push(sub[j]);
      }
      i++;
    }
  }
  return _core.bytesToStr(bytes, "utf8");
}

export function parse(
  str: string,
  sep?: string,
  eq?: string
): Record<string, string | string[]> {
  const separator = sep !== undefined && sep.length > 0 ? sep : "&";
  const equals = eq !== undefined && eq.length > 0 ? eq : "=";
  const out: Record<string, string | string[]> = {};
  if (str.length === 0) return out;
  const parts = str.split(separator);
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i];
    if (part.length === 0) continue;
    const idx = part.indexOf(equals);
    let k: string;
    let v: string;
    if (idx === -1) {
      k = unescape(part);
      v = "";
    } else {
      k = unescape(part.slice(0, idx));
      v = unescape(part.slice(idx + equals.length));
    }
    const existing = out[k];
    if (existing === undefined) {
      out[k] = v;
    } else if (Array.isArray(existing)) {
      existing.push(v);
    } else {
      out[k] = [existing, v];
    }
  }
  return out;
}

export function stringify(
  obj: Record<string, any>,
  sep?: string,
  eq?: string
): string {
  const separator = sep !== undefined ? sep : "&";
  const equals = eq !== undefined ? eq : "=";
  const ks = Object.keys(obj);
  const parts: string[] = [];
  for (let i = 0; i < ks.length; i++) {
    const k = ks[i];
    const ek = escape(k);
    const val: any = obj[k];
    const isArr = Array.isArray(val);
    if (isArr) {
      const n: number = val.length;
      for (let j = 0; j < n; j++) {
        const item: any = val[j];
        const s =
          typeof item === "string" ||
          typeof item === "number" ||
          typeof item === "boolean"
            ? String(item)
            : "";
        parts.push(`${ek}${equals}${escape(s)}`);
      }
    } else if (
      typeof val === "string" ||
      typeof val === "number" ||
      typeof val === "boolean"
    ) {
      parts.push(`${ek}${equals}${escape(String(val))}`);
    } else {
      parts.push(`${ek}${equals}`);
    }
  }
  return parts.join(separator);
}

export const encode = stringify;
export const decode = parse;

export default {
  parse,
  stringify,
  escape,
  unescape,
  encode,
  decode,
};
