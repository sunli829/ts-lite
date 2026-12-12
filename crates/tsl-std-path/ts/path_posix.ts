/**
 * POSIX-specific file path manipulation utilities (`tsl:path/posix`).
 *
 * Always uses forward slashes (`/`) as path separators and colons (`:`) as
 * path delimiters, regardless of the host operating system.
 *
 * @module
 * @example
 * ```ts
 * import * as path from "tsl:path/posix";
 *
 * const full = path.join("/usr", "local", "bin");
 * // "/usr/local/bin"
 * ```
 */

import { posix, ParsedPath, FormatInputPathObject } from "tsl:path";

/** POSIX path segment separator (`"/"`). */
export const sep: string = posix.sep;
/** POSIX path list delimiter (`":"`), used in environment variables such as `PATH`. */
export const delimiter: string = posix.delimiter;
/**
 * Determines whether a POSIX path is absolute (starts with `"/"`).
 *
 * @param p - Path string to inspect.
 * @returns `true` if `p` is an absolute POSIX path, otherwise `false`.
 */
export function isAbsolute(p: string): boolean {
  return posix.isAbsolute(p);
}
/**
 * Normalizes a POSIX path, resolving `"."` and `".."` segments and collapsing duplicate slashes.
 *
 * @param p - Path string to normalize.
 * @returns The normalized POSIX path, or `"."` if the input is empty.
 */
export function normalize(p: string): string {
  return posix.normalize(p);
}
/**
 * Joins path segments using `"/"` and normalizes the resulting POSIX path.
 *
 * @param paths - Path segments to join.
 * @returns The joined and normalized POSIX path, or `"."` if empty.
 * @example
 * ```ts
 * join("/foo", "bar", "baz/asdf", ".."); // "/foo/bar/baz"
 * ```
 */
export function join(...paths: string[]): string {
  return posix.join(...paths);
}
/**
 * Resolves a sequence of paths or path segments into an absolute POSIX path.
 *
 * @param paths - Path segments processed right-to-left until an absolute path is formed.
 * @returns The resolved absolute POSIX path.
 */
export function resolve(...paths: string[]): string {
  return posix.resolve(...paths);
}
/**
 * Returns the directory name of a POSIX path, omitting trailing slashes.
 *
 * @param p - Path string to inspect.
 * @returns The parent directory path, or `"."` if no directory component is present.
 */
export function dirname(p: string): string {
  return posix.dirname(p);
}
/**
 * Returns the last portion (file or directory name) of a POSIX path.
 *
 * @param p - Path string to inspect.
 * @param suffix - Optional trailing suffix (such as a file extension) to strip if matched.
 * @returns The final segment of `p`, with `suffix` removed when applicable.
 */
export function basename(p: string, suffix?: string): string {
  return posix.basename(p, suffix);
}
/**
 * Returns the extension of a POSIX path, from the last `"."` in the base name to the end.
 *
 * @param p - Path string to inspect.
 * @returns The file extension including the leading `"."`, or `""` if none exists.
 */
export function extname(p: string): string {
  return posix.extname(p);
}
/**
 * Parses a POSIX path string into its constituent components (`root`, `dir`, `base`, `ext`, `name`).
 *
 * @param p - Path string to parse.
 * @returns A {@link ParsedPath} object describing the path components.
 */
export function parse(p: string): ParsedPath {
  return posix.parse(p);
}
/**
 * Constructs a POSIX path string from a path component object.
 *
 * @param obj - Path components to format. `dir` takes precedence over `root`, and `base` over `name` + `ext`.
 * @returns The formatted POSIX path string.
 */
export function format(obj: FormatInputPathObject | ParsedPath): string {
  return posix.format(obj);
}
/**
 * Computes the relative POSIX path from `from` to `to` based on the current working directory.
 *
 * @param from - Starting path.
 * @param to - Target path.
 * @returns The relative path from `from` to `to`, or `""` if both resolve to the same path.
 */
export function relative(from: string, to: string): string {
  return posix.relative(from, to);
}
/**
 * Returns the POSIX path unchanged (no-op equivalent of Windows namespaced paths).
 *
 * @param p - Path string.
 * @returns `p` unmodified.
 */
export function toNamespacedPath(p: string): string {
  return posix.toNamespacedPath(p);
}

/** Default export providing the POSIX {@link PlatformPath} implementation. */
export default posix;
