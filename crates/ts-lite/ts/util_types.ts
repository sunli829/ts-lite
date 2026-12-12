import { types } from "node:util";

export function isArray(v: any): boolean {
  return types.isArray(v);
}
export function isDate(v: any): boolean {
  return types.isDate(v);
}
export function isRegExp(v: any): boolean {
  return types.isRegExp(v);
}
export function isMap(v: any): boolean {
  return types.isMap(v);
}
export function isSet(v: any): boolean {
  return types.isSet(v);
}
export function isPromise(v: any): boolean {
  return types.isPromise(v);
}
export function isNativeError(v: any): boolean {
  return types.isNativeError(v);
}
export function isBuffer(v: any): boolean {
  return types.isBuffer(v);
}

export default types;
