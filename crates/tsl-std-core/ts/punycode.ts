import * as _core from "host:tsl_std_core";

export function toASCII(domain: string): string {
  return _core.domainToAscii(domain);
}

export function toUnicode(domain: string): string {
  return _core.domainToUnicode(domain);
}

export function encode(input: string): string {
  const ascii = _core.domainToAscii(input);
  return ascii.startsWith("xn--") ? ascii.slice(4) : ascii;
}

export function decode(input: string): string {
  return _core.domainToUnicode("xn--" + input);
}

export default {
  toASCII,
  toUnicode,
  encode,
  decode,
};
