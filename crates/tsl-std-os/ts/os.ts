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
  return `${_os.osType()} ${_os.release()}`;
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
  const n = f64(_os.cpuCount());
  const out: CpuInfo[] = [];
  for (let i = 0; i < n; i++) {
    out.push({
      model: "CPU",
      speed: 2400,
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
  return [0, 0, 0];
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

export const constants = {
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

export default {
  EOL,
  devNull,
  platform,
  arch,
  machine,
  type,
  release,
  version,
  hostname,
  homedir,
  tmpdir,
  endianness,
  availableParallelism,
  cpus,
  totalmem,
  freemem,
  uptime,
  loadavg,
  userInfo,
  constants,
};
