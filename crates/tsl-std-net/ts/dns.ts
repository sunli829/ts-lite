/**
 * Asynchronous DNS lookup and record resolution (`dns`), compatible with Node.js `dns`.
 *
 * Provides both callback-based functions and a promise-based {@link promises} API
 * backed by the host resolver (`tokio` and `hickory-resolver`).
 *
 * @example
 * ```ts
 * import { lookup, promises } from "dns";
 *
 * lookup("localhost", (err, address, family) => {
 *   if (!err) console.log(address, family);
 * });
 *
 * const res = await promises.lookup("localhost");
 * console.log(res.address, res.family);
 * ```
 *
 * @module
 */

import * as _net from "native:net";

/**
 * Resolved IP address and address family returned by DNS lookup operations.
 */
export interface LookupAddress {
  /** String representation of the resolved IPv4 or IPv6 address. */
  address: string;
  /** IP version (`4` for IPv4 or `6` for IPv6). */
  family: number;
}

/**
 * Options controlling hostname lookup behavior.
 */
export interface LookupOptions {
  /** Desired IP address family (`4`, `6`, or `0` for either). */
  family?: number;
  /** When `true`, indicates all resolved addresses should be returned. */
  all?: boolean;
}

/**
 * DNS Mail Exchange (`MX`) resource record.
 */
export interface MxRecord {
  /** Mail server hostname. */
  exchange: string;
  /** Preference priority value (lower values have higher priority). */
  priority: number;
}

/**
 * DNS Service (`SRV`) resource record.
 */
export interface SrvRecord {
  /** Target hostname providing the service. */
  name: string;
  /** TCP or UDP port on which the service is offered. */
  port: number;
  /** Priority of the target host (lower values are preferred). */
  priority: number;
  /** Relative weight for records with the same priority. */
  weight: number;
}

/**
 * DNS Start of Authority (`SOA`) resource record.
 */
export interface SoaRecord {
  /** Primary authoritative nameserver for the zone. */
  nsname: string;
  /** Email address of the zone administrator in DNS label format. */
  hostmaster: string;
  /** Serial number of the zone. */
  serial: number;
  /** Time interval in seconds before the zone should be refreshed. */
  refresh: number;
  /** Time interval in seconds before a failed refresh should be retried. */
  retry: number;
  /** Upper limit in seconds before the zone is no longer authoritative. */
  expire: number;
  /** Minimum TTL value in seconds for negative caching. */
  minttl: number;
}

/**
 * DNS Certification Authority Authorization (`CAA`) resource record.
 */
export interface CaaRecord {
  /** Critical flag byte (typically `0` or `128`). */
  critical: number;
  /** Property tag (e.g. `"issue"`, `"issuewild"`, or `"iodef"`). */
  tag: string;
  /** Property value associated with {@link tag}. */
  value: string;
}

/**
 * Callback invoked when {@link lookup} completes.
 *
 * @param err - An `Error` if the lookup failed, or `null` on success.
 * @param address - Resolved IP address string (empty string on error).
 * @param family - Resolved IP version (`4` or `6`, or `0` on error).
 */
export type LookupCallback = (err: Error | null, address: string, family: number) => void;

/**
 * Generic Node-style callback for DNS resolution functions.
 *
 * @template T - Type of the resolved DNS record result.
 * @param err - An `Error` if resolution failed, or `null` on success.
 * @param result - Resolved DNS records (empty array or `null` on error).
 */
export type DnsResultCallback<T> = (err: Error | null, result: T) => void;

/** @internal */
export async function _lookupOneAsync(
  hostname: string,
  options?: number | LookupOptions
): Promise<LookupAddress> {
  let family = 0;
  if (typeof options === "number") {
    family = Math.trunc(options);
  } else if (options !== undefined) {
    if (options.family !== undefined) {
      family = Math.trunc(options.family);
    }
  }
  const flat = await _net.dnsLookup(hostname, i32(family));
  return { address: flat[0], family: Number(flat[1]) };
}

