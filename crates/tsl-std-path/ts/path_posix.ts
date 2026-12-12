/**
 * POSIX-specific file path manipulation utilities (`path/posix`).
 *
 * Always uses forward slashes (`/`) as path separators and colons (`:`) as
 * path delimiters, regardless of the host operating system.
 *
 * @module
 * @example
 * ```ts
 * import * as path from "path/posix";
 *
 * const full = path.join("/usr", "local", "bin");
 * // "/usr/local/bin"
 * ```
 */

import { posix, ParsedPath, FormatInputPathObject } from "path";

/** POSIX path segment separator (`"/"`). */
export const sep: string = posix.sep;
/** POSIX path list delimiter (`":"`), used in environment variables such as `PATH`. */
export const delimiter: string = posix.delimiter;
/**
 * Determines whether a POSIX path is absolute (starts with `"/"`).
 *
 * @param p - Path string to inspect.
 * @returns `true` if `p` starts with `"/"`, otherwise `false`.
 * @example
 * ```ts
 * import { isAbsolute } from "path/posix";
 *
 * isAbsolute("/etc/hosts"); // true
 * isAbsolute("src/app.ts"); // false
 * ```
 */
export function isAbsolute(p: string): boolean {
  return posix.isAbsolute(p);
}
/**
 * Normalizes a POSIX path, resolving `"."` and `".."` segments and collapsing duplicate slashes.
 *
 * Trailing slashes are preserved on non-empty paths. Returns `"."` when the input is empty.
 *
 * @param p - Path string to normalize.
 * @returns The normalized POSIX path, or `"."` if the input is empty.
 * @example
 * ```ts
 * import { normalize } from "path/posix";
 *
 * normalize("/foo//bar/baz/../qux/"); // "/foo/bar/qux/"
 * ```
 */
export function normalize(p: string): string {
  return posix.normalize(p);
}
/**
 * Joins path segments using `"/"` and normalizes the resulting POSIX path.
 *
 * Empty segments are skipped; returns `"."` if no non-empty segments are provided.
 *
 * @param paths - Path segments to join.
 * @returns The joined and normalized POSIX path, or `"."` if empty.
 * @example
 * ```ts
 * import { join } from "path/posix";
 *
 * join("/foo", "bar", "baz/asdf", ".."); // "/foo/bar/baz"
 * ```
 */
export function join(...paths: string[]): string {
  return posix.join(...paths);
}
/**
 * Resolves a sequence of paths or path segments into an absolute POSIX path.
 *
 * Segments are processed right-to-left until a leading `"/"` is encountered; if none is
 * absolute, the current working directory (with slashes normalized to `"/"`) is prepended.
 *
 * @param paths - Path segments processed right-to-left until an absolute path is formed.
 * @returns The resolved absolute POSIX path.
 * @example
 * ```ts
 * import { resolve } from "path/posix";
 *
 * resolve("/var/www", "../log", "access.log"); // "/var/log/access.log"
 * ```
 */
export function resolve(...paths: string[]): string {
  return posix.resolve(...paths);
}
/**
 * Returns the directory name of a POSIX path, omitting trailing slashes.
 *
 * @param p - Path string to inspect.
 * @returns The parent directory path, `"/"` for root paths, or `"."` if no directory component is present.
 * @example
 * ```ts
 * import { dirname } from "path/posix";
 *
 * dirname("/usr/local/bin/tsl"); // "/usr/local/bin"
 * ```
 */
export function dirname(p: string): string {
  return posix.dirname(p);
}
/**
 * Returns the last portion (file or directory name) of a POSIX path.
 *
 * Trailing `"/"` characters are ignored. When `suffix` is supplied and matches the end of
 * the base name, it is stripped.
 *
 * @param p - Path string to inspect.
 * @param suffix - Optional trailing suffix (such as a file extension) to strip if matched.
 * @returns The final segment of `p`, with `suffix` removed when applicable.
 * @example
 * ```ts
 * import { basename } from "path/posix";
 *
 * basename("/foo/bar/index.ts", ".ts"); // "index"
 * ```
 */
export function basename(p: string, suffix?: string): string {
  return posix.basename(p, suffix);
}
/**
 * Returns the extension of a POSIX path, from the last `"."` in the base name to the end.
 *
 * Returns `""` if there is no `"."` or only a leading dot on a hidden file (e.g. `".bashrc"`).
 *
 * @param p - Path string to inspect.
 * @returns The file extension including the leading `"."`, or `""` if none exists.
 * @example
 * ```ts
 * import { extname } from "path/posix";
 *
 * extname("/app/config.yaml"); // ".yaml"
 * extname("/app/.env");        // ""
 * ```
 */
export function extname(p: string): string {
  return posix.extname(p);
}
/**
 * Parses a POSIX path string into its constituent components (`root`, `dir`, `base`, `ext`, `name`).
 *
 * @param p - Path string to parse.
 * @returns A {@link ParsedPath} object describing the path components.
 * @example
 * ```ts
 * import { parse } from "path/posix";
 *
 * parse("/home/user/notes.md");
 * // { root: "/", dir: "/home/user", base: "notes.md", ext: ".md", name: "notes" }
 * ```
 */
export function parse(p: string): ParsedPath {
  return posix.parse(p);
}
/**
 * Constructs a POSIX path string from a path component object.
 *
 * `dir` takes precedence over `root`, and `base` takes precedence over `name` + `ext`.
 * If `ext` does not begin with `"."`, a leading dot is added automatically.
 *
 * @param obj - Path components to format.
 * @returns The formatted POSIX path string.
 * @example
 * ```ts
 * import { format } from "path/posix";
 *
 * format({ dir: "/home/user", name: "notes", ext: ".md" });
 * // "/home/user/notes.md"
 * ```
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
 * @example
 * ```ts
 * import { relative } from "path/posix";
 *
 * relative("/data/app/src", "/data/app/dist/main.js");
 * // "../dist/main.js"
 * ```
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
