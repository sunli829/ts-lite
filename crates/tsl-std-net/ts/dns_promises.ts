import {
  LookupAddress,
  LookupOptions,
  MxRecord,
  SrvRecord,
  SoaRecord,
  CaaRecord,
  promises,
  _lookupOneAsync,
  _lookupAllAsync,
  _resolveAsync,
  _resolve4Async,
  _resolve6Async,
  _resolveMxAsync,
  _resolveTxtAsync,
  _resolveSrvAsync,
  _resolveStringListAsync,
  _resolveSoaAsync,
  _resolveCaaAsync,
  _reverseAsync,
} from "node:dns";

export { LookupAddress, LookupOptions, MxRecord, SrvRecord, SoaRecord, CaaRecord };

export function lookup(
  hostname: string,
  options?: number | LookupOptions
): Promise<LookupAddress> {
  return _lookupOneAsync(hostname, options);
}

export function lookupAll(
  hostname: string,
  family?: number
): Promise<LookupAddress[]> {
  return _lookupAllAsync(hostname, family);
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

export function resolveMx(hostname: string): Promise<MxRecord[]> {
  return _resolveMxAsync(hostname);
}

export function resolveTxt(hostname: string): Promise<string[][]> {
  return _resolveTxtAsync(hostname);
}

export function resolveSrv(hostname: string): Promise<SrvRecord[]> {
  return _resolveSrvAsync(hostname);
}

export function resolveCname(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "CNAME");
}

export function resolveNs(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "NS");
}

export function resolvePtr(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "PTR");
}

export function resolveSoa(hostname: string): Promise<SoaRecord> {
  return _resolveSoaAsync(hostname);
}

export function resolveCaa(hostname: string): Promise<CaaRecord[]> {
  return _resolveCaaAsync(hostname);
}

export function reverse(ip: string): Promise<string[]> {
  return _reverseAsync(ip);
}

export default promises;