/** @internal */
export async function _lookupAllAsync(
  hostname: string,
  family?: number
): Promise<LookupAddress[]> {
  const fam = family !== undefined ? Math.trunc(family) : 0;
  const flat = await _net.dnsLookup(hostname, i32(fam));
  const out: LookupAddress[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) {
    out.push({ address: flat[i], family: Number(flat[i + 1]) });
  }
  return out;
}

/** The records of {@link resolve} for a resource record type not known statically. */
export type ResolveRecords =
  | Promise<string[]>
  | Promise<MxRecord[]>
  | Promise<string[][]>
  | Promise<SrvRecord[]>
  | Promise<SoaRecord>
  | Promise<CaaRecord[]>;

/** Records of a type known only at run time, boxed (for the callback API). */
async function _resolveBoxedAsync(hostname: string, rt: string): Promise<unknown> {
  if (rt === "MX") return await _resolveMxAsync(hostname);
  if (rt === "TXT") return await _resolveTxtAsync(hostname);
  if (rt === "SRV") return await _resolveSrvAsync(hostname);
  if (rt === "SOA") return await _resolveSoaAsync(hostname);
  if (rt === "CAA") return await _resolveCaaAsync(hostname);
  return await _resolveStringListAsync(hostname, rt);
}

/** @internal */
export function _resolveAsync(hostname: string, rrtype?: string): ResolveRecords {
  const rt = rrtype !== undefined ? rrtype : "A";
  if (rt === "MX") return _resolveMxAsync(hostname);
  if (rt === "TXT") return _resolveTxtAsync(hostname);
  if (rt === "SRV") return _resolveSrvAsync(hostname);
  if (rt === "SOA") return _resolveSoaAsync(hostname);
  if (rt === "CAA") return _resolveCaaAsync(hostname);
  return _resolveStringListAsync(hostname, rt);
}

/** @internal */
export async function _resolveStringListAsync(
  hostname: string,
  rrtype: string
): Promise<string[]> {
  const raw = await _net.dnsResolve(hostname, rrtype);
  const out: string[] = JSON.parse(raw);
  return out;
}

/** @internal */
export function _resolve4Async(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "A");
}

/** @internal */
export function _resolve6Async(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "AAAA");
}

/** @internal */
export async function _resolveMxAsync(hostname: string): Promise<MxRecord[]> {
  const raw = await _net.dnsResolve(hostname, "MX");
  const out: MxRecord[] = JSON.parse(raw);
  return out;
}

/** @internal */
export async function _resolveTxtAsync(hostname: string): Promise<string[][]> {
  const raw = await _net.dnsResolve(hostname, "TXT");
  const out: string[][] = JSON.parse(raw);
  return out;
}

/** @internal */
export async function _resolveSrvAsync(hostname: string): Promise<SrvRecord[]> {
  const raw = await _net.dnsResolve(hostname, "SRV");
  const out: SrvRecord[] = JSON.parse(raw);
  return out;
}

/** @internal */
export async function _resolveSoaAsync(hostname: string): Promise<SoaRecord> {
  const raw = await _net.dnsResolve(hostname, "SOA");
  const out: SoaRecord = JSON.parse(raw);
  return out;
}

/** @internal */
export async function _resolveCaaAsync(hostname: string): Promise<CaaRecord[]> {
  const raw = await _net.dnsResolve(hostname, "CAA");
  const out: CaaRecord[] = JSON.parse(raw);
  return out;
}

/** @internal */
export async function _reverseAsync(ip: string): Promise<string[]> {
  return await _net.dnsReverse(ip);
}

/**
 * Resolves a hostname into the first matching IPv4 or IPv6 address using the OS resolver.
 *
 * Consults the operating system's name resolution facilities (including `/etc/hosts` and
 * system DNS configuration), matching Node.js `dns.lookup`. Pass `4` or `6` (or
 * `{ family: 4 }` / `{ family: 6 }`) to restrict the IP family, or omit/pass `0` for either.
 * On error, the callback is invoked with `(err, "", 0)`.
 *
 * @param hostname - Hostname to look up (e.g. `"localhost"` or `"example.com"`).
 * @param optionsOrCb - IP family (`4`, `6`, or `0`), {@link LookupOptions}, or the completion callback.
 * @param maybeCb - Completion callback when options are provided as the second argument.
 *
 * @example
 * ```ts
 * import { lookup } from "dns";
 *
 * lookup("example.com", { family: 4 }, (err, address, family) => {
 *   if (err) {
 *     console.error("Lookup failed:", err.message);
 *     return;
 *   }
 *   console.log(`Resolved ${address} (IPv${family})`);
 * });
 * ```
 */
