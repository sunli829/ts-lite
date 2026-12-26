/**
 * Promise-based DNS lookup and record resolution (`dns/promises`),
 * compatible with Node.js `dns/promises`.
 *
 * @example
 * ```ts
 * import { lookup, resolve4 } from "dns/promises";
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
  ResolveRecords,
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
} from "dns";

export { LookupAddress, LookupOptions, MxRecord, SrvRecord, SoaRecord, CaaRecord, ResolveRecords };

/**
 * Resolves a hostname into the first matching IPv4 or IPv6 address using the OS resolver.
 *
 * Consults `/etc/hosts` and the system DNS configuration. Pass `4` or `6` (or
 * `{ family: 4 }` / `{ family: 6 }`) to restrict the IP family, or omit/`0` to accept either.
 *
 * @param hostname - Hostname to look up.
 * @param options - Optional IP family (`4`, `6`, or `0`) or {@link LookupOptions}.
 * @returns A promise resolving to the matched {@link LookupAddress}.
 * @throws {Error} If the hostname cannot be resolved.
 *
 * @example
 * ```ts
 * import { lookup } from "dns/promises";
 *
 * const { address, family } = await lookup("localhost", { family: 4 });
 * console.log(`${address} (IPv${family})`);
 * ```
 */
export function lookup(
  hostname: string,
  options?: number | LookupOptions
): Promise<LookupAddress> {
  return _lookupOneAsync(hostname, options);
}

/**
 * Resolves a hostname into all matching IP addresses using the OS resolver.
 *
 * Unlike {@link lookup}, which returns only the first address, `lookupAll` returns every
 * IPv4 and/or IPv6 address returned by the OS resolver.
 *
 * @param hostname - Hostname to look up.
 * @param family - Optional IP family filter (`4`, `6`, or `0` for any).
 * @returns A promise resolving to an array of {@link LookupAddress} entries.
 * @throws {Error} If the hostname cannot be resolved.
 *
 * @example
 * ```ts
 * import { lookupAll } from "dns/promises";
 *
 * const addresses = await lookupAll("example.com");
 * for (const entry of addresses) {
 *   console.log(`${entry.address} (IPv${entry.family})`);
 * }
 * ```
 */
export function lookupAll(
  hostname: string,
  family?: number
): Promise<LookupAddress[]> {
  return _lookupAllAsync(hostname, family);
}

/**
 * Resolves DNS resource records for `hostname` directly via DNS protocol queries.
 *
 * The resolved payload type depends on `rrtype` (for example, `string[]` for `"A"`/`"AAAA"`/`"CNAME"`/`"NS"`/`"PTR"`,
 * {@link MxRecord}`[]` for `"MX"`, `string[][]` for `"TXT"`, {@link SrvRecord}`[]` for `"SRV"`,
 * {@link SoaRecord} for `"SOA"`, and {@link CaaRecord}`[]` for `"CAA"`).
 *
 * @param hostname - Domain name to query.
 * @param rrtype - Resource record type (e.g. `"A"`, `"AAAA"`, `"MX"`, `"TXT"`, `"SRV"`, `"SOA"`, `"CAA"`; defaults to `"A"`).
 * @returns A promise resolving to the parsed record payload.
 * @throws {Error} If the DNS query fails or no matching records exist.
 *
 * @example
 * ```ts
 * import { resolve } from "dns/promises";
 *
 * const ips = await resolve("example.com", "A");
 * const mx = await resolve("example.com", "MX");
 * console.log(ips, mx);
 * ```
 */
export function resolve(hostname: string, rrtype?: "A" | "AAAA" | "CNAME" | "NS" | "PTR"): Promise<string[]>;
export function resolve(hostname: string, rrtype: "MX"): Promise<MxRecord[]>;
export function resolve(hostname: string, rrtype: "TXT"): Promise<string[][]>;
export function resolve(hostname: string, rrtype: "SRV"): Promise<SrvRecord[]>;
export function resolve(hostname: string, rrtype: "SOA"): Promise<SoaRecord>;
export function resolve(hostname: string, rrtype: "CAA"): Promise<CaaRecord[]>;
export function resolve(hostname: string, rrtype?: string): ResolveRecords;
export function resolve(hostname: string, rrtype?: string): ResolveRecords {
  return _resolveAsync(hostname, rrtype);
}

/**
 * Resolves IPv4 (`A`) DNS records for `hostname`.
 *
 * Queries DNS servers directly (bypassing `/etc/hosts`).
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of IPv4 address strings.
 * @throws {Error} If resolution fails or no `A` records exist.
 *
 * @example
 * ```ts
 * import { resolve4 } from "dns/promises";
 *
 * const ipv4s = await resolve4("example.com");
 * console.log("IPv4 addresses:", ipv4s);
 * ```
 */
export function resolve4(hostname: string): Promise<string[]> {
  return _resolve4Async(hostname);
}

/**
 * Resolves IPv6 (`AAAA`) DNS records for `hostname`.
 *
 * Queries DNS servers directly.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of IPv6 address strings.
 * @throws {Error} If resolution fails or no `AAAA` records exist.
 *
 * @example
 * ```ts
 * import { resolve6 } from "dns/promises";
 *
 * const ipv6s = await resolve6("example.com");
 * console.log("IPv6 addresses:", ipv6s);
 * ```
 */
export function resolve6(hostname: string): Promise<string[]> {
  return _resolve6Async(hostname);
}

