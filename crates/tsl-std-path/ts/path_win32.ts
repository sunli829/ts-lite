/**
 * Windows-specific file path manipulation utilities (`path/win32`).
 *
 * Always uses backslashes (`\`) as path separators and semicolons (`;`) as
 * path delimiters, handling Windows drive letters and UNC paths regardless of
 * the host operating system.
 *
 * @module
 * @example
 * ```ts
 * import * as path from "path/win32";
 *
 * const full = path.join("C:\\Users", "alice", "docs");
 * // "C:\\Users\\alice\\docs"
 * ```
 */

import { win32, ParsedPath, FormatInputPathObject } from "path";

/** Windows path segment separator (`"\\"`). */
export const sep: string = win32.sep;
/** Windows path list delimiter (`";"`), used in environment variables such as `PATH`. */
export const delimiter: string = win32.delimiter;
/**
 * Determines whether a Windows path is absolute (starts with a separator, UNC prefix, or drive root).
 *
 * Note that drive-relative paths such as `"C:foo"` (without a slash after `":"`) are **not** absolute.
 *
 * @param p - Path string to inspect.
 * @returns `true` if `p` is an absolute Windows path, otherwise `false`.
 * @example
 * ```ts
 * import { isAbsolute } from "path/win32";
 *
 * isAbsolute("C:\\Users\\alice"); // true
 * isAbsolute("\\\\server\\share"); // true
 * isAbsolute("C:relative");        // false
 * ```
 */
export function isAbsolute(p: string): boolean {
  return win32.isAbsolute(p);
}
/**
 * Normalizes a Windows path, converting forward slashes to backslashes and resolving `"."` and `".."` segments.
 *
 * Preserves drive letters, UNC device prefixes, and trailing separators.
 *
 * @param p - Path string to normalize.
 * @returns The normalized Windows path, or `"."` if the input is empty.
 * @example
 * ```ts
 * import { normalize } from "path/win32";
 *
 * normalize("C:/temp//foo/../bar/"); // "C:\\temp\\bar\\"
 * ```
 */
export function normalize(p: string): string {
  return win32.normalize(p);
}
/**
 * Joins path segments using `"\\"` and normalizes the resulting Windows path.
 *
 * Empty segments are ignored; returns `"."` if no non-empty segments are provided.
 *
 * @param paths - Path segments to join.
 * @returns The joined and normalized Windows path, or `"."` if empty.
 * @example
 * ```ts
 * import { join } from "path/win32";
 *
 * join("C:\\foo", "bar", "baz\\asdf", ".."); // "C:\\foo\\bar\\baz"
 * ```
 */
export function join(...paths: string[]): string {
  return win32.join(...paths);
}
/**
 * Resolves a sequence of paths or path segments into an absolute Windows path.
 *
 * Segments are processed right-to-left until both a rooted path and a drive/UNC device
 * are resolved, falling back to the current working directory if necessary.
 *
 * @param paths - Path segments processed right-to-left until a rooted path and device are determined.
 * @returns The resolved absolute Windows path.
 * @example
 * ```ts
 * import { resolve } from "path/win32";
 *
 * resolve("C:\\Users\\alice", "..\\bob", "docs"); // "C:\\Users\\bob\\docs"
 * ```
 */
export function resolve(...paths: string[]): string {
  return win32.resolve(...paths);
}
/**
 * Returns the directory name of a Windows path, omitting trailing separators.
 *
 * Accepts both `"\\"` and `"/"` separators and preserves drive/UNC prefixes.
 *
 * @param p - Path string to inspect.
 * @returns The parent directory path, device root, or `"."` if none is present.
 * @example
 * ```ts
 * import { dirname } from "path/win32";
 *
 * dirname("C:\\Users\\alice\\file.txt"); // "C:\\Users\\alice"
 * ```
 */