export function lookup(
  hostname: string,
  optionsOrCb: number | LookupOptions | LookupCallback,
  maybeCb?: LookupCallback
): void {
  let opts: number | LookupOptions | undefined = undefined;
  let cb: LookupCallback | undefined = undefined;
  if (typeof optionsOrCb === "function") {
    cb = optionsOrCb;
  } else {
    opts = optionsOrCb;
    cb = maybeCb;
  }
  const callback = cb;
  _lookupOneAsync(hostname, opts)
    .then((res: LookupAddress) => {
      if (callback !== undefined) {
        callback!(null, res.address, res.family);
      }
    })
    .catch((err: Error) => {
      if (callback !== undefined) callback!(err, "", 0);
    });
}

/**
 * Resolves DNS resource records for `hostname` directly via DNS protocol queries.
 *
 * Unlike {@link lookup}, `resolve` queries DNS servers directly rather than using `/etc/hosts`.
 * The shape of the result passed to the callback depends on `rrtype` (for example, `string[]`
 * for `"A"`/`"AAAA"`/`"CNAME"`/`"NS"`/`"PTR"`, {@link MxRecord}`[]` for `"MX"`, `string[][]`
 * for `"TXT"`, {@link SrvRecord}`[]` for `"SRV"`, {@link SoaRecord} for `"SOA"`, and
 * {@link CaaRecord}`[]` for `"CAA"`). Defaults to `"A"` when `rrtype` is omitted.
 *
 * @param hostname - Domain name to query.
 * @param rrtypeOrCb - Resource record type (e.g. `"A"`, `"AAAA"`, `"MX"`, `"TXT"`, `"SRV"`, `"CNAME"`, `"NS"`, `"PTR"`, `"SOA"`, `"CAA"`), defaulting to `"A"`, or the completion callback.
 * @param maybeCb - Completion callback when `rrtype` is provided as the second argument.
 *
 * @example
 * ```ts
 * import { resolve } from "dns";
 *
 * resolve("example.com", "MX", (err, records) => {
 *   if (err) {
 *     console.error("DNS resolve error:", err.message);
 *     return;
 *   }
 *   console.log(records);
 * });
 * ```
 */
export function resolve(
  hostname: string,
  rrtypeOrCb: string | DnsResultCallback<unknown>,
  maybeCb?: DnsResultCallback<unknown>
): void {
  let rrtype = "A";
  let cb: DnsResultCallback<unknown> | undefined = undefined;
  if (typeof rrtypeOrCb === "function") {
    cb = rrtypeOrCb;
  } else {
    rrtype = rrtypeOrCb;
    cb = maybeCb;
  }
  const callback = cb;
  _resolveBoxedAsync(hostname, rrtype)
    .then((res: unknown) => {
      if (callback !== undefined) callback!(null, res);
    })
    .catch((err: Error) => {
      const empty: unknown[] = [];
      if (callback !== undefined) callback!(err, empty);
    });
}

/**
 * Resolves IPv4 (`A`) DNS records for `hostname`.
 *
 * Queries DNS servers directly (bypassing `/etc/hosts`). On failure, invokes `cb` with
 * `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
 *
 * @example
 * ```ts
 * import { resolve4 } from "dns";
 *
 * resolve4("example.com", (err, addresses) => {
 *   if (!err) console.log("IPv4 addresses:", addresses);
 * });
 * ```
 */
