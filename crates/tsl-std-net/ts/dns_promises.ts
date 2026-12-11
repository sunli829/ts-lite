import {
  LookupAddress,
  LookupOptions,
  promises,
  _lookupAsync,
  _resolve4Async,
  _resolve6Async,
} from "node:dns";

export { LookupAddress, LookupOptions };

export function lookup(
  hostname: string,
  options?: number | LookupOptions
): Promise<any> {
  return _lookupAsync(hostname, options);
}

export function resolve(hostname: string): Promise<string[]> {
  return _resolve4Async(hostname);
}

export function resolve4(hostname: string): Promise<string[]> {
  return _resolve4Async(hostname);
}

export function resolve6(hostname: string): Promise<string[]> {
  return _resolve6Async(hostname);
}

export default promises;
