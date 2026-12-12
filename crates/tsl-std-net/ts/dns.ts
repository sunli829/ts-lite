/**
 * Asynchronous DNS lookup and record resolution (`tsl:dns`), compatible with Node.js `dns`.
 *
 * Provides both callback-based functions and a promise-based {@link promises} API
 * backed by the host resolver (`tokio` and `hickory-resolver`).
 *
 * @example
 * ```ts
 * import { lookup, promises } from "tsl:dns";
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

import * as _net from "host:tsl_std_net";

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

/** @internal */
export async function _resolveAsync(hostname: string, rrtype?: string): Promise<any> {
  const rt = rrtype !== undefined ? rrtype : "A";
  const raw = await _net.dnsResolve(hostname, rt);
  return JSON.parse(raw);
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
 * @param hostname - Hostname to look up.
 * @param optionsOrCb - IP family (`4` or `6`), {@link LookupOptions}, or the completion callback.
 * @param maybeCb - Completion callback when options are provided as the second argument.
 *
 * @example
 * ```ts
 * import { lookup } from "tsl:dns";
 *
 * lookup("example.com", 4, (err, address, family) => {
 *   if (!err) console.log(`${address} (IPv${family})`);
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
 * Resolves DNS records for `hostname` of the specified resource record type.
 *
 * @param hostname - Domain name to query.
 * @param rrtypeOrCb - Resource record type (e.g. `"A"`, `"AAAA"`, `"MX"`, `"TXT"`, `"SRV"`, `"CNAME"`, `"NS"`, `"PTR"`, `"SOA"`, `"CAA"`), defaulting to `"A"`, or the completion callback.
 * @param maybeCb - Completion callback when `rrtype` is provided as the second argument.
 */
export function resolve(
  hostname: string,
  rrtypeOrCb: string | DnsResultCallback<any>,
  maybeCb?: DnsResultCallback<any>
): void {
  let rrtype = "A";
  let cb: DnsResultCallback<any> | undefined = undefined;
  if (typeof rrtypeOrCb === "function") {
    cb = rrtypeOrCb;
  } else {
    rrtype = rrtypeOrCb;
    cb = maybeCb;
  }
  const callback = cb;
  _resolveAsync(hostname, rrtype)
    .then((res: any) => {
      if (callback !== undefined) callback!(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      if (callback !== undefined) callback!(err, empty);
    });
}

/**
 * Resolves IPv4 (`A`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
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
 * Resolves IPv6 (`AAAA`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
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
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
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
 * Each TXT record is represented as an array of character-string chunks.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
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
 * @param hostname - Service domain name to query (e.g. `"_http._tcp.example.com"`).
 * @param cb - Callback receiving `(err, records)`.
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
 * Resolves canonical name (`CNAME`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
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
 * Resolves name server (`NS`) records for `hostname`.
 *
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, addresses)`.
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
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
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
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, record)` (`null` on error).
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
 * @param hostname - Domain name to query.
 * @param cb - Callback receiving `(err, records)`.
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
 * Performs a reverse DNS query mapping an IPv4 or IPv6 address to hostnames.
 *
 * @param ip - IP address to resolve in reverse.
 * @param cb - Callback receiving `(err, hostnames)`.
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
 * Exposed as {@link promises} from `tsl:dns` and as the default export of `tsl:dns/promises`.
 */
export class DnsPromises {
  /**
   * Resolves a hostname into the first matching IPv4 or IPv6 address.
   *
   * @param hostname - Hostname to look up.
   * @param options - Optional IP family (`4` or `6`) or {@link LookupOptions}.
   * @returns A promise resolving to the matched {@link LookupAddress}.
   */
  lookup(hostname: string, options?: number | LookupOptions): Promise<LookupAddress> {
    return _lookupOneAsync(hostname, options);
  }
  /**
   * Resolves a hostname into all matching IP addresses.
   *
   * @param hostname - Hostname to look up.
   * @param family - Optional IP family filter (`4`, `6`, or `0` for any).
   * @returns A promise resolving to an array of {@link LookupAddress} entries.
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
   */
  resolve(hostname: string, rrtype?: string): Promise<any> {
    return _resolveAsync(hostname, rrtype);
  }
  /**
   * Resolves IPv4 (`A`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of IPv4 address strings.
   */
  resolve4(hostname: string): Promise<string[]> {
    return _resolve4Async(hostname);
  }
  /**
   * Resolves IPv6 (`AAAA`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of IPv6 address strings.
   */
  resolve6(hostname: string): Promise<string[]> {
    return _resolve6Async(hostname);
  }
  /**
   * Resolves mail exchange (`MX`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of {@link MxRecord} objects.
   */
  resolveMx(hostname: string): Promise<MxRecord[]> {
    return _resolveMxAsync(hostname);
  }
  /**
   * Resolves text (`TXT`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of TXT record chunk arrays.
   */
  resolveTxt(hostname: string): Promise<string[][]> {
    return _resolveTxtAsync(hostname);
  }
  /**
   * Resolves service (`SRV`) records for `hostname`.
   *
   * @param hostname - Service domain name to query.
   * @returns A promise resolving to an array of {@link SrvRecord} objects.
   */
  resolveSrv(hostname: string): Promise<SrvRecord[]> {
    return _resolveSrvAsync(hostname);
  }
  /**
   * Resolves canonical name (`CNAME`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of CNAME target hostnames.
   */
  resolveCname(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "CNAME");
  }
  /**
   * Resolves name server (`NS`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of nameserver hostnames.
   */
  resolveNs(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "NS");
  }
  /**
   * Resolves pointer (`PTR`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of pointer targets.
   */
  resolvePtr(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "PTR");
  }
  /**
   * Resolves the Start of Authority (`SOA`) record for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to the zone's {@link SoaRecord}.
   */
  resolveSoa(hostname: string): Promise<SoaRecord> {
    return _resolveSoaAsync(hostname);
  }
  /**
   * Resolves Certification Authority Authorization (`CAA`) records for `hostname`.
   *
   * @param hostname - Domain name to query.
   * @returns A promise resolving to an array of {@link CaaRecord} objects.
   */
  resolveCaa(hostname: string): Promise<CaaRecord[]> {
    return _resolveCaaAsync(hostname);
  }
  /**
   * Performs a reverse DNS query for an IPv4 or IPv6 address.
   *
   * @param ip - IP address to resolve in reverse.
   * @returns A promise resolving to an array of associated hostnames.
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
    rrtypeOrCb: string | DnsResultCallback<any>,
    maybeCb?: DnsResultCallback<any>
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

/** Default export providing the `tsl:dns` namespace object. */
export default new DnsModule();
