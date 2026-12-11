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

export async function _resolve4Async(hostname: string): Promise<string[]> {
  const flat = await _net.dnsLookup(hostname, i32(4));
  const out: string[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) {
    out.push(flat[i]);
  }
  return out;
}

export async function _resolve6Async(hostname: string): Promise<string[]> {
  const flat = await _net.dnsLookup(hostname, i32(6));
  const out: string[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) {
    out.push(flat[i]);
  }
  return out;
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

export function resolve4(
  hostname: string,
  cb: (err: Error | null, addresses: string[]) => void
): void {
  _resolve4Async(hostname)
    .then((addrs: string[]) => cb(null, addrs))
    .catch((err: Error) => cb(err, []));
}

export function resolve6(
  hostname: string,
  cb: (err: Error | null, addresses: string[]) => void
): void {
  _resolve6Async(hostname)
    .then((addrs: string[]) => cb(null, addrs))
    .catch((err: Error) => cb(err, []));
}

export class DnsPromises {
  lookup(hostname: string, options?: number | LookupOptions): Promise<any> {
    return _lookupAsync(hostname, options);
  }
  resolve(hostname: string): Promise<string[]> {
    return _resolve4Async(hostname);
  }
  resolve4(hostname: string): Promise<string[]> {
    return _resolve4Async(hostname);
  }
  resolve6(hostname: string): Promise<string[]> {
    return _resolve6Async(hostname);
  }
}

export const promises: DnsPromises = new DnsPromises();

class DnsModule {
  promises: DnsPromises = promises;
  lookup(hostname: string, optionsOrCb: any, maybeCb?: any): void {
    lookup(hostname, optionsOrCb, maybeCb);
  }
  resolve4(hostname: string, cb: (err: Error | null, addrs: string[]) => void): void {
    resolve4(hostname, cb);
  }
  resolve6(hostname: string, cb: (err: Error | null, addrs: string[]) => void): void {
    resolve6(hostname, cb);
  }
}

export default new DnsModule();
