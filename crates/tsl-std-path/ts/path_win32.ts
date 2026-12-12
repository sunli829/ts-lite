/**
 * Windows-specific file path manipulation utilities (`tsl:path/win32`).
 *
 * Always uses backslashes (`\`) as path separators and semicolons (`;`) as
 * path delimiters, handling Windows drive letters and UNC paths regardless of
 * the host operating system.
 *
 * @module
 * @example
 * ```ts
 * import * as path from "tsl:path/win32";
 *
 * const full = path.join("C:\\Users", "alice", "docs");
 * // "C:\\Users\\alice\\docs"
 * ```
 */

import { win32, ParsedPath, FormatInputPathObject } from "tsl:path";

/** Windows path segment separator (`"\\"`). */
export const sep: string = win32.sep;
/** Windows path list delimiter (`";"`), used in environment variables such as `PATH`. */
export const delimiter: string = win32.delimiter;
/**
 * Determines whether a Windows path is absolute (starts with a separator, UNC prefix, or drive root).
 *
 * @param p - Path string to inspect.
 * @returns `true` if `p` is an absolute Windows path, otherwise `false`.
 */
export function isAbsolute(p: string): boolean {
  return win32.isAbsolute(p);
}
/**
 * Normalizes a Windows path, converting forward slashes to backslashes and resolving `"."` and `".."` segments.
 *
 * @param p - Path string to normalize.
 * @returns The normalized Windows path, or `"."` if the input is empty.
 */
export function normalize(p: string): string {
  return win32.normalize(p);
}
/**
 * Joins path segments using `"\\"` and normalizes the resulting Windows path.
 *
 * @param paths - Path segments to join.
 * @returns The joined and normalized Windows path, or `"."` if empty.
 * @example
 * ```ts
 * join("C:\\foo", "bar", "baz\\asdf", ".."); // "C:\\foo\\bar\\baz"
 * ```
 */
export function join(...paths: string[]): string {
  return win32.join(...paths);
}
/**
 * Resolves a sequence of paths or path segments into an absolute Windows path.
 *
 * @param paths - Path segments processed right-to-left until a rooted path and device are determined.
 * @returns The resolved absolute Windows path.
 */
export function resolve(...paths: string[]): string {
  return win32.resolve(...paths);
}
/**
 * Returns the directory name of a Windows path, omitting trailing separators.
 *
 * @param p - Path string to inspect.
 * @returns The parent directory path, device root, or `"."` if none is present.
 */
export function dirname(p: string): string {
  return win32.dirname(p);
}
/**
 * Returns the last portion (file or directory name) of a Windows path.
 *
 * @param p - Path string to inspect.
 * @param suffix - Optional trailing suffix (such as a file extension) to strip if matched.
 * @returns The final segment of `p`, with `suffix` removed when applicable.
 */
export function basename(p: string, suffix?: string): string {
  return win32.basename(p, suffix);
}
/**
 * Returns the extension of a Windows path, from the last `"."` in the base name to the end.
 *
 * @param p - Path string to inspect.
 * @returns The file extension including the leading `"."`, or `""` if none exists.
 */
export function extname(p: string): string {
  return win32.extname(p);
}
/**
 * Parses a Windows path string into its constituent components (`root`, `dir`, `base`, `ext`, `name`).
 *
 * @param p - Path string to parse.
 * @returns A {@link ParsedPath} object describing the path components.
 */
export function parse(p: string): ParsedPath {
  return win32.parse(p);
}
/**
 * Constructs a Windows path string from a path component object.
 *
 * @param obj - Path components to format. `dir` takes precedence over `root`, and `base` over `name` + `ext`.
 * @returns The formatted Windows path string.
 */
export function format(obj: FormatInputPathObject | ParsedPath): string {
  return win32.format(obj);
}
/**
 * Computes the relative Windows path from `from` to `to` (case-insensitive on drive and path segments).
 *
 * @param from - Starting path.
 * @param to - Target path.
 * @returns The relative path from `from` to `to`, or `""` if both resolve to the same path.
 */
export function relative(from: string, to: string): string {
  return win32.relative(from, to);
}
/**
 * Converts a Windows path into an extended-length namespace-prefixed path (`\\?\...` or `\\?\UNC\...`).
 *
 * @param p - Windows path string to convert.
 * @returns The namespace-prefixed path, or `p` if empty or not a rooted drive/UNC path.
 */
export function toNamespacedPath(p: string): string {
  return win32.toNamespacedPath(p);
}

/** Default export providing the Windows {@link PlatformPath} implementation. */
export default win32;
