import * as _proc from "host:tsl_std_process";
import { Buffer } from "node:buffer";

export interface SpawnSyncOptions {
  cwd?: string;
  input?: string | Buffer;
  encoding?: string;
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

export function spawnSync(
  command: string,
  args?: string[],
  options?: SpawnSyncOptions
): SpawnSyncReturns {
  const argList: string[] = args !== undefined ? args : [];
  const cwd = options !== undefined && options.cwd !== undefined ? options.cwd : "";
  const stdin: u8[] = options !== undefined ? inputBytes(options.input) : [];
  const res = _proc.spawnSync(command, argList, cwd, stdin);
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
  const res = _proc.execShellSync(command, cwd, stdin);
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
  const res = await _proc.spawnAsync(file, argList, cwd, stdin);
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
  const res = await _proc.execShellAsync(command, cwd, stdin);
  const status = Number(res[0]);
  if (status !== 0) {
    throw new Error(`Command failed: ${command} (exit code ${status}): ${res[2]}`);
  }
  return { stdout: res[1], stderr: res[2] };
}

export default {
  spawnSync,
  execFileSync,
  execSync,
  execFile,
  exec,
};