/**
 * Resolves mail exchange (`MX`) records for `hostname`.
 *
 * Each {@link MxRecord} contains `exchange` (mail host) and `priority` (lower is preferred).
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of {@link MxRecord} objects.
 * @throws {Error} If resolution fails or no `MX` records exist.
 *
 * @example
 * ```ts
 * import { resolveMx } from "dns/promises";
 *
 * const records = await resolveMx("example.com");
 * records.sort((a, b) => a.priority - b.priority);
 * for (const r of records) {
 *   console.log(`${r.priority} ${r.exchange}`);
 * }
 * ```
 */
export function resolveMx(hostname: string): Promise<MxRecord[]> {
  return _resolveMxAsync(hostname);
}

/**
 * Resolves text (`TXT`) records for `hostname`.
 *
 * Each TXT record is represented as an array of character-string chunks; join each inner
 * array with `chunks.join("")` to obtain the full record text.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of TXT record chunk arrays.
 * @throws {Error} If resolution fails or no `TXT` records exist.
 *
 * @example
 * ```ts
 * import { resolveTxt } from "dns/promises";
 *
 * const records = await resolveTxt("example.com");
 * const values = records.map((chunks) => chunks.join(""));
 * console.log(values);
 * ```
 */
export function resolveTxt(hostname: string): Promise<string[][]> {
  return _resolveTxtAsync(hostname);
}

/**
 * Resolves service (`SRV`) records for `hostname`.
 *
 * Each {@link SrvRecord} specifies `name`, `port`, `priority`, and `weight`.
 *
 * @param hostname - Service domain name to query (e.g. `"_http._tcp.example.com"`).
 * @returns A promise resolving to an array of {@link SrvRecord} objects.
 * @throws {Error} If resolution fails or no `SRV` records exist.
 *
 * @example
 * ```ts
 * import { resolveSrv } from "dns/promises";
 *
 * const services = await resolveSrv("_http._tcp.example.com");
 * for (const s of services) {
 *   console.log(`${s.name}:${s.port} (priority=${s.priority}, weight=${s.weight})`);
 * }
 * ```
 */
export function resolveSrv(hostname: string): Promise<SrvRecord[]> {
  return _resolveSrvAsync(hostname);
}

/**
 * Resolves canonical name (`CNAME`) alias records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of CNAME target hostnames.
 * @throws {Error} If resolution fails or no `CNAME` records exist.
 *
 * @example
 * ```ts
 * import { resolveCname } from "dns/promises";
 *
 * const targets = await resolveCname("www.example.com");
 * console.log("CNAME targets:", targets);
 * ```
 */
export function resolveCname(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "CNAME");
}

/**
 * Resolves authoritative name server (`NS`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of nameserver hostnames.
 * @throws {Error} If resolution fails or no `NS` records exist.
 *
 * @example
 * ```ts
 * import { resolveNs } from "dns/promises";
 *
 * const servers = await resolveNs("example.com");
 * console.log("Nameservers:", servers);
 * ```
 */
export function resolveNs(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "NS");
}

/**
 * Resolves pointer (`PTR`) records for `hostname`.
 *
 * For reverse lookups starting from an IPv4/IPv6 literal, prefer {@link reverse}.
 *
 * @param hostname - Reverse-zone domain name to query (e.g. `"8.8.8.8.in-addr.arpa"`).
 * @returns A promise resolving to an array of pointer targets.
 * @throws {Error} If resolution fails or no `PTR` records exist.
 *
 * @example
 * ```ts
 * import { resolvePtr } from "dns/promises";
 *
 * const ptrs = await resolvePtr("8.8.8.8.in-addr.arpa");
 * console.log(ptrs);
 * ```
 */
export function resolvePtr(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "PTR");
}

/**
 * Resolves the Start of Authority (`SOA`) record for `hostname`.
 *
 * Returns zone authority metadata including `nsname`, `hostmaster`, `serial`,
 * `refresh`, `retry`, `expire`, and `minttl`.
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to the zone's {@link SoaRecord}.
 * @throws {Error} If resolution fails or no `SOA` record exists.
 *
 * @example
 * ```ts
 * import { resolveSoa } from "dns/promises";
 *
 * const soa = await resolveSoa("example.com");
 * console.log(`Primary NS: ${soa.nsname}, serial: ${soa.serial}`);
 * ```
 */
export function resolveSoa(hostname: string): Promise<SoaRecord> {
  return _resolveSoaAsync(hostname);
}

/**
 * Resolves Certification Authority Authorization (`CAA`) records for `hostname`.
 *
 * Each {@link CaaRecord} describes authorized certificate issuers (`tag`, `value`, `critical`).
 *
 * @param hostname - Domain name to query.
 * @returns A promise resolving to an array of {@link CaaRecord} objects.
 * @throws {Error} If resolution fails or no `CAA` records exist.
 *
 * @example
 * ```ts
 * import { resolveCaa } from "dns/promises";
 *
 * const caa = await resolveCaa("example.com");
 * for (const r of caa) {
 *   console.log(`${r.tag}: ${r.value} (critical=${r.critical})`);
 * }
 * ```
 */
export function resolveCaa(hostname: string): Promise<CaaRecord[]> {
  return _resolveCaaAsync(hostname);
}

/**
 * Performs a reverse DNS (`PTR`) query mapping an IPv4 or IPv6 address to hostnames.
 *
 * @param ip - IPv4 or IPv6 address literal to resolve in reverse.
 * @returns A promise resolving to an array of associated hostnames.
 * @throws {Error} If the reverse query fails or no PTR records exist for `ip`.
 *
 * @example
 * ```ts
 * import { reverse } from "dns/promises";
 *
 * const hostnames = await reverse("8.8.8.8");
 * console.log(hostnames);
 * ```
 */
export function reverse(ip: string): Promise<string[]> {
  return _reverseAsync(ip);
}

/** Default export providing the singleton `DnsPromises` namespace object. */
export default promises;