export function resolve4(hostname: string, cb: DnsResultCallback<string[]>): void {
  _resolve4Async(hostname)
    .then((addrs: string[]) => {
      cb(null, addrs);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

/**
 * Resolves IPv6 (`AAAA`) DNS records for `hostname`.
 *
 * Queries DNS servers directly. On failure, invokes `cb` with `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
 *
 * @example
 * ```ts
 * import { resolve6 } from "dns";
 *
 * resolve6("example.com", (err, addresses) => {
 *   if (!err) console.log("IPv6 addresses:", addresses);
 * });
 * ```
 */
export function resolve6(hostname: string, cb: DnsResultCallback<string[]>): void {
  _resolve6Async(hostname)
    .then((addrs: string[]) => {
      cb(null, addrs);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

/**
 * Resolves mail exchange (`MX`) records for `hostname`.
 *
 * Each {@link MxRecord} provides the mail server `exchange` hostname and numeric `priority`
 * (lower values indicate higher preference). On failure, invokes `cb` with `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
 *
 * @example
 * ```ts
 * import { resolveMx } from "dns";
 *
 * resolveMx("example.com", (err, records) => {
 *   if (err) return;
 *   for (const r of records) {
 *     console.log(`priority=${r.priority} exchange=${r.exchange}`);
 *   }
 * });
 * ```
 */
export function resolveMx(hostname: string, cb: DnsResultCallback<MxRecord[]>): void {
  _resolveMxAsync(hostname)
    .then((res: MxRecord[]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: MxRecord[] = [];
      cb(err, empty);
    });
}

/**
 * Resolves text (`TXT`) records for `hostname`.
 *
 * Each TXT record is returned as an array of character-string chunks (`string[]`); join a
 * record's chunks with `chunks.join("")` to reconstruct long values such as SPF or DKIM strings.
 * On failure, invokes `cb` with `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
 *
 * @example
 * ```ts
 * import { resolveTxt } from "dns";
 *
 * resolveTxt("example.com", (err, records) => {
 *   if (err) return;
 *   for (const chunks of records) {
 *     console.log(chunks.join(""));
 *   }
 * });
 * ```
 */
export function resolveTxt(hostname: string, cb: DnsResultCallback<string[][]>): void {
  _resolveTxtAsync(hostname)
    .then((res: string[][]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: string[][] = [];
      cb(err, empty);
    });
}

/**
 * Resolves service (`SRV`) records for `hostname`.
 *
 * Each {@link SrvRecord} includes the target `name`, `port`, `priority`, and `weight`.
 * On failure, invokes `cb` with `(err, [])`.
 *
 * @param hostname - Service domain name to query (e.g. `"_xmpp-client._tcp.example.com"`).
 * @param cb - Callback receiving `(err, records)`.
 *
 * @example
 * ```ts
 * import { resolveSrv } from "dns";
 *
 * resolveSrv("_http._tcp.example.com", (err, records) => {
 *   if (err) return;
 *   for (const r of records) {
 *     console.log(`${r.name}:${r.port} (prio=${r.priority}, weight=${r.weight})`);
 *   }
 * });
 * ```
 */
export function resolveSrv(hostname: string, cb: DnsResultCallback<SrvRecord[]>): void {
  _resolveSrvAsync(hostname)
    .then((res: SrvRecord[]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: SrvRecord[] = [];
      cb(err, empty);
    });
}

/**
 * Resolves canonical name (`CNAME`) alias records for `hostname`.
 *
 * On failure, invokes `cb` with `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
 *
 * @example
 * ```ts
 * import { resolveCname } from "dns";
 *
 * resolveCname("www.example.com", (err, targets) => {
 *   if (!err) console.log("CNAME targets:", targets);
 * });
 * ```
 */
export function resolveCname(hostname: string, cb: DnsResultCallback<string[]>): void {
  _resolveStringListAsync(hostname, "CNAME")
    .then((res: string[]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

/**
 * Resolves authoritative name server (`NS`) records for `hostname`.
 *
 * On failure, invokes `cb` with `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
 *
 * @example
 * ```ts
 * import { resolveNs } from "dns";
 *
 * resolveNs("example.com", (err, nameservers) => {
 *   if (!err) console.log("Nameservers:", nameservers);
 * });
 * ```
 */
export function resolveNs(hostname: string, cb: DnsResultCallback<string[]>): void {
  _resolveStringListAsync(hostname, "NS")
    .then((res: string[]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

/**
 * Resolves pointer (`PTR`) records for `hostname`.
 *
 * Typically queried against reverse-DNS zone names (such as `"1.0.0.127.in-addr.arpa"`);
 * prefer {@link reverse} when starting from a raw IP address. On failure, invokes `cb` with
 * `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
 *
 * @example
 * ```ts
 * import { resolvePtr } from "dns";
 *
 * resolvePtr("8.8.8.8.in-addr.arpa", (err, records) => {
 *   if (!err) console.log("PTR records:", records);
 * });
 * ```
 */
export function resolvePtr(hostname: string, cb: DnsResultCallback<string[]>): void {
  _resolveStringListAsync(hostname, "PTR")
    .then((res: string[]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

/**
 * Resolves the Start of Authority (`SOA`) record for `hostname`.
 *
 * Returns a single {@link SoaRecord} describing the primary nameserver (`nsname`),
 * zone contact (`hostmaster`), `serial`, and timing parameters (`refresh`, `retry`,
 * `expire`, `minttl`). On failure, invokes `cb` with `(err, null)`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, record)` (`null` on error).
 *
 * @example
 * ```ts
 * import { resolveSoa } from "dns";
 *
 * resolveSoa("example.com", (err, soa) => {
 *   if (!err && soa !== null) {
 *     console.log(`Primary NS: ${soa.nsname}, serial: ${soa.serial}`);
 *   }
 * });
 * ```
 */
export function resolveSoa(hostname: string, cb: DnsResultCallback<SoaRecord | null>): void {
  _resolveSoaAsync(hostname)
    .then((res: SoaRecord) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      cb(err, null);
    });
}

/**
 * Resolves Certification Authority Authorization (`CAA`) records for `hostname`.
 *
 * Each {@link CaaRecord} specifies which certificate authorities are permitted to issue
 * certificates for the domain via `tag` (such as `"issue"`, `"issuewild"`, or `"iodef"`),
 * `value`, and `critical`. On failure, invokes `cb` with `(err, [])`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
 *
 * @example
 * ```ts
 * import { resolveCaa } from "dns";
 *
 * resolveCaa("example.com", (err, records) => {
 *   if (err) return;
 *   for (const r of records) {
 *     console.log(`${r.tag}=${r.value} (critical=${r.critical})`);
 *   }
 * });
 * ```
 */
export function resolveCaa(hostname: string, cb: DnsResultCallback<CaaRecord[]>): void {
  _resolveCaaAsync(hostname)
    .then((res: CaaRecord[]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: CaaRecord[] = [];
      cb(err, empty);
    });
}

/**
 * Performs a reverse DNS (`PTR`) query mapping an IPv4 or IPv6 address to hostnames.
 *
 * On failure (for example, if no PTR record exists for `ip`), invokes `cb` with `(err, [])`.
 *
 * @param ip - IPv4 or IPv6 address literal to resolve in reverse.
 * @param cb - Callback receiving `(err, hostnames)`.
 *
 * @example
 * ```ts
 * import { reverse } from "dns";
 *
 * reverse("8.8.8.8", (err, hostnames) => {
 *   if (!err) console.log("Hostnames:", hostnames);
 * });
 * ```
 */
export function reverse(ip: string, cb: DnsResultCallback<string[]>): void {
  _reverseAsync(ip)
    .then((res: string[]) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

/**
 * Promise-based DNS lookup and resolution interface.
 *
 * Exposed as {@link promises} from `dns` and as the default export of `dns/promises`.
 * All methods reject with an `Error` if the DNS query fails or no matching records exist.
 *
 * @example
 * ```ts
 * import { promises as dns } from "dns";
 *
 * const { address, family } = await dns.lookup("localhost");
 * console.log(`localhost -> ${address} (IPv${family})`);
 * ```
 */
export class DnsPromises {
  /**
   * Resolves a hostname into the first matching IPv4 or IPv6 address using the OS resolver.
   *
   * @param hostname - Hostname to look up.
   * @param options - Optional IP family (`4`, `6`, or `0`) or {@link LookupOptions}.
   * @returns A promise resolving to the matched {@link LookupAddress}.
   * @throws {Error} If the hostname cannot be resolved.
   *
   * @example
   * ```ts
   * import { promises as dns } from "dns";
   *
   * const res = await dns.lookup("example.com", { family: 4 });
   * console.log(res.address, res.family);
   * ```
   */
  lookup(hostname: string, options?: number | LookupOptions): Promise<LookupAddress> {
    return _lookupOneAsync(hostname, options);
  }
  /**
   * Resolves a hostname into all matching IP addresses using the OS resolver.
   *
   * @param hostname - Hostname to look up.
   * @param family - Optional IP family filter (`4`, `6`, or `0` for any).
   * @returns A promise resolving to an array of {@link LookupAddress} entries.
   * @throws {Error} If the hostname cannot be resolved.
   *
   * @example
   * ```ts
   * import { promises as dns } from "dns";
   *
   * const addrs = await dns.lookupAll("localhost");
   * for (const a of addrs) {
   *   console.log(`${a.address} (IPv${a.family})`);
   * }
   * ```
   */
  lookupAll(hostname: string, family?: number): Promise<LookupAddress[]> {
    return _lookupAllAsync(hostname, family);
  }
  /**
   * Resolves DNS records for `hostname` of the given resource record type.
   *
   * @param hostname - Domain name to query.
   * @param rrtype - Resource record type (defaults to `"A"`).
   * @returns A promise resolving to the parsed record payload.
   * @throws {Error} If the DNS query fails or no records of `rrtype` exist.
   *
   * @example
   * ```ts
   * import { promises as dns } from "dns";
   *
   * const records = await dns.resolve("example.com", "A");
   * console.log(records);
   * ```
   */
  resolve(hostname: string, rrtype?: "A" | "AAAA" | "CNAME" | "NS" | "PTR"): Promise<string[]>;
  resolve(hostname: string, rrtype: "MX"): Promise<MxRecord[]>;
  resolve(hostname: string, rrtype: "TXT"): Promise<string[][]>;
  resolve(hostname: string, rrtype: "SRV"): Promise<SrvRecord[]>;
  resolve(hostname: string, rrtype: "SOA"): Promise<SoaRecord>;
  resolve(hostname: string, rrtype: "CAA"): Promise<CaaRecord[]>;
  resolve(hostname: string, rrtype?: string): ResolveRecords;
  resolve(hostname: string, rrtype?: string): ResolveRecords {
    return _resolveAsync(hostname, rrtype);
  }
  /**
   * Resolves IPv4 (`A`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of IPv4 address strings.
   * @throws {Error} If resolution fails or no `A` records exist.
   */
  resolve4(hostname: string): Promise<string[]> {
    return _resolve4Async(hostname);
  }
  /**
   * Resolves IPv6 (`AAAA`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of IPv6 address strings.
   * @throws {Error} If resolution fails or no `AAAA` records exist.
   */
  resolve6(hostname: string): Promise<string[]> {
    return _resolve6Async(hostname);
  }
  /**
   * Resolves mail exchange (`MX`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of {@link MxRecord} objects.
   * @throws {Error} If resolution fails or no `MX` records exist.
   */
  resolveMx(hostname: string): Promise<MxRecord[]> {
    return _resolveMxAsync(hostname);
  }
  /**
   * Resolves text (`TXT`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of TXT record chunk arrays.
   * @throws {Error} If resolution fails or no `TXT` records exist.
   */
  resolveTxt(hostname: string): Promise<string[][]> {
    return _resolveTxtAsync(hostname);
  }
  /**
   * Resolves service (`SRV`) records for `hostname`.
   *
   * @param hostname - Service domain name to query.
   * @returns A promise resolving to an array of {@link SrvRecord} objects.
   * @throws {Error} If resolution fails or no `SRV` records exist.
   */
  resolveSrv(hostname: string): Promise<SrvRecord[]> {
    return _resolveSrvAsync(hostname);
  }
  /**
   * Resolves canonical name (`CNAME`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of CNAME target hostnames.
   * @throws {Error} If resolution fails or no `CNAME` records exist.
   */
  resolveCname(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "CNAME");
  }
  /**
   * Resolves name server (`NS`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of nameserver hostnames.
   * @throws {Error} If resolution fails or no `NS` records exist.
   */
  resolveNs(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "NS");
  }
  /**
   * Resolves pointer (`PTR`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of pointer targets.
   * @throws {Error} If resolution fails or no `PTR` records exist.
   */
  resolvePtr(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "PTR");
  }
  /**
   * Resolves the Start of Authority (`SOA`) record for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to the zone's {@link SoaRecord}.
   * @throws {Error} If resolution fails or no `SOA` record exists.
   */
  resolveSoa(hostname: string): Promise<SoaRecord> {
    return _resolveSoaAsync(hostname);
  }
  /**
   * Resolves Certification Authority Authorization (`CAA`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of {@link CaaRecord} objects.
   * @throws {Error} If resolution fails or no `CAA` records exist.
   */
  resolveCaa(hostname: string): Promise<CaaRecord[]> {
    return _resolveCaaAsync(hostname);
  }
  /**
   * Performs a reverse DNS query for an IPv4 or IPv6 address.
   *
   * @param ip - IP address to resolve in reverse.
   * @returns A promise resolving to an array of associated hostnames.
   * @throws {Error} If reverse lookup fails or no PTR record exists.
   *
   * @example
   * ```ts
   * import { promises as dns } from "dns";
   *
   * const hosts = await dns.reverse("8.8.8.8");
   * console.log(hosts);
   * ```
   */
  reverse(ip: string): Promise<string[]> {
    return _reverseAsync(ip);
  }
}

/** Singleton {@link DnsPromises} instance for promise-based DNS operations. */
export const promises: DnsPromises = new DnsPromises();

class DnsModule {
  promises: DnsPromises = promises;
  lookup(
    hostname: string,
    optionsOrCb: number | LookupOptions | LookupCallback,
    maybeCb?: LookupCallback
  ): void {
    lookup(hostname, optionsOrCb, maybeCb);
  }
  resolve(
    hostname: string,
    rrtypeOrCb: string | DnsResultCallback<unknown>,
    maybeCb?: DnsResultCallback<unknown>
  ): void {
    resolve(hostname, rrtypeOrCb, maybeCb);
  }
  resolve4(hostname: string, cb: DnsResultCallback<string[]>): void {
    resolve4(hostname, cb);
  }
  resolve6(hostname: string, cb: DnsResultCallback<string[]>): void {
    resolve6(hostname, cb);
  }
  resolveMx(hostname: string, cb: DnsResultCallback<MxRecord[]>): void {
    resolveMx(hostname, cb);
  }
  resolveTxt(hostname: string, cb: DnsResultCallback<string[][]>): void {
    resolveTxt(hostname, cb);
  }
  resolveSrv(hostname: string, cb: DnsResultCallback<SrvRecord[]>): void {
    resolveSrv(hostname, cb);
  }
  resolveCname(hostname: string, cb: DnsResultCallback<string[]>): void {
    resolveCname(hostname, cb);
  }
  resolveNs(hostname: string, cb: DnsResultCallback<string[]>): void {
    resolveNs(hostname, cb);
  }
  resolvePtr(hostname: string, cb: DnsResultCallback<string[]>): void {
    resolvePtr(hostname, cb);
  }
  resolveSoa(hostname: string, cb: DnsResultCallback<SoaRecord | null>): void {
    resolveSoa(hostname, cb);
  }
  resolveCaa(hostname: string, cb: DnsResultCallback<CaaRecord[]>): void {
    resolveCaa(hostname, cb);
  }
  reverse(ip: string, cb: DnsResultCallback<string[]>): void {
    reverse(ip, cb);
  }
}

/** Default export providing the `dns` namespace object. */
export default new DnsModule();
