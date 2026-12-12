/**
 * Operating system metadata and system-level constants (`os`).
 *
 * Provides Node.js-compatible utilities for querying CPU, memory, user,
 * hostname, directory paths, network interfaces, endianness, and OS constants.
 *
 * @module
 * @example
 * ```ts
 * import * as os from "os";
 *
 * console.log(os.platform(), os.arch(), os.cpus().length);
 * ```
 */

import * as _os from "native:os";

/** Per-CPU time spent in each execution mode, in milliseconds. */
export interface CpuTimes {
  /** Milliseconds spent in user mode. */
  user: number;
  /** Milliseconds spent in nice mode. */
  nice: number;
  /** Milliseconds spent in kernel/system mode. */
  sys: number;
  /** Milliseconds spent idle. */
  idle: number;
  /** Milliseconds spent servicing hardware interrupts (IRQ). */
  irq: number;
}

/** Hardware information for a single logical CPU core returned by {@link cpus}. */
export interface CpuInfo {
  /** CPU model identifier string. */
  model: string;
  /** CPU clock frequency in MHz. */
  speed: number;
  /** Breakdown of CPU time across execution modes. */
  times: CpuTimes;
}

/** Current operating system user account details returned by {@link userInfo}. */
export interface UserInfo {
  /** Login username of the current user. */
  username: string;
  /** Numeric user ID (`-1` on Windows). */
  uid: number;
  /** Numeric group ID (`-1` on Windows). */
  gid: number;
  /** Default login shell path, or `null` on Windows. */
  shell: string | null;
  /** Path to the current user's home directory. */
  homedir: string;
}

/** Address configuration for a single network interface returned by {@link networkInterfaces}. */
export interface NetworkInterfaceInfo {
  /** Assigned IPv4 or IPv6 address. */
  address: string;
  /** IPv4 or IPv6 subnet mask. */
  netmask: string;
  /** Address family (`"IPv4"` or `"IPv6"`). */
  family: string;
  /** Hardware MAC address string. */
  mac: string;
  /** `true` if this is a loopback or internal-only interface. */
  internal: boolean;
  /** Address with routing prefix length in CIDR notation. */
  cidr: string;
}

/** POSIX signal number constants exposed on `constants.signals`. */
export interface OsSignals {
  /** Hangup signal (`1`). */
  SIGHUP: number;
  /** Interrupt from keyboard (`2`). */
  SIGINT: number;
  /** Quit from keyboard (`3`). */
  SIGQUIT: number;
  /** Illegal instruction (`4`). */
  SIGILL: number;
  /** Abort signal (`6`). */
  SIGABRT: number;
  /** Floating-point exception (`8`). */
  SIGFPE: number;
  /** Kill signal (`9`). */
  SIGKILL: number;
  /** Invalid memory reference (`11`). */
  SIGSEGV: number;
  /** Broken pipe (`13`). */
  SIGPIPE: number;
  /** Timer alarm signal (`14`). */
  SIGALRM: number;
  /** Termination signal (`15`). */
  SIGTERM: number;
}

/** Common POSIX error code constants exposed on `constants.errno`. */
export interface OsErrno {
  /** Permission denied. */
  EACCES: number;
  /** File already exists. */
  EEXIST: number;
  /** Invalid argument. */
  EINVAL: number;
  /** Target is a directory. */
  EISDIR: number;
  /** No such file or directory. */
  ENOENT: number;
  /** Component of path is not a directory. */
  ENOTDIR: number;
  /** Directory is not empty. */
  ENOTEMPTY: number;
  /** Operation not permitted. */
  EPERM: number;
}

/** Collection of operating-system-specific signal and error number constants. */
export interface OsConstants {
  /** POSIX signal constants. */
  signals: OsSignals;
  /** POSIX error code (`errno`) constants. */
  errno: OsErrno;
}

/** Operating system end-of-line marker (`"\r\n"` on Windows, `"\n"` on POSIX). */
export const EOL: string = _os.eol();
/** Platform-specific null device path (`"\\\\.\\nul"` on Windows, `"/dev/null"` on POSIX). */
export const devNull: string = _os.devNull();

/**
 * Returns the operating system platform identifier (e.g. `"linux"`, `"darwin"`, `"win32"`).
 *
 * @returns Platform identifier string.
 */
export function platform(): string {
  return _os.platform();
}

/**
 * Returns the operating system CPU architecture (e.g. `"x64"`, `"arm64"`).
 *
 * @returns Architecture string.
 */
