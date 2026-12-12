import * as _proc from "host:tsl_std_process";
import { Buffer } from "node:buffer";

export interface ProcessVersions {
  node: string;
  tslite: string;
}

export interface MemoryUsage {
  rss: number;
  heapTotal: number;
  heapUsed: number;
  external: number;
  arrayBuffers: number;
}

export interface ProcessWriteStream {
  write(chunk: string | Buffer): boolean;
  isTTY: boolean;
}

export const argv: string[] = _proc.argv();
export const argv0: string = argv.length > 0 ? argv[0] : "tsl";
export const execPath: string = _proc.execPath();
export const pid: number = f64(_proc.pid());
export const ppid: number = f64(_proc.ppid());
export const platform: string = _proc.platform();
export const arch: string = _proc.arch();
export const version: string = "v22.12.0";
export const versions: ProcessVersions = {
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

export function getEnv(key: string): string | undefined {
  const v = _proc.envGet(key);
  return v !== null ? v : undefined;
}

export function setEnv(key: string, value: string): void {
  env[key] = value;
  _proc.envSet(key, value);
}

export function deleteEnv(key: string): void {
  delete env[key];
  _proc.envDelete(key);
}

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

export function memoryUsage(): MemoryUsage {
  const info = _proc.memoryInfo();
  const rss = info.length > 0 ? info[0] : 0;
  const virt = info.length > 1 ? info[1] : 0;
  return {
    rss,
    heapTotal: virt,
    heapUsed: rss,
    external: 0,
    arrayBuffers: 0,
  };
}

export function nextTick(callback: () => void): void {
  Promise.resolve(undefined).then(() => {
    callback();
  });
}

export const stdout: ProcessWriteStream = {
  write(chunk: string | Buffer): boolean {
    const s = chunk instanceof Buffer ? chunk.toString("utf8") : chunk;
    return _proc.stdoutWrite(s);
  },
  isTTY: false,
};

export const stderr: ProcessWriteStream = {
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

class ProcessModule {
  argv: string[] = argv;
  argv0: string = argv0;
  execPath: string = execPath;
  pid: number = pid;
  ppid: number = ppid;
  platform: string = platform;
  arch: string = arch;
  version: string = version;
  versions: ProcessVersions = versions;
  env: Record<string, string> = env;
  stdout: ProcessWriteStream = stdout;
  stderr: ProcessWriteStream = stderr;
  ProcessExitError = ProcessExitError;

  get exitCode(): number {
    return exitCode;
  }
  set exitCode(v: number) {
    exitCode = v;
  }
  getEnv(key: string): string | undefined {
    return getEnv(key);
  }
  setEnv(key: string, value: string): void {
    setEnv(key, value);
  }
  deleteEnv(key: string): void {
    deleteEnv(key);
  }
  cwd(): string {
    return cwd();
  }
  chdir(directory: string): void {
    chdir(directory);
  }
  uptime(): number {
    return uptime();
  }
  hrtime(prev?: [number, number]): [number, number] {
    return hrtime(prev);
  }
  hrtimeBigInt(): bigint {
    return hrtimeBigInt();
  }
  memoryUsage(): MemoryUsage {
    return memoryUsage();
  }
  nextTick(cb: () => void): void {
    nextTick(cb);
  }
  exit(code?: number): void {
    exit(code);
  }
}

export default new ProcessModule();