export function dirname(p: string): string {
  return win32.dirname(p);
}
/**
 * Returns the last portion (file or directory name) of a Windows path.
 *
 * Recognizes both `"\\"` and `"/"` separators and strips trailing separators.
 * When `suffix` is supplied and matches the end of the base name, it is stripped.
 *
 * @param p - Path string to inspect.
 * @param suffix - Optional trailing suffix (such as a file extension) to strip if matched.
 * @returns The final segment of `p`, with `suffix` removed when applicable.
 * @example
 * ```ts
 * import { basename } from "path/win32";
 *
 * basename("C:\\docs\\readme.md", ".md"); // "readme"
 * ```
 */
export function basename(p: string, suffix?: string): string {
  return win32.basename(p, suffix);
}
/**
 * Returns the extension of a Windows path, from the last `"."` in the base name to the end.
 *
 * Returns `""` if no `"."` exists or if the only `"."` is the leading dot of a dotfile.
 *
 * @param p - Path string to inspect.
 * @returns The file extension including the leading `"."`, or `""` if none exists.
 * @example
 * ```ts
 * import { extname } from "path/win32";
 *
 * extname("C:\\app\\setup.exe"); // ".exe"
 * ```
 */
export function extname(p: string): string {
  return win32.extname(p);
}
/**
 * Parses a Windows path string into its constituent components (`root`, `dir`, `base`, `ext`, `name`).
 *
 * @param p - Path string to parse.
 * @returns A {@link ParsedPath} object describing the path components.
 * @example
 * ```ts
 * import { parse } from "path/win32";
 *
 * parse("C:\\Users\\alice\\notes.txt");
 * // { root: "C:\\", dir: "C:\\Users\\alice", base: "notes.txt", ext: ".txt", name: "notes" }
 * ```
 */
export function parse(p: string): ParsedPath {
  return win32.parse(p);
}
/**
 * Constructs a Windows path string from a path component object.
 *
 * `dir` takes precedence over `root`, and `base` takes precedence over `name` + `ext`.
 * If `ext` does not begin with `"."`, a leading dot is added automatically.
 *
 * @param obj - Path components to format.
 * @returns The formatted Windows path string.
 * @example
 * ```ts
 * import { format } from "path/win32";
 *
 * format({ dir: "C:\\Users\\alice", name: "notes", ext: ".txt" });
 * // "C:\\Users\\alice\\notes.txt"
 * ```
 */
export function format(obj: FormatInputPathObject | ParsedPath): string {
  return win32.format(obj);
}
/**
 * Computes the relative Windows path from `from` to `to` (case-insensitive on drive and path segments).
 *
 * If `from` and `to` are on different drives, returns the resolved `to` path.
 *
 * @param from - Starting path.
 * @param to - Target path.
 * @returns The relative path from `from` to `to`, or `""` if both resolve to the same path.
 * @example
 * ```ts
 * import { relative } from "path/win32";
 *
 * relative("C:\\project\\src", "C:\\project\\dist\\app.js");
 * // "..\\dist\\app.js"
 * ```
 */
export function relative(from: string, to: string): string {
  return win32.relative(from, to);
}
/**
 * Converts a Windows path into an extended-length namespace-prefixed path (`\\\\?\\...` or `\\\\?\\UNC\\...`).
 *
 * Extended-length paths allow Windows filesystem APIs to bypass the legacy 260-character `MAX_PATH` limit.
 *
 * @param p - Windows path string to convert.
 * @returns The namespace-prefixed path, or `p` if empty or not a rooted drive/UNC path.
 * @example
 * ```ts
 * import { toNamespacedPath } from "path/win32";
 *
 * toNamespacedPath("C:\\very\\long\\path.txt");
 * // "\\\\?\\C:\\very\\long\\path.txt"
 * ```
 */
export function toNamespacedPath(p: string): string {
  return win32.toNamespacedPath(p);
}

/** Default export providing the Windows {@link PlatformPath} implementation. */
export default win32;
