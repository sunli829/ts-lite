/**
 * Node.js-compatible operating system, filesystem, and cryptographic constants.
 *
 * Exposes POSIX signal numbers (`SIG*`), `errno` error codes (`E*`), file access
 * flags (`F_OK`, `R_OK`, `W_OK`, `X_OK`), file open flags (`O_*`), file mode
 * masks (`S_IF*`), file copy flags (`COPYFILE_*`), and RSA padding constants
 * (`RSA_*`).
 *
 * Flags within the same category (such as `O_*` open flags or `R_OK | W_OK`
 * access flags) can be combined with the bitwise OR operator (`|`).
 *
 * @example
 * ```ts
 * import {
 *   O_WRONLY,
 *   O_CREAT,
 *   O_TRUNC,
 *   R_OK,
 *   W_OK,
 *   S_IFMT,
 *   S_IFREG,
 * } from "constants";
 *
 * // Combine open flags for creating or truncating a file for writing:
 * const openFlags = O_WRONLY | O_CREAT | O_TRUNC;
 * // Combine access flags to test read and write permissions:
 * const accessMode = R_OK | W_OK;
 * // Extract the file type bits from a stat mode:
 * const isRegular = (0o100644 & S_IFMT) === S_IFREG; // true
 * ```
 *
 * @module
 */

/** Hangup detected on controlling terminal or death of controlling process (1). */
export const SIGHUP: number = 1;
/** Interrupt signal from keyboard, typically Ctrl+C (2). */
export const SIGINT: number = 2;
/** Quit signal from keyboard (3). */
export const SIGQUIT: number = 3;
/** Illegal instruction signal (4). */
export const SIGILL: number = 4;
/** Abort signal from `abort()` (6). */
export const SIGABRT: number = 6;
/** Floating-point exception signal (8). */
export const SIGFPE: number = 8;
/** Forced termination signal that cannot be caught or ignored (9). */
export const SIGKILL: number = 9;
/** Invalid memory reference (segmentation fault) signal (11). */
export const SIGSEGV: number = 11;
/** Broken pipe signal when writing to a pipe with no readers (13). */
export const SIGPIPE: number = 13;
/** Timer signal from `alarm()` (14). */
export const SIGALRM: number = 14;
/** Termination signal requesting graceful shutdown (15). */
export const SIGTERM: number = 15;

/** POSIX error code: operation not permitted (1). */
export const EPERM: number = 1;
/** POSIX error code: no such file or directory (2). */
export const ENOENT: number = 2;
/** POSIX error code: permission denied (13). */
export const EACCES: number = 13;
/** POSIX error code: file already exists (17). */
export const EEXIST: number = 17;
/** POSIX error code: path component is not a directory (20). */
export const ENOTDIR: number = 20;
/** POSIX error code: path is a directory (21). */
export const EISDIR: number = 21;
/** POSIX error code: invalid argument (22). */
export const EINVAL: number = 22;
/** POSIX error code: directory not empty (39). */
export const ENOTEMPTY: number = 39;

/** File access flag: test for existence of the file (0). */
export const F_OK: number = 0;
/** File access flag: test for read permission (4). */
export const R_OK: number = 4;
/** File access flag: test for write permission (2). */
export const W_OK: number = 2;
/** File access flag: test for execute/search permission (1). */
export const X_OK: number = 1;
/** File open flag: open for reading only (0). */
export const O_RDONLY: number = 0;
/** File open flag: open for writing only (1). */
export const O_WRONLY: number = 1;
/** File open flag: open for both reading and writing (2). */
export const O_RDWR: number = 2;
/** File open flag: create file if it does not already exist (64). */
export const O_CREAT: number = 64;
/** File open flag: truncate file to zero length if it already exists (512). */
export const O_TRUNC: number = 512;
/** File open flag: append data to the end of the file on each write (1024). */
export const O_APPEND: number = 1024;
/**
 * File mode bitmask for extracting the file type field (`0o170000`).
 *
 * Mask a `stat.mode` value with `S_IFMT` and compare against {@link S_IFREG},
 * {@link S_IFDIR}, or {@link S_IFLNK} to determine the entry type.
 *
 * @example
 * ```ts
 * import { S_IFMT, S_IFDIR } from "constants";
 *
 * const isDir = (0o040755 & S_IFMT) === S_IFDIR; // true
 * ```
 */
export const S_IFMT: number = 0o170000;
/** File mode type constant for a regular file (`0o100000`). */
export const S_IFREG: number = 0o100000;
/** File mode type constant for a directory (`0o040000`). */
export const S_IFDIR: number = 0o040000;
/** File mode type constant for a symbolic link (`0o120000`). */
export const S_IFLNK: number = 0o120000;
/**
 * Copy flag: fail if the destination file already exists (1).
 *
 * Pass to `fs.copyFileSync` to prevent accidentally overwriting existing files.
 *
 * @example
 * ```ts
 * import { COPYFILE_EXCL } from "constants";
 *
 * const mode = COPYFILE_EXCL;
 * ```
 */
export const COPYFILE_EXCL: number = 1;
/** Copy flag: attempt a copy-on-write reflink, falling back to a normal copy if unsupported (2). */
export const COPYFILE_FICLONE: number = 2;
/** Copy flag: require a copy-on-write reflink and fail if unsupported (4). */
export const COPYFILE_FICLONE_FORCE: number = 4;

/** RSA padding mode: PKCS#1 v1.5 padding (1). */
export const RSA_PKCS1_PADDING: number = 1;
/** RSA padding mode: no padding (3). */
export const RSA_NO_PADDING: number = 3;
/** RSA padding mode: PKCS#1 OAEP padding (4). */
export const RSA_PKCS1_OAEP_PADDING: number = 4;
/** RSA padding mode: PKCS#1 PSS padding (6). */
export const RSA_PKCS1_PSS_PADDING: number = 6;

/** Default export containing all POSIX signal, errno, filesystem, and RSA padding constants. */
export default {
  SIGHUP,
  SIGINT,
  SIGQUIT,
  SIGILL,
  SIGABRT,
  SIGFPE,
  SIGKILL,
  SIGSEGV,
  SIGPIPE,
  SIGALRM,
  SIGTERM,
  EPERM,
  ENOENT,
  EACCES,
  EEXIST,
  ENOTDIR,
  EISDIR,
  EINVAL,
  ENOTEMPTY,
  F_OK,
  R_OK,
  W_OK,
  X_OK,
  O_RDONLY,
  O_WRONLY,
  O_RDWR,
  O_CREAT,
  O_TRUNC,
  O_APPEND,
  S_IFMT,
  S_IFREG,
  S_IFDIR,
  S_IFLNK,
  COPYFILE_EXCL,
  COPYFILE_FICLONE,
  COPYFILE_FICLONE_FORCE,
  RSA_PKCS1_PADDING,
  RSA_NO_PADDING,
  RSA_PKCS1_OAEP_PADDING,
  RSA_PKCS1_PSS_PADDING,
};
