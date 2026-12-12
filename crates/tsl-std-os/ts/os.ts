import * as _os from "host:tsl_std_os";

export interface CpuTimes {
  user: number;
  nice: number;
  sys: number;
  idle: number;
  irq: number;
}

export interface CpuInfo {
  model: string;
  speed: number;
  times: CpuTimes;
}

export interface UserInfo {
  username: string;
  uid: number;
  gid: number;
  shell: string | null;
  homedir: string;
}

export interface NetworkInterfaceInfo {
  address: string;
  netmask: string;
  family: string;
  mac: string;
  internal: boolean;
  cidr: string;
}

export interface OsSignals {
  SIGHUP: number;
  SIGINT: number;
  SIGQUIT: number;
  SIGILL: number;
  SIGABRT: number;
  SIGFPE: number;
  SIGKILL: number;
  SIGSEGV: number;
  SIGPIPE: number;
  SIGALRM: number;
  SIGTERM: number;
}

export interface OsErrno {
  EACCES: number;
  EEXIST: number;
  EINVAL: number;
  EISDIR: number;
  ENOENT: number;
  ENOTDIR: number;
  ENOTEMPTY: number;
  EPERM: number;
}

export interface OsConstants {
  signals: OsSignals;
  errno: OsErrno;
}

export const EOL: string = _os.eol();
export const devNull: string = _os.devNull();

export function platform(): string {
  return _os.platform();
}

export function arch(): string {
  return _os.arch();
}

export function machine(): string {
  const a = _os.arch();
  if (a === "x64") return "x86_64";
  if (a === "arm64") return "aarch64";
  return a;
}

export function type(): string {
  return _os.osType();
}

export function release(): string {
  return _os.release();
}

export function version(): string {
  return _os.version();
}

export function hostname(): string {
  return _os.hostname();
}

export function homedir(): string {
  return _os.homedir();
}

export function tmpdir(): string {
  return _os.tmpdir();
}

export function endianness(): string {
  return _os.endianness();
}

export function availableParallelism(): number {
  return f64(_os.cpuCount());
}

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

export function totalmem(): number {
  return _os.totalmem();
}

export function freemem(): number {
  return _os.freemem();
}

export function uptime(): number {
  return _os.uptime();
}

export function loadavg(): number[] {
  return _os.loadavg();
}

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

export function userInfo(): UserInfo {
  return {
    username: _os.username(),
    uid: _os.platform() === "win32" ? -1 : 1000,
    gid: _os.platform() === "win32" ? -1 : 1000,
    shell: _os.platform() === "win32" ? null : "/bin/sh",
    homedir: _os.homedir(),
  };
}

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

export default new OsModule();
