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

/** {@link SpawnSyncOptions} with an `encoding`: the output is a decoded `string`. */
export interface ExecSyncOptionsWithStringEncoding {
  /** Working directory for the child process. */
  cwd?: string;
  /** Data to pass to the child process on standard input. */
  input?: string | Buffer;
  /** Encoding of `stdout` / `stderr`. */
  encoding: string;
  /** Additional or overriding environment variables for the child process. */
  env?: Record<string, string>;
}

/** {@link SpawnSyncOptions} without an `encoding`: the output is a `Buffer`. */
export interface ExecSyncOptionsWithBufferEncoding {
  /** Working directory for the child process. */
  cwd?: string;
  /** Data to pass to the child process on standard input. */
  input?: string | Buffer;
  /** Must be absent. */
  encoding?: undefined;
  /** Additional or overriding environment variables for the child process. */
  env?: Record<string, string>;
}

/** Result object returned by {@link spawnSync}. */
export interface SpawnSyncReturns {
  /** Numeric exit status code of the child process. */
  status: number;
  /** Captured standard output (`string` if `encoding` was set, otherwise `Buffer`). */
  stdout: string | Buffer;
  /** Captured standard error (`string` if `encoding` was set, otherwise `Buffer`). */
  stderr: string | Buffer;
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
  if (input instanceof Buffer) return input._raw();
  return Buffer.from(input, "utf8")._raw();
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
  _childId: number;

  constructor(childId: number) {
    super();
    this._childId = childId;
  }

