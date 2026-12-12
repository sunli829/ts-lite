import * as _proc from "host:tsl_std_process";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import { Readable, Writable } from "node:stream";

export interface SpawnOptions {
  cwd?: string;
  env?: Record<string, string>;
  shell?: boolean;
}

export interface SpawnSyncOptions {
  cwd?: string;
  input?: string | Buffer;
  encoding?: string;
  env?: Record<string, string>;
}

export interface SpawnSyncReturns {
  status: number;
  stdout: any;
  stderr: any;
  signal: string | null;
}

export interface ExecResult {
  stdout: string;
  stderr: string;
}

function inputBytes(input?: string | Buffer): u8[] {
  if (input === undefined) return [];
  if (input instanceof Buffer) return input._bytes;
  return Buffer.from(input, "utf8")._bytes;
}

function encodeEnv(env?: Record<string, string>): string[] {
  if (env === undefined) return [];
  const ks = Object.keys(env);
  const out: string[] = [];
  for (let i = 0; i < ks.length; i++) {
    const v = env[ks[i]];
    if (v !== undefined) {
      out.push(ks[i]);
      out.push(v);
    }
  }
  return out;
}

class ChildStdinStream extends Writable {
  _childId: i32;

  constructor(childId: i32) {
    super();
    this._childId = childId;
  }

  _write(chunk: any, encoding: string, callback: (err?: Error | null) => void): void {
    const bytes =
      chunk instanceof Buffer
        ? chunk._bytes
        : Buffer.from(String(chunk), encoding !== "" ? encoding : "utf8")._bytes;
    _proc
      .childWriteStdin(this._childId, bytes)
      .then(() => {
        callback(null);
      })
      .catch((e: Error) => {
        callback(e);
      });
  }

  _final(callback: (err?: Error | null) => void): void {
    _proc
      .childEndStdin(this._childId)
      .then(() => {
        callback(null);
      })
      .catch((e: Error) => {
        callback(e);
      });
  }
}

export class ChildProcess extends EventEmitter {
  pid: number;
  killed: boolean = false;
  exitCode: number | null = null;
  stdin: Writable;
  stdout: Readable;
  stderr: Readable;
  _id: i32;
  _stdoutDone: boolean = false;
  _stderrDone: boolean = false;
  _exited: boolean = false;
  _closedEmitted: boolean = false;

  constructor(id: i32, pid: number) {
    super();
    this._id = id;
    this.pid = pid;
    this.stdin = new ChildStdinStream(id);
    this.stdout = new Readable();
    this.stderr = new Readable();
    Promise.resolve(undefined).then(() => {
      this.emit("spawn");
    });
    this._pumpStdout();
    this._pumpStderr();
    this._awaitExit();
  }

  async _pumpStdout(): Promise<void> {
    try {
      while (true) {
        const bytes = await _proc.childReadStdout(this._id);
        if (bytes.length === 0) break;
        this.stdout.push(new Buffer(bytes));
      }
    } catch (_e) {}
    this.stdout.push(null);
    this._stdoutDone = true;
    this._maybeEmitClose();
  }

  async _pumpStderr(): Promise<void> {
    try {
      while (true) {
        const bytes = await _proc.childReadStderr(this._id);
        if (bytes.length === 0) break;
        this.stderr.push(new Buffer(bytes));
      }
    } catch (_e) {}
    this.stderr.push(null);
    this._stderrDone = true;
    this._maybeEmitClose();
  }

  async _awaitExit(): Promise<void> {
    try {
      const code = await _proc.childWait(this._id);
      this.exitCode = f64(code);
      this._exited = true;
      this.emit("exit", this.exitCode, null);
      this._maybeEmitClose();
    } catch (e) {
      this.emit("error", e);
    }
  }

  _maybeEmitClose(): void {
    if (!this._closedEmitted && this._exited && this._stdoutDone && this._stderrDone) {
      this._closedEmitted = true;
      this.emit("close", this.exitCode, null);
    }
  }

  kill(): boolean {
    this.killed = true;
    return _proc.childKill(this._id);
  }
}

export function spawn(
  command: string,
  args?: string[],
  options?: SpawnOptions
): ChildProcess {
  const argList: string[] = args !== undefined ? args : [];
  const cwd = options !== undefined && options.cwd !== undefined ? options.cwd : "";
  const shell = options !== undefined && options.shell === true;
  const envPairs: string[] = options !== undefined ? encodeEnv(options.env) : [];
  const res = _proc.childSpawn(command, argList, cwd, shell, envPairs);
  return new ChildProcess(res[0], f64(res[1]));
}

