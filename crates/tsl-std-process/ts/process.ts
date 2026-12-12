/**
 * Current process state, environment, standard I/O, and timing utilities (`process`).
 *
 * Exposes Node.js-compatible process metadata (`argv`, `pid`, `platform`, `arch`,
 * `env`), working directory helpers, high-resolution timers, `stdout`/`stderr`
 * writers, `nextTick`, and `exit`.
 *
 * @module
 * @example
 * ```ts
 * import * as process from "process";
 *
 * console.log(process.cwd(), process.platform, process.pid);
 * ```
 */

import * as _proc from "native:process";
import { Buffer } from "buffer";

/** Version strings reported by {@link versions}. */
export interface ProcessVersions {
  /** Emulated Node.js compatibility version string. */
  node: string;
  /** `ts-lite` runtime version string. */
  tslite: string;
}

/** Snapshot of process memory consumption returned by {@link memoryUsage}, in bytes. */
export interface MemoryUsage {
  /** Resident Set Size: amount of memory occupied in main memory (RAM), in bytes. */
  rss: number;
  /** Total allocated virtual/heap memory size, in bytes. */
  heapTotal: number;
  /** Used memory size, in bytes. */
  heapUsed: number;
  /** Memory used by external native allocations, in bytes. */
  external: number;
  /** Memory allocated for `ArrayBuffer` and `Buffer` instances, in bytes. */
  arrayBuffers: number;
}

/** Minimal writable stream interface used for {@link stdout} and {@link stderr}. */
export interface ProcessWriteStream {
  /**
   * Writes a string or `Buffer` chunk to the output stream.
   *
   * @param chunk - UTF-8 string or `Buffer` to write.
   * @returns `true` if the write succeeded.
   */
  write(chunk: string | Buffer): boolean;
  /** Whether this stream is attached to an interactive TTY terminal. */
  isTTY: boolean;
}

/** Command-line arguments passed when the current process was launched. */
export const argv: string[] = _proc.argv();
/** Initial value of `argv[0]` passed at process startup (falls back to `"tsl"`). */
export const argv0: string = argv.length > 0 ? argv[0] : "tsl";
/** Absolute pathname of the executable that started the current process. */
export const execPath: string = _proc.execPath();
/** Numeric operating system process ID (PID) of the current process. */
export const pid: number = f64(_proc.pid());
/** Numeric operating system process ID of the parent process. */
export const ppid: number = f64(_proc.ppid());
/** Operating system platform identifier (e.g. `"linux"`, `"darwin"`, `"win32"`). */
export const platform: string = _proc.platform();
/** CPU architecture string for which the runtime was compiled (e.g. `"x64"`, `"arm64"`). */
export const arch: string = _proc.arch();
/** Emulated Node.js version string prefixed with `"v"`. */
export const version: string = "v22.12.0";
/** Version metadata for `ts-lite` and its Node.js compatibility layer. */
export const versions: ProcessVersions = {
  node: "22.12.0",
  tslite: "0.1.0",
};

/** Exit code to use when the process exits normally or via {@link exit} without an argument. */
export let exitCode: number = 0;

/** Snapshot object containing the current process environment variables. */
export const env: Record<string, string> = (() => {
  const pairs = _proc.envPairs();
  const out: Record<string, string> = {};
  for (let i = 0; i + 1 < pairs.length; i += 2) {
    out[pairs[i]] = pairs[i + 1];
  }
  return out;
})();

/**
 * Reads an environment variable directly from the host process environment.
 *
 * Unlike indexing the module-load {@link env} snapshot, `getEnv` queries the live
 * OS process environment.
 *
 * @param key - Environment variable name.
 * @returns The variable's string value, or `undefined` if not set.
 * @example
 * ```ts
 * import { getEnv } from "process";
 *
 * const mode = getEnv("NODE_ENV") ?? "development";
 * ```
 */
export function getEnv(key: string): string | undefined {
  const v = _proc.envGet(key);
  return v !== null ? v : undefined;
}

/**
 * Sets an environment variable in both {@link env} and the host process environment.
 *
 * Child processes spawned after calling `setEnv` will inherit the updated value.
 *
 * @param key - Environment variable name.
 * @param value - String value to assign.
 * @example
 * ```ts
 * import { setEnv, getEnv } from "process";
 *
 * setEnv("APP_DEBUG", "1");
 * console.log(getEnv("APP_DEBUG")); // "1"
 * ```
 */
export function setEnv(key: string, value: string): void {
  env[key] = value;
  _proc.envSet(key, value);
}

/**
 * Removes an environment variable from both {@link env} and the host process environment.
 *
 * @param key - Environment variable name to remove.
 * @example
 * ```ts
 * import { deleteEnv } from "process";
 *
 * deleteEnv("APP_DEBUG");
 * ```
 */
export function deleteEnv(key: string): void {
  delete env[key];
  _proc.envDelete(key);
}

/**
 * Returns the current working directory of the process.
 *
 * @returns Absolute path of the current working directory.
 * @example
 * ```ts
 * import { cwd } from "process";
 *
 * console.log(`Working directory: ${cwd()}`);
 * ```
 */
export function cwd(): string {
  return _proc.cwd();
}