  _write(chunk: unknown, encoding: string, callback: (err?: Error | null) => void): void {
    const bytes =
      chunk instanceof Buffer
        ? chunk._raw()
        : Buffer.from(String(chunk), encoding !== "" ? encoding : "utf8")._raw();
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
 * Represents a spawned asynchronous child process with piped `stdin`, `stdout`, and `stderr` streams.
 *
 * Emits lifecycle events in order:
 * - `"spawn"` — once the child process has started.
 * - `"exit"` `(code, signal)` — as soon as the process terminates (stdio streams may still be draining).
 * - `"close"` `(code, signal)` — after the process exits and both `stdout` and `stderr` have ended.
 * - `"error"` `(err)` — if waiting on the child process fails.
 *
 * @example
 * ```ts
 * import { spawn } from "child_process";
 *
 * const child = spawn("cat");
 * child.stdout.on("data", (chunk) => console.log(chunk.toString()));
 * child.on("close", (code) => console.log("exited with", code));
 * child.stdin.write("hello\n");
 * child.stdin.end();
 * ```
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
  _id: number;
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
  constructor(id: number, pid: number) {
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
   * @returns `true` if the termination request was delivered to the OS process.
   * @example
   * ```ts
   * import { spawn } from "child_process";
   *
   * const child = spawn("sleep", ["60"]);
   * child.kill();
   * ```
   */
  kill(): boolean {
    this.killed = true;
    return _proc.childKill(this._id);
  }
}

/**
 * Spawns a new child process asynchronously using `command` and optional `args`.
 *
 * By default, executes `command` directly without invoking a shell, avoiding shell
 * injection risks. Set `options.shell` to `true` when shell features such as pipes,
 * globs, or built-ins are needed. All three stdio streams (`stdin`, `stdout`, `stderr`)
 * are piped to the returned {@link ChildProcess}.
 *
 * @param command - Executable name or path (or shell command string when `options.shell` is `true`).
 * @param args - Optional list of string arguments passed to the executable (defaults to `[]`).
 * @param options - Optional spawn configuration (`cwd`, `env`, `shell`).
 * @returns A {@link ChildProcess} instance with piped `stdin`, `stdout`, and `stderr`.
 * @throws {Error} If the OS fails to spawn the executable (e.g. executable not found).
 * @example
 * ```ts
 * import { spawn } from "child_process";
 *
 * const child = spawn("echo", ["hello", "world"]);
 * let output = "";
 * child.stdout.on("data", (chunk) => {
 *   output += chunk.toString("utf8");
 * });
 * child.on("close", (code) => {
 *   console.log(`exit=${code}, stdout=${output.trim()}`);
 * });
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
 * Unlike {@link execFileSync} and {@link execSync}, a non-zero exit status does **not**
 * throw; instead, inspect `result.status`. When `options.encoding` is omitted, `stdout`
 * and `stderr` are returned as `Buffer` instances; when specified (e.g. `"utf8"`), they
 * are returned as decoded strings.
 *
 * @param command - Executable name or path (executed directly without a shell).
 * @param args - Optional list of string arguments (defaults to `[]`).
 * @param options - Optional execution settings (`cwd`, `input`, `encoding`, `env`).
 * @returns A {@link SpawnSyncReturns} object containing exit `status`, `stdout`, `stderr`, and `signal`.
 * @example
 * ```ts
 * import { spawnSync } from "child_process";
 *
 * const res = spawnSync("echo", ["hello"], { encoding: "utf8" });
 * console.log(res.status, res.stdout.trim());
 * ```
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
  const stdout: string | Buffer = enc !== null ? res[1] : Buffer.from(res[1], "utf8");
  const stderr: string | Buffer = enc !== null ? res[2] : Buffer.from(res[2], "utf8");
  return { status, stdout, stderr, signal: null };
}

/**
 * Synchronously runs an executable file directly (without a shell) and returns its `stdout`.
 *
 * Safer and faster than {@link execSync} when executing a known binary with discrete
 * arguments. Returns a `Buffer` by default, or a decoded string when `options.encoding`
 * is provided.
 *
 * @param file - Executable name or path.
 * @param args - Optional list of string arguments (defaults to `[]`).
 * @param options - Optional execution settings (`cwd`, `input`, `encoding`, `env`).
 * @returns Captured `stdout` as a `string` (if `options.encoding` is set) or a `Buffer`.
 * @throws {Error} If the child process exits with a non-zero status code or fails to launch.
 * @example
 * ```ts
 * import { execFileSync } from "child_process";
 *
 * const out = execFileSync("git", ["rev-parse", "--short", "HEAD"], {
 *   encoding: "utf8",
 * });
 * console.log(out.trim());
 * ```
 */
export function execFileSync(
  file: string,
  args?: string[],
  options?: ExecSyncOptionsWithBufferEncoding
): Buffer;
export function execFileSync(
  file: string,
  args: string[] | undefined,
  options: ExecSyncOptionsWithStringEncoding
): string;
export function execFileSync(file: string, args?: string[], options?: SpawnSyncOptions): string | Buffer;
export function execFileSync(
  file: string,
  args?: string[],
  options?: SpawnSyncOptions
): string | Buffer {
  const r = spawnSync(file, args, options);
  if (r.status !== 0) {
    throw new Error(`Command failed: ${file} (exit code ${r.status}): ${String(r.stderr)}`);
  }
  return r.stdout;
}

/**
 * Synchronously runs a command in the system shell and returns its `stdout`.
 *
 * Supports shell syntax such as pipelines, redirections, and environment variable
 * expansion. Avoid interpolating untrusted input into `command`; prefer
 * {@link execFileSync} with an argument array instead. Returns a `Buffer` by default,
 * or a decoded string when `options.encoding` is provided.
 *
 * @param command - Shell command string to execute.
 * @param options - Optional execution settings (`cwd`, `input`, `encoding`, `env`).
 * @returns Captured `stdout` as a `string` (if `options.encoding` is set) or a `Buffer`.
 * @throws {Error} If the shell command exits with a non-zero status code.
 * @example
 * ```ts
 * import { execSync } from "child_process";
 *
 * const text = execSync("echo hello from shell", { encoding: "utf8" });
 * console.log(text.trim());
 * ```
 */
export function execSync(command: string, options?: ExecSyncOptionsWithBufferEncoding): Buffer;
export function execSync(command: string, options: ExecSyncOptionsWithStringEncoding): string;
export function execSync(command: string, options?: SpawnSyncOptions): string | Buffer;
export function execSync(command: string, options?: SpawnSyncOptions): string | Buffer {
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
 * Buffers both `stdout` and `stderr` as UTF-8 strings until the process terminates.
 * For large or streaming outputs, prefer {@link spawn}.
 *
 * @param file - Executable name or path.
 * @param args - Optional list of string arguments (defaults to `[]`).
 * @param options - Optional execution settings (`cwd`, `input`, `env`).
 * @returns A promise resolving to an {@link ExecResult} containing UTF-8 `stdout` and `stderr`.
 * @throws {Error} Rejects if the child process exits with a non-zero status code or fails to launch.
 * @example
 * ```ts
 * import { execFile } from "child_process";
 *
 * const { stdout, stderr } = await execFile("echo", ["hello"], {
 *   env: { GREETING: "hi" },
 * });
 * console.log(stdout.trim(), stderr);
 * ```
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
 * Supports shell features such as pipes and redirects. Buffers all `stdout` and `stderr`
 * as UTF-8 strings until completion. Avoid passing untrusted input into `command`;
 * prefer {@link execFile} when shell interpretation is not required.
 *
 * @param command - Shell command string to execute.
 * @param options - Optional execution settings (`cwd`, `input`, `env`).
 * @returns A promise resolving to an {@link ExecResult} containing UTF-8 `stdout` and `stderr`.
 * @throws {Error} Rejects if the shell command exits with a non-zero status code.
 * @example
 * ```ts
 * import { exec } from "child_process";
 *
 * const { stdout } = await exec("echo hello | tr a-z A-Z");
 * console.log(stdout.trim()); // "HELLO"
 * ```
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
  execFileSync(file: string, args?: string[], options?: ExecSyncOptionsWithBufferEncoding): Buffer;
  execFileSync(
    file: string,
    args: string[] | undefined,
    options: ExecSyncOptionsWithStringEncoding
  ): string;
  execFileSync(file: string, args?: string[], options?: SpawnSyncOptions): string | Buffer;
  execFileSync(file: string, args?: string[], options?: SpawnSyncOptions): string | Buffer {
    return execFileSync(file, args, options);
  }
  execSync(command: string, options?: ExecSyncOptionsWithBufferEncoding): Buffer;
  execSync(command: string, options: ExecSyncOptionsWithStringEncoding): string;
  execSync(command: string, options?: SpawnSyncOptions): string | Buffer;
  execSync(command: string, options?: SpawnSyncOptions): string | Buffer {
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
