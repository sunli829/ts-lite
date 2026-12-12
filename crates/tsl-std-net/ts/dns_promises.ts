import {
  LookupAddress,
  LookupOptions,
  promises,
  _lookupAsync,
  _resolveAsync,
  _resolve4Async,
  _resolve6Async,
  _reverseAsync,
} from "node:dns";

export { LookupAddress, LookupOptions };

export function lookup(
  hostname: string,
  options?: number | LookupOptions
): Promise<any> {
  return _lookupAsync(hostname, options);
}

export function resolve(hostname: string, rrtype?: string): Promise<any> {
  return _resolveAsync(hostname, rrtype);
}

export function resolve4(hostname: string): Promise<string[]> {
  return _resolve4Async(hostname);
}

export function resolve6(hostname: string): Promise<string[]> {
  return _resolve6Async(hostname);
}

export function resolveMx(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "MX");
}

export function resolveTxt(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "TXT");
}

export function resolveSrv(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "SRV");
}

export function resolveCname(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "CNAME");
}

export function resolveNs(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "NS");
}

export function resolvePtr(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "PTR");
}

export function resolveSoa(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "SOA");
}

export function resolveCaa(hostname: string): Promise<any> {
  return _resolveAsync(hostname, "CAA");
}

export function reverse(ip: string): Promise<string[]> {
  return _reverseAsync(ip);
}

export default promises;