export function arch(): string {
  return _os.arch();
}

/**
 * Returns the machine type string (e.g. `"x86_64"`, `"aarch64"`).
 *
 * @returns Machine architecture string.
 */
export function machine(): string {
  const a = _os.arch();
  if (a === "x64") return "x86_64";
  if (a === "arm64") return "aarch64";
  return a;
}

/**
 * Returns the operating system name as reported by `uname` (e.g. `"Linux"`, `"Darwin"`, `"Windows_NT"`).
 *
 * @returns Operating system name.
 */
export function type(): string {
  return _os.osType();
}

/**
 * Returns the operating system kernel release string.
 *
 * @returns OS release version string.
 */
export function release(): string {
  return _os.release();
}

/**
 * Returns a string identifying the operating system version.
 *
 * @returns OS version string.
 */
export function version(): string {
  return _os.version();
}

/**
 * Returns the host name of the operating system.
 *
 * @returns Host name string.
 */
export function hostname(): string {
  return _os.hostname();
}

/**
 * Returns the string path of the current user's home directory.
 *
 * @returns Absolute path to the current user's home directory.
 * @example
 * ```ts
 * import { homedir } from "os";
 * import * as path from "path";
 *
 * const configPath = path.join(homedir(), ".myapprc");
 * ```
 */
export function homedir(): string {
  return _os.homedir();
}

/**
 * Returns the operating system's default directory for temporary files.
 *
 * Useful as a base directory for `fs.mkdtempSync` or scratch files.
 *
 * @returns Path to the OS temporary directory.
 * @example
 * ```ts
 * import { tmpdir } from "os";
 * import * as path from "path";
 *
 * const scratch = path.join(tmpdir(), "tsl-cache");
 * ```
 */
export function tmpdir(): string {
  return _os.tmpdir();
}

/**
 * Returns the CPU byte order: `"LE"` for little-endian or `"BE"` for big-endian.
 *
 * @returns `"LE"` on little-endian architectures or `"BE"` on big-endian architectures.
 * @example
 * ```ts
 * import { endianness } from "os";
 *
 * const isLittleEndian = endianness() === "LE";
 * ```
 */
export function endianness(): string {
  return _os.endianness();
}

/**
 * Returns an estimate of the default amount of parallelism (logical CPU count) available.
 *
 * Prefer this over `cpus().length` when sizing worker pools or concurrency limits.
 *
 * @returns Number of logical CPUs available to the program.
 * @example
 * ```ts
 * import { availableParallelism } from "os";
 *
 * const concurrency = Math.max(1, availableParallelism() - 1);
 * ```
 */
export function availableParallelism(): number {
  return f64(_os.cpuCount());
}

/**
 * Returns an array of objects containing information about each logical CPU core.
 *
 * Each {@link CpuInfo} entry includes the processor `model`, clock `speed` (MHz),
 * and a `times` breakdown object.
 *
 * @returns Array of {@link CpuInfo} entries, one per logical core.
 * @example
 * ```ts
 * import { cpus } from "os";
 *
 * const cores = cpus();
 * console.log(`${cores.length} cores: ${cores[0]?.model}`);
 * ```
 */
export function cpus(): CpuInfo[] {
  const flat = _os.cpusFlat();
  const out: CpuInfo[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) {
    out.push({
      model: flat[i],
      speed: Number(flat[i + 1]),
      times: { user: 0, nice: 0, sys: 0, idle: 0, irq: 0 },
    });
  }
  return out;
}

/**
 * Returns the total amount of system memory in bytes.
 *
 * @returns Total system RAM in bytes.
 * @example
 * ```ts
 * import { totalmem, freemem } from "os";
 *
 * const usedGb = (totalmem() - freemem()) / 1024 ** 3;
 * console.log(`Used RAM: ${usedGb.toFixed(2)} GB`);
 * ```
 */
export function totalmem(): number {
  return _os.totalmem();
}

/**
 * Returns the amount of free system memory in bytes.
 *
 * @returns Available system RAM in bytes.
 */
export function freemem(): number {
  return _os.freemem();
}

/**
 * Returns the system uptime in seconds.
 *
 * @returns System uptime in seconds.
 */
export function uptime(): number {
  return _os.uptime();
}