/**
 * Changes the current working directory of the process.
 *
 * @param directory - Target directory path (absolute or relative to the current working directory).
 * @throws {Error} If the directory does not exist, is not a directory, or cannot be accessed.
 * @example
 * ```ts
 * import { cwd, chdir } from "process";
 *
 * const prev = cwd();
 * chdir("..");
 * chdir(prev);
 * ```
 */
export function chdir(directory: string): void {
  _proc.chdir(directory);
}

/**
 * Returns the number of seconds the current process has been running.
 *
 * @returns Process uptime in seconds (with fractional sub-second precision).
 * @example
 * ```ts
 * import { uptime } from "process";
 *
 * console.log(`Up for ${uptime().toFixed(2)}s`);
 * ```
 */
export function uptime(): number {
  return _proc.uptime();
}

/**
 * Returns the current high-resolution real time as a `[seconds, nanoseconds]` tuple.
 *
 * Uses a monotonic clock relative to an arbitrary past point in time. Pass a
 * previous tuple as `prev` to compute the elapsed `[seconds, nanoseconds]` delta
 * between two calls.
 *
 * @param prev - Optional previous `hrtime()` tuple to compute a diff relative to.
 * @returns A `[seconds, nanoseconds]` tuple where `0 <= nanoseconds < 1e9`.
 * @example
 * ```ts
 * import { hrtime } from "process";
 *
 * const start = hrtime();
 * // ... work ...
 * const [sec, ns] = hrtime(start);
 * console.log(`Elapsed: ${sec}s ${ns}ns`);
 * ```
 */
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

/**
 * Returns the current high-resolution monotonic timestamp in nanoseconds as a `bigint`.
 *
 * Preferred over {@link hrtime} for simple elapsed-time arithmetic using native
 * `bigint` subtraction.
 *
 * @returns Current monotonic timestamp in nanoseconds.
 * @example
 * ```ts
 * import { hrtimeBigInt } from "process";
 *
 * const start = hrtimeBigInt();
 * // ... work ...
 * const elapsedNs = hrtimeBigInt() - start;
 * console.log(`Elapsed: ${elapsedNs} ns`);
 * ```
 */
export function hrtimeBigInt(): bigint {
  return BigInt(Math.trunc(_proc.hrtimeNs()));
}

/**
 * Returns an object describing the memory usage of the current process in bytes.
 *
 * @returns A {@link MemoryUsage} snapshot containing `rss`, `heapTotal`, `heapUsed`, `external`, and `arrayBuffers`.
 * @example
 * ```ts
 * import { memoryUsage } from "process";
 *
 * const mem = memoryUsage();
 * console.log(`RSS: ${(mem.rss / 1024 / 1024).toFixed(1)} MB`);
 * ```
 */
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

/**
 * Schedules `callback` to run on the microtask queue before the next event-loop I/O turn.
 *
 * Useful for deferring work until after the current synchronous call stack unwinds
 * while still running ahead of timers and I/O callbacks.
 *
 * @param callback - Function to invoke on the next tick.
 * @example
 * ```ts
 * import { nextTick } from "process";
 *
 * console.log("1: sync");
 * nextTick(() => console.log("2: nextTick"));
 * console.log("1b: still sync");
 * ```
 */
export function nextTick(callback: () => void): void {
  Promise.resolve(undefined).then(() => {
    callback();
  });
}

/**
 * Standard output stream (`fd 1`) for the current process.
 *
 * Accepts UTF-8 strings or `Buffer` instances via `stdout.write(...)` without
 * appending a trailing newline automatically.
 *
 * @example
 * ```ts
 * import { stdout } from "process";
 *
 * stdout.write("progress: 100%\n");
 * ```
 */
export const stdout: ProcessWriteStream = {
  write(chunk: string | Buffer): boolean {
    const s = chunk instanceof Buffer ? chunk.toString("utf8") : chunk;
    return _proc.stdoutWrite(s);
  },
  isTTY: false,
};

/** Standard error stream (`fd 2`) for the current process. */
export const stderr: ProcessWriteStream = {
  write(chunk: string | Buffer): boolean {
    const s = chunk instanceof Buffer ? chunk.toString("utf8") : chunk;
    return _proc.stderrWrite(s);
  },
  isTTY: false,
};

/**
 * Error thrown by {@link exit} to terminate execution with a specific exit code.
 */
export class ProcessExitError extends Error {
  /** Exit status code requested by {@link exit}. */
  code: number;
  /**
   * Creates a new `ProcessExitError`.
   *
   * @param code - Numeric process exit status code.
   */
  constructor(code: number) {
    super(`process.exit(${code})`);
    this.name = "ProcessExitError";
    this.code = code;
  }
}

/**
 * Terminates execution by updating {@link exitCode} and throwing a {@link ProcessExitError}.
 *
 * If `code` is provided, it is truncated to an integer (`Math.trunc`) and stored in
 * {@link exitCode}; otherwise the existing value of {@link exitCode} (default `0`) is used.
 *
 * @param code - Optional exit status code (defaults to the current value of {@link exitCode}).
 * @throws {ProcessExitError} Always throws with the resolved integer exit code.
 * @example
 * ```ts
 * import { exit } from "process";
 *
 * if (!isValid) {
 *   exit(1);
 * }
 * ```
 */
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

/** Default export providing the `process` module singleton. */
export default new ProcessModule();
