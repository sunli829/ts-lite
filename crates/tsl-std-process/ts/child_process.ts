/**
 * Subprocess spawning and command execution APIs (`child_process`).
 *
 * Supports streaming child processes via {@link spawn} and {@link ChildProcess},
 * as well as synchronous and promise-based command helpers (`spawnSync`,
 * `execFileSync`, `execSync`, `execFile`, `exec`).
 *
 * @module
 * @example
 * ```ts
 * import { execFile } from "child_process";
 *
 * const { stdout } = await execFile("echo", ["hello"]);
 * console.log(stdout.trim());
 * ```
 */

import * as _proc from "native:process";
import { Buffer } from "buffer";
import { EventEmitter } from "events";
import { Readable, Writable } from "stream";

/** Configuration options for {@link spawn}. */
export interface SpawnOptions {
  /** Working directory for the spawned child process. */
  cwd?: string;
  /** Additional or overriding environment variables for the child process. */
  env?: Record<string, string>;
  /** If `true`, executes the command inside a system shell. */
  shell?: boolean;
}

/** Configuration options for {@link spawnSync}, {@link execFileSync}, {@link execSync}, {@link execFile}, and {@link exec}. */
export interface SpawnSyncOptions {
  /** Working directory for the child process. */
  cwd?: string;
  /** Data to pass to the child process on standard input. */
  input?: string | Buffer;
  /** If set, returns `stdout`/`stderr` as decoded strings rather than `Buffer`s (for sync helpers). */
  encoding?: string;
  /** Additional or overriding environment variables for the child process. */
  env?: Record<string, string>;
}

/** Result object returned by {@link spawnSync}. */
export interface SpawnSyncReturns {
  /** Numeric exit status code of the child process. */
  status: number;
  /** Captured standard output (`string` if `encoding` was set, otherwise `Buffer`). */
  stdout: any;
  /** Captured standard error (`string` if `encoding` was set, otherwise `Buffer`). */
  stderr: any;
  /** Signal that terminated the process, or `null` if exited normally. */
  signal: string | null;
}

/** Result object resolved by {@link exec} and {@link execFile}. */
export interface ExecResult {
  /** Captured UTF-8 standard output of the command. */
  stdout: string;
  /** Captured UTF-8 standard error of the command. */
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

/**
 * Represents a spawned asynchronous child process with piped stdio streams.
 *
 * Emits `"spawn"`, `"exit"`, `"close"`, and `"error"` events.
 */
export class ChildProcess extends EventEmitter {
  /** Operating system process identifier (PID) of the child process. */
  pid: number;
  /** `true` once {@link kill} has been invoked on this child process. */
  killed: boolean = false;
  /** Numeric exit code once the process terminates, or `null` while still running. */
  exitCode: number | null = null;
  /** Writable stream connected to the child process's standard input. */
  stdin: Writable;
  /** Readable stream receiving chunks from the child process's standard output. */
  stdout: Readable;
  /** Readable stream receiving chunks from the child process's standard error. */
  stderr: Readable;
  _id: i32;
  _stdoutDone: boolean = false;
  _stderrDone: boolean = false;
  _exited: boolean = false;
  _closedEmitted: boolean = false;

  /**
   * Creates a `ChildProcess` handle wrapping a host child process identifier.
   *
   * @param id - Internal host handle ID.
   * @param pid - Operating system PID of the spawned process.
   */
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

  private async _pumpStdout(): Promise<void> {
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

  private async _pumpStderr(): Promise<void> {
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

  private async _awaitExit(): Promise<void> {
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

  private _maybeEmitClose(): void {
    if (!this._closedEmitted && this._exited && this._stdoutDone && this._stderrDone) {
      this._closedEmitted = true;
      this.emit("close", this.exitCode, null);
    }
  }

  /**
   * Requests termination of the child process and marks {@link killed} as `true`.
   *
   * @returns `true` if the termination signal was delivered successfully.
   */
  kill(): boolean {
    this.killed = true;
    return _proc.childKill(this._id);
  }
}

/**
 * Spawns a new child process asynchronously using `command` and optional `args`.
 *
 * @param command - Executable name or path (or shell command when `options.shell` is `true`).
 * @param args - Optional list of string arguments passed to the command.
 * @param options - Optional spawn configuration (`cwd`, `env`, `shell`).
 * @returns A {@link ChildProcess} instance with piped `stdin`, `stdout`, and `stderr`.
 * @example
 * ```ts
 * const child = spawn("echo", ["hello"]);
 * child.stdout.on("data", (chunk) => console.log(chunk.toString()));
 * ```
 */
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

/**
 * Spawns a child process synchronously and blocks until it exits.
 *
 * @param command - Executable name or path.
 * @param args - Optional list of string arguments.
 * @param options - Optional execution settings (`cwd`, `input`, `encoding`, `env`).
 * @returns A {@link SpawnSyncReturns} object containing exit `status`, `stdout`, `stderr`, and `signal`.
 */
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

/**
 * Synchronously runs an executable file directly (without a shell) and returns its stdout.
 *
 * @param file - Executable name or path.
 * @param args - Optional list of string arguments.
 * @param options - Optional execution settings (`cwd`, `input`, `encoding`, `env`).
 * @returns Captured `stdout` as a `string` (if `encoding` is specified) or a `Buffer`.
 * @throws {Error} If the child process exits with a non-zero status code.
 */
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

/**
 * Synchronously runs a command in the system shell and returns its stdout.
 *
 * @param command - Shell command string to execute.
 * @param options - Optional execution settings (`cwd`, `input`, `encoding`, `env`).
 * @returns Captured `stdout` as a `string` (if `encoding` is specified) or a `Buffer`.
 * @throws {Error} If the shell command exits with a non-zero status code.
 */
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

/**
 * Asynchronously runs an executable file directly (without a shell) and collects its output.
 *
 * @param file - Executable name or path.
 * @param args - Optional list of string arguments.
 * @param options - Optional execution settings (`cwd`, `input`, `env`).
 * @returns A promise resolving to an {@link ExecResult} with `stdout` and `stderr` strings.
 * @throws {Error} Rejects if the child process exits with a non-zero status code.
 */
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

/**
 * Asynchronously runs a command string in the system shell and collects its output.
 *
 * @param command - Shell command string to execute.
 * @param options - Optional execution settings (`cwd`, `input`, `env`).
 * @returns A promise resolving to an {@link ExecResult} with `stdout` and `stderr` strings.
 * @throws {Error} Rejects if the shell command exits with a non-zero status code.
 */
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

/** Default export exposing all `child_process` APIs on a single object. */
export default new ChildProcessModule();