export function spawnSync(
  command: string,
  args?: string[],
  options?: SpawnSyncOptions
): SpawnSyncReturns {
  const argList: string[] = args !== undefined ? args : [];
  const cwd = options !== undefined && options.cwd !== undefined ? options.cwd : "";
  const stdin: u8[] = options !== undefined ? inputBytes(options.input) : [];
  const envPairs: string[] = options !== undefined ? encodeEnv(options.env) : [];
  const res = _proc.spawnSync(command, argList, cwd, stdin, envPairs);
  const status = Number(res[0]);
  const enc = options !== undefined && options.encoding !== undefined ? options.encoding : null;
  const stdout: any = enc !== null ? res[1] : Buffer.from(res[1], "utf8");
  const stderr: any = enc !== null ? res[2] : Buffer.from(res[2], "utf8");
  return { status, stdout, stderr, signal: null };
}

export function execFileSync(
  file: string,
  args?: string[],
  options?: SpawnSyncOptions
): any {
  const r = spawnSync(file, args, options);
  if (r.status !== 0) {
    throw new Error(`Command failed: ${file} (exit code ${r.status}): ${String(r.stderr)}`);
  }
  return r.stdout;
}

export function execSync(command: string, options?: SpawnSyncOptions): any {
  const cwd = options !== undefined && options.cwd !== undefined ? options.cwd : "";
  const stdin: u8[] = options !== undefined ? inputBytes(options.input) : [];
  const envPairs: string[] = options !== undefined ? encodeEnv(options.env) : [];
  const res = _proc.execShellSync(command, cwd, stdin, envPairs);
  const status = Number(res[0]);
  if (status !== 0) {
    throw new Error(`Command failed: ${command} (exit code ${status}): ${res[2]}`);
  }
  const enc = options !== undefined && options.encoding !== undefined ? options.encoding : null;
  return enc !== null ? res[1] : Buffer.from(res[1], "utf8");
}

export async function execFile(
  file: string,
  args?: string[],
  options?: SpawnSyncOptions
): Promise<ExecResult> {
  const argList: string[] = args !== undefined ? args : [];
  const cwd = options !== undefined && options.cwd !== undefined ? options.cwd : "";
  const stdin: u8[] = options !== undefined ? inputBytes(options.input) : [];
  const envPairs: string[] = options !== undefined ? encodeEnv(options.env) : [];
  const res = await _proc.spawnAsync(file, argList, cwd, stdin, envPairs);
  const status = Number(res[0]);
  if (status !== 0) {
    throw new Error(`Command failed: ${file} (exit code ${status}): ${res[2]}`);
  }
  return { stdout: res[1], stderr: res[2] };
}

export async function exec(
  command: string,
  options?: SpawnSyncOptions
): Promise<ExecResult> {
  const cwd = options !== undefined && options.cwd !== undefined ? options.cwd : "";
  const stdin: u8[] = options !== undefined ? inputBytes(options.input) : [];
  const envPairs: string[] = options !== undefined ? encodeEnv(options.env) : [];
  const res = await _proc.execShellAsync(command, cwd, stdin, envPairs);
  const status = Number(res[0]);
  if (status !== 0) {
    throw new Error(`Command failed: ${command} (exit code ${status}): ${res[2]}`);
  }
  return { stdout: res[1], stderr: res[2] };
}

class ChildProcessModule {
  ChildProcess = ChildProcess;
  spawn(command: string, args?: string[], options?: SpawnOptions): ChildProcess {
    return spawn(command, args, options);
  }
  spawnSync(command: string, args?: string[], options?: SpawnSyncOptions): SpawnSyncReturns {
    return spawnSync(command, args, options);
  }
  execFileSync(file: string, args?: string[], options?: SpawnSyncOptions): any {
    return execFileSync(file, args, options);
  }
  execSync(command: string, options?: SpawnSyncOptions): any {
    return execSync(command, options);
  }
  execFile(file: string, args?: string[], options?: SpawnSyncOptions): Promise<ExecResult> {
    return execFile(file, args, options);
  }
  exec(command: string, options?: SpawnSyncOptions): Promise<ExecResult> {
    return exec(command, options);
  }
}

export default new ChildProcessModule();
