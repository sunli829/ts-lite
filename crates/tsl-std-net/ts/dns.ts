import * as _net from "host:tsl_std_net";

export interface LookupAddress {
  address: string;
  family: number;
}

export interface LookupOptions {
  family?: number;
  all?: boolean;
}

export async function _lookupAsync(
  hostname: string,
  options?: any
): Promise<any> {
  let family = 0;
  let all = false;
  if (typeof options === "number") {
    family = Math.trunc(options);
  } else if (options !== undefined && options !== null) {
    const fam: any = options.family;
    if (typeof fam === "number") family = Math.trunc(fam);
    if (options.all === true) all = true;
  }
  const flat = await _net.dnsLookup(hostname, i32(family));
  if (all) {
    const out: LookupAddress[] = [];
    for (let i = 0; i + 1 < flat.length; i += 2) {
      out.push({ address: flat[i], family: Number(flat[i + 1]) });
    }
    return out;
  }
  return { address: flat[0], family: Number(flat[1]) };
}

export async function _resolveAsync(hostname: string, rrtype?: string): Promise<any> {
  const rt = rrtype !== undefined ? rrtype : "A";
  const raw = await _net.dnsResolve(hostname, rt);
  return JSON.parse(raw);
}

export async function _resolve4Async(hostname: string): Promise<string[]> {
  const raw = await _net.dnsResolve(hostname, "A");
  const parsed: any = JSON.parse(raw);
  const out: string[] = [];
  for (let i = 0; i < parsed.length; i++) {
    out.push(String(parsed[i]));
  }
  return out;
}

export async function _resolve6Async(hostname: string): Promise<string[]> {
  const raw = await _net.dnsResolve(hostname, "AAAA");
  const parsed: any = JSON.parse(raw);
  const out: string[] = [];
  for (let i = 0; i < parsed.length; i++) {
    out.push(String(parsed[i]));
  }
  return out;
}

export async function _reverseAsync(ip: string): Promise<string[]> {
  return await _net.dnsReverse(ip);
}

export function lookup(hostname: string, optionsOrCb: any, maybeCb?: any): void {
  let opts: any = undefined;
  let cb: any = null;
  if (typeof optionsOrCb === "function") {
    cb = optionsOrCb;
  } else {
    opts = optionsOrCb;
    cb = maybeCb;
  }
  _lookupAsync(hostname, opts)
    .then((res: any) => {
      if (cb !== null) {
        if (Array.isArray(res)) {
          cb(null, res);
        } else {
          cb(null, res.address, res.family);
        }
      }
    })
    .catch((err: Error) => {
      if (cb !== null) cb(err, "", 0);
    });
}

export function resolve(hostname: string, rrtypeOrCb: any, maybeCb?: any): void {
  let rrtype = "A";
  let cb: any = null;
  if (typeof rrtypeOrCb === "function") {
    cb = rrtypeOrCb;
  } else {
    rrtype = String(rrtypeOrCb);
    cb = maybeCb;
  }
  _resolveAsync(hostname, rrtype)
    .then((res: any) => {
      if (cb !== null) cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      if (cb !== null) cb(err, empty);
    });
}

export function resolve4(hostname: string, cb: any): void {
  _resolve4Async(hostname)
    .then((addrs: string[]) => {
      cb(null, addrs);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

export function resolve6(hostname: string, cb: any): void {
  _resolve6Async(hostname)
    .then((addrs: string[]) => {
      cb(null, addrs);
    })
    .catch((err: Error) => {
      const empty: string[] = [];
      cb(err, empty);
    });
}

export function resolveMx(hostname: string, cb: any): void {
  _resolveAsync(hostname, "MX")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      cb(err, empty);
    });
}

export function resolveTxt(hostname: string, cb: any): void {
  _resolveAsync(hostname, "TXT")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      cb(err, empty);
    });
}

export function resolveSrv(hostname: string, cb: any): void {
  _resolveAsync(hostname, "SRV")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      cb(err, empty);
    });
}

export function resolveCname(hostname: string, cb: any): void {
  _resolveAsync(hostname, "CNAME")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      cb(err, empty);
    });
}

export function resolveNs(hostname: string, cb: any): void {
  _resolveAsync(hostname, "NS")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      cb(err, empty);
    });
}

export function resolvePtr(hostname: string, cb: any): void {
  _resolveAsync(hostname, "PTR")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      cb(err, empty);
    });
}

export function resolveSoa(hostname: string, cb: any): void {
  _resolveAsync(hostname, "SOA")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      cb(err, null);
    });
}

export function resolveCaa(hostname: string, cb: any): void {
  _resolveAsync(hostname, "CAA")
    .then((res: any) => {
      cb(null, res);
    })
    .catch((err: Error) => {
      const empty: any[] = [];
      cb(err, empty);
    });
}

export function reverse(ip: string, cb: any): void {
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
  lookup(hostname: string, options?: number | LookupOptions): Promise<any> {
    return _lookupAsync(hostname, options);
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
  resolveMx(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "MX");
  }
  resolveTxt(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "TXT");
  }
  resolveSrv(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "SRV");
  }
  resolveCname(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "CNAME");
  }
  resolveNs(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "NS");
  }
  resolvePtr(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "PTR");
  }
  resolveSoa(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "SOA");
  }
  resolveCaa(hostname: string): Promise<any> {
    return _resolveAsync(hostname, "CAA");
  }
  reverse(ip: string): Promise<string[]> {
    return _reverseAsync(ip);
  }
}

export const promises: DnsPromises = new DnsPromises();

class DnsModule {
  promises: DnsPromises = promises;
  lookup(hostname: string, optionsOrCb: any, maybeCb?: any): void {
    lookup(hostname, optionsOrCb, maybeCb);
  }
  resolve(hostname: string, rrtypeOrCb: any, maybeCb?: any): void {
    resolve(hostname, rrtypeOrCb, maybeCb);
  }
  resolve4(hostname: string, cb: any): void {
    resolve4(hostname, cb);
  }
  resolve6(hostname: string, cb: any): void {
    resolve6(hostname, cb);
  }
  resolveMx(hostname: string, cb: any): void {
    resolveMx(hostname, cb);
  }
  resolveTxt(hostname: string, cb: any): void {
    resolveTxt(hostname, cb);
  }
  resolveSrv(hostname: string, cb: any): void {
    resolveSrv(hostname, cb);
  }
  resolveCname(hostname: string, cb: any): void {
    resolveCname(hostname, cb);
  }
  resolveNs(hostname: string, cb: any): void {
    resolveNs(hostname, cb);
  }
  resolvePtr(hostname: string, cb: any): void {
    resolvePtr(hostname, cb);
  }
  resolveSoa(hostname: string, cb: any): void {
    resolveSoa(hostname, cb);
  }
  resolveCaa(hostname: string, cb: any): void {
    resolveCaa(hostname, cb);
  }
  reverse(ip: string, cb: any): void {
    reverse(ip, cb);
  }
}

export default new DnsModule();
