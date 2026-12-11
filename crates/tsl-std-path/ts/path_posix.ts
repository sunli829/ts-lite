import { posix, ParsedPath, FormatInputPathObject } from "node:path";

export const sep: string = posix.sep;
export const delimiter: string = posix.delimiter;
export function isAbsolute(p: string): boolean {
  return posix.isAbsolute(p);
}
export function normalize(p: string): string {
  return posix.normalize(p);
}
export function join(...paths: string[]): string {
  return posix.join(...paths);
}
export function resolve(...paths: string[]): string {
  return posix.resolve(...paths);
}
export function dirname(p: string): string {
  return posix.dirname(p);
}
export function basename(p: string, suffix?: string): string {
  return posix.basename(p, suffix);
}
export function extname(p: string): string {
  return posix.extname(p);
}
export function parse(p: string): ParsedPath {
  return posix.parse(p);
}
export function format(obj: FormatInputPathObject | ParsedPath): string {
  return posix.format(obj);
}
export function relative(from: string, to: string): string {
  return posix.relative(from, to);
}
export function toNamespacedPath(p: string): string {
  return posix.toNamespacedPath(p);
}

export default posix;
