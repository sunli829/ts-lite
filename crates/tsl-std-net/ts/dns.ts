import * as _net from "host:tsl_std_net";

export interface LookupAddress {
  address: string;
  family: number;
}

export interface LookupOptions {
  family?: number;
  all?: boolean;
}

export interface MxRecord {
  exchange: string;
  priority: number;
}

export interface SrvRecord {
  name: string;
  port: number;
  priority: number;
  weight: number;
}

export interface SoaRecord {
  nsname: string;
  hostmaster: string;
  serial: number;
  refresh: number;
  retry: number;
  expire: number;
  minttl: number;
}

export interface CaaRecord {
  critical: number;
  tag: string;
  value: string;
}

export type LookupCallback = (err: Error | null, address: string, family: number) => void;
export type DnsResultCallback<T> = (err: Error | null, result: T) => void;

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

export async function _resolveAsync(hostname: string, rrtype?: string): Promise<any> {
  const rt = rrtype !== undefined ? rrtype : "A";
  const raw = await _net.dnsResolve(hostname, rt);
  return JSON.parse(raw);
}

export async function _resolveStringListAsync(
  hostname: string,
  rrtype: string
): Promise<string[]> {
  const raw = await _net.dnsResolve(hostname, rrtype);
  const out: string[] = JSON.parse(raw);
  return out;
}

export function _resolve4Async(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "A");
}

export function _resolve6Async(hostname: string): Promise<string[]> {
  return _resolveStringListAsync(hostname, "AAAA");
}

export async function _resolveMxAsync(hostname: string): Promise<MxRecord[]> {
  const raw = await _net.dnsResolve(hostname, "MX");
  const out: MxRecord[] = JSON.parse(raw);
  return out;
}

export async function _resolveTxtAsync(hostname: string): Promise<string[][]> {
  const raw = await _net.dnsResolve(hostname, "TXT");
  const out: string[][] = JSON.parse(raw);
  return out;
}

export async function _resolveSrvAsync(hostname: string): Promise<SrvRecord[]> {
  const raw = await _net.dnsResolve(hostname, "SRV");
  const out: SrvRecord[] = JSON.parse(raw);
  return out;
}

export async function _resolveSoaAsync(hostname: string): Promise<SoaRecord> {
  const raw = await _net.dnsResolve(hostname, "SOA");
  const out: SoaRecord = JSON.parse(raw);
  return out;
}

export async function _resolveCaaAsync(hostname: string): Promise<CaaRecord[]> {
  const raw = await _net.dnsResolve(hostname, "CAA");
  const out: CaaRecord[] = JSON.parse(raw);
  return out;
}

export async function _reverseAsync(ip: string): Promise<string[]> {
  return await _net.dnsReverse(ip);
}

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

export function resolveSoa(hostname: string, cb: DnsResultCallback<SoaRecord | null>): void {
  _resolveSoaAsync(hostname)
    .then((res: SoaRecord) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      cb(err, null);
    });
}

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

export class DnsPromises {
  lookup(hostname: string, options?: number | LookupOptions): Promise<LookupAddress> {
    return _lookupOneAsync(hostname, options);
  }
  lookupAll(hostname: string, family?: number): Promise<LookupAddress[]> {
    return _lookupAllAsync(hostname, family);
  }
  resolve(hostname: string, rrtype?: string): Promise<any> {
    return _resolveAsync(hostname, rrtype);
  }
  resolve4(hostname: string): Promise<string[]> {
    return _resolve4Async(hostname);
  }
  resolve6(hostname: string): Promise<string[]> {
    return _resolve6Async(hostname);
  }
  resolveMx(hostname: string): Promise<MxRecord[]> {
    return _resolveMxAsync(hostname);
  }
  resolveTxt(hostname: string): Promise<string[][]> {
    return _resolveTxtAsync(hostname);
  }
  resolveSrv(hostname: string): Promise<SrvRecord[]> {
    return _resolveSrvAsync(hostname);
  }
  resolveCname(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "CNAME");
  }
  resolveNs(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "NS");
  }
  resolvePtr(hostname: string): Promise<string[]> {
    return _resolveStringListAsync(hostname, "PTR");
  }
  resolveSoa(hostname: string): Promise<SoaRecord> {
    return _resolveSoaAsync(hostname);
  }
  resolveCaa(hostname: string): Promise<CaaRecord[]> {
    return _resolveCaaAsync(hostname);
  }
  reverse(ip: string): Promise<string[]> {
    return _reverseAsync(ip);
  }
}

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

export default new DnsModule();
