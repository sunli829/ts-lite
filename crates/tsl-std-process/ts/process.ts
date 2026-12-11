import * as _proc from "host:tsl_std_process";
import { Buffer } from "node:buffer";

export const argv: string[] = _proc.argv();
export const argv0: string = argv.length > 0 ? argv[0] : "tsl";
export const execPath: string = _proc.execPath();
export const pid: number = f64(_proc.pid());
export const ppid: number = 0;
export const platform: string = _proc.platform();
export const arch: string = _proc.arch();
export const version: string = "v22.12.0";
export const versions = {
  node: "22.12.0",
  tslite: "0.1.0",
};

export let exitCode: number = 0;

export const env: Record<string, string> = (() => {
  const pairs = _proc.envPairs();
  const out: Record<string, string> = {};
  for (let i = 0; i + 1 < pairs.length; i += 2) {
    out[pairs[i]] = pairs[i + 1];
  }
  return out;
})();

export function cwd(): string {
  return _proc.cwd();
}

export function chdir(directory: string): void {
  _proc.chdir(directory);
}

export function uptime(): number {
  return _proc.uptime();
}

export function hrtime(prev?: [number, number]): [number, number] {
  const totalNs = _proc.hrtimeNs();
  let sec = Math.floor(totalNs / 1e9);
  let ns = Math.floor(totalNs - sec * 1e9);
  if (prev !== undefined) {
    sec -= prev[0];
    ns -= prev[1];
    if (ns < 0) {
      sec -= 1;
      ns += 1e9;
    }
  }
  return [sec, ns];
}

export function hrtimeBigInt(): bigint {
  return BigInt(Math.trunc(_proc.hrtimeNs()));
}

export function memoryUsage(): {
  rss: number;
  heapTotal: number;
  heapUsed: number;
  external: number;
  arrayBuffers: number;
} {
  return {
    rss: 0,
    heapTotal: 0,
    heapUsed: 0,
    external: 0,
    arrayBuffers: 0,
  };
}

export function nextTick(callback: () => void): void {
  Promise.resolve(undefined).then(() => {
    callback();
  });
}

export const stdout = {
  write(chunk: string | Buffer): boolean {
    const s = chunk instanceof Buffer ? chunk.toString("utf8") : chunk;
    return _proc.stdoutWrite(s);
  },
  isTTY: false,
};

export const stderr = {
  write(chunk: string | Buffer): boolean {
    const s = chunk instanceof Buffer ? chunk.toString("utf8") : chunk;
    return _proc.stderrWrite(s);
  },
  isTTY: false,
};

export class ProcessExitError extends Error {
  code: number;
  constructor(code: number) {
    super(`process.exit(${code})`);
    this.name = "ProcessExitError";
    this.code = code;
  }
}

export function exit(code?: number): void {
  const c = code !== undefined ? Math.trunc(code) : exitCode;
  exitCode = c;
  throw new ProcessExitError(c);
}

export default {
  argv,
  argv0,
  execPath,
  pid,
  ppid,
  platform,
  arch,
  version,
  versions,
  env,
  cwd,
  chdir,
  uptime,
  hrtime,
  hrtimeBigInt,
  memoryUsage,
  nextTick,
  stdout,
  stderr,
  exit,
  ProcessExitError,
};