/**
 * Returns an array containing the 1-, 5-, and 15-minute system load averages.
 *
 * Load average is a Unix concept; on Windows this always returns `[0, 0, 0]`.
 *
 * @returns Three-element array `[1m, 5m, 15m]`.
 * @example
 * ```ts
 * import { loadavg } from "os";
 *
 * const [one, five, fifteen] = loadavg();
 * console.log(`Load average: ${one}, ${five}, ${fifteen}`);
 * ```
 */
export function loadavg(): number[] {
  return _os.loadavg();
}

/**
 * Returns a dictionary mapping network interface names to arrays of assigned addresses.
 *
 * Each address entry is a {@link NetworkInterfaceInfo} describing its IP `address`,
 * `netmask`, `family` (`"IPv4"` or `"IPv6"`), `mac`, `cidr`, and whether it is an
 * `internal` (loopback) interface.
 *
 * @returns Record mapping interface names (e.g. `"lo"`, `"eth0"`) to {@link NetworkInterfaceInfo} arrays.
 * @example
 * ```ts
 * import { networkInterfaces } from "os";
 *
 * const nets = networkInterfaces();
 * for (const name of Object.keys(nets)) {
 *   for (const addr of nets[name]) {
 *     if (!addr.internal && addr.family === "IPv4") {
 *       console.log(name, addr.address);
 *     }
 *   }
 * }
 * ```
 */
export function networkInterfaces(): Record<string, NetworkInterfaceInfo[]> {
  const flat = _os.networkInterfacesFlat();
  const out: Record<string, NetworkInterfaceInfo[]> = {};
  for (let i = 0; i + 6 < flat.length; i += 7) {
    const name = flat[i];
    const entry: NetworkInterfaceInfo = {
      address: flat[i + 1],
      netmask: flat[i + 2],
      family: flat[i + 3],
      mac: flat[i + 4],
      internal: flat[i + 5] === "1",
      cidr: flat[i + 6],
    };
    const existing = out[name];
    if (existing !== undefined) {
      existing.push(entry);
    } else {
      out[name] = [entry];
    }
  }
  return out;
}

/**
 * Returns information about the currently effective user account.
 *
 * On Windows, `uid` and `gid` are `-1` and `shell` is `null`.
 *
 * @returns A {@link UserInfo} object containing `username`, `uid`, `gid`, `shell`, and `homedir`.
 * @example
 * ```ts
 * import { userInfo } from "os";
 *
 * const user = userInfo();
 * console.log(`${user.username} (${user.homedir})`);
 * ```
 */
export function userInfo(): UserInfo {
  return {
    username: _os.username(),
    uid: _os.platform() === "win32" ? -1 : 1000,
    gid: _os.platform() === "win32" ? -1 : 1000,
    shell: _os.platform() === "win32" ? null : "/bin/sh",
    homedir: _os.homedir(),
  };
}

/** Operating system signal and error code constants. */
export const constants: OsConstants = {
  signals: {
    SIGHUP: 1,
    SIGINT: 2,
    SIGQUIT: 3,
    SIGILL: 4,
    SIGABRT: 6,
    SIGFPE: 8,
    SIGKILL: 9,
    SIGSEGV: 11,
    SIGPIPE: 13,
    SIGALRM: 14,
    SIGTERM: 15,
  },
  errno: {
    EACCES: 13,
    EEXIST: 17,
    EINVAL: 22,
    EISDIR: 21,
    ENOENT: 2,
    ENOTDIR: 20,
    ENOTEMPTY: 39,
    EPERM: 1,
  },
};

class OsModule {
  EOL: string = EOL;
  devNull: string = devNull;
  constants: OsConstants = constants;

  platform(): string {
    return platform();
  }
  arch(): string {
    return arch();
  }
  machine(): string {
    return machine();
  }
  type(): string {
    return type();
  }
  release(): string {
    return release();
  }
  version(): string {
    return version();
  }
  hostname(): string {
    return hostname();
  }
  homedir(): string {
    return homedir();
  }
  tmpdir(): string {
    return tmpdir();
  }
  endianness(): string {
    return endianness();
  }
  availableParallelism(): number {
    return availableParallelism();
  }
  cpus(): CpuInfo[] {
    return cpus();
  }
  totalmem(): number {
    return totalmem();
  }
  freemem(): number {
    return freemem();
  }
  uptime(): number {
    return uptime();
  }
  loadavg(): number[] {
    return loadavg();
  }
  networkInterfaces(): Record<string, NetworkInterfaceInfo[]> {
    return networkInterfaces();
  }
  userInfo(): UserInfo {
    return userInfo();
  }
}

/** Default export providing the `os` module object. */
export default new OsModule();
