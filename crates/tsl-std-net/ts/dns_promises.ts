/**
 * Promise-based DNS lookup and record resolution (`tsl:dns/promises`),
 * compatible with Node.js `dns/promises`.
 *
 * @example
 * ```ts
 * import { lookup, resolve4 } from "tsl:dns/promises";
 *
 * const { address, family } = await lookup("localhost");
 * console.log(address, family);
 * ```
 *
 * @module
 */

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
} from "tsl:dns";

export { LookupAddress, LookupOptions, MxRecord, SrvRecord, SoaRecord, CaaRecord };

/**
 * Resolves a hostname into the first matching IPv4 or IPv6 address.
 *
 * @param hostname - Hostname to look up.
 * @param options - Optional IP family (`4` or `6`) or {@link LookupOptions}.
 * @returns A promise resolving to the matched {@link LookupAddress}.
 *
 * @example
 * ```ts
 * import { lookup } from "tsl:dns/promises";
 *
 * const res = await lookup("localhost", 4);
 * console.log(res.address);
 * ```
 */
export function lookup(
  hostname: string,
  options?: number | LookupOptions
): Promise<LookupAddress> {
  return _lookupOneAsync(hostname, options);
}

/**
 * Resolves a hostname into all matching IP addresses.
 *
 * @param hostname - Hostname to look up.
 * @param family - Optional IP family filter (`4`, `6`, or `0` for any).
 * @returns A promise resolving to an array of {@link LookupAddress} entries.
 */
export function lookupAll(
  hostname: string,
  family?: number
): Promise<LookupAddress[]> {
  return _lookupAllAsync(hostname, family);
}

/**
 * Resolves DNS records for `hostname` of the specified resource record type.
 *
 * @param hostname - Domain name to query.
 * @param rrtype - Resource record type (e.g. `"A"`, `"AAAA"`, `"MX"`, `"TXT"`; defaults to `"A"`).
 * @returns A promise resolving to the parsed record payload.
 */
export function resolve(hostname: string, rrtype?: string): Promise<any> {
  return _resolveAsync(hostname, rrtype);
}

/**
 * Resolves IPv4 (`A`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of IPv4 address strings.
 */
export function resolve4(hostname: string): Promise<string[]> {
  return _resolve4Async(hostname);
}

/**
 * Resolves IPv6 (`AAAA`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of IPv6 address strings.
 */
export function resolve6(hostname: string): Promise<string[]> {
  return _resolve6Async(hostname);
}

/**
 * Resolves mail exchange (`MX`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of {@link MxRecord} objects.
 */
export function resolveMx(hostname: string): Promise<MxRecord[]> {
  return _resolveMxAsync(hostname);
}

/**
 * Resolves text (`TXT`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of TXT record chunk arrays.
 */
export function resolveTxt(hostname: string): Promise<string[][]> {
  return _resolveTxtAsync(hostname);
}

/**
 * Resolves service (`SRV`) records for `hostname`.
 *
 * @param hostname - Service domain name to query.
 * @returns A promise resolving to an array of {@link SrvRecord} objects.
 */
export function resolveSrv(hostname: string): Promise<SrvRecord[]> {
  return _resolveSrvAsync(hostname);
}

/**
 * Resolves canonical name (`CNAME`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of CNAME target hostnames.
 */
export function resolveCname(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "CNAME");
}

/**
 * Resolves name server (`NS`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of nameserver hostnames.
 */
export function resolveNs(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "NS");
}

/**
 * Resolves pointer (`PTR`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of pointer targets.
 */
export function resolvePtr(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "PTR");
}

/**
 * Resolves the Start of Authority (`SOA`) record for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to the zone's {@link SoaRecord}.
 */
export function resolveSoa(hostname: string): Promise<SoaRecord> {
  return _resolveSoaAsync(hostname);
}

/**
 * Resolves Certification Authority Authorization (`CAA`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of {@link CaaRecord} objects.
 */
export function resolveCaa(hostname: string): Promise<CaaRecord[]> {
  return _resolveCaaAsync(hostname);
}

/**
 * Performs a reverse DNS query mapping an IPv4 or IPv6 address to hostnames.
 *
 * @param ip - IP address to resolve in reverse.
 * @returns A promise resolving to an array of associated hostnames.
 */
export function reverse(ip: string): Promise<string[]> {
  return _reverseAsync(ip);
}

/** Default export providing the singleton `DnsPromises` namespace object. */
export default promises;
