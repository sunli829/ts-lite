import { win32, ParsedPath, FormatInputPathObject } from "node:path";

export const sep: string = win32.sep;
export const delimiter: string = win32.delimiter;
export function isAbsolute(p: string): boolean {
  return win32.isAbsolute(p);
}
export function normalize(p: string): string {
  return win32.normalize(p);
}
export function join(...paths: string[]): string {
  return win32.join(...paths);
}
export function resolve(...paths: string[]): string {
  return win32.resolve(...paths);
}
export function dirname(p: string): string {
  return win32.dirname(p);
}
export function basename(p: string, suffix?: string): string {
  return win32.basename(p, suffix);
}
export function extname(p: string): string {
  return win32.extname(p);
}
export function parse(p: string): ParsedPath {
  return win32.parse(p);
}
export function format(obj: FormatInputPathObject | ParsedPath): string {
  return win32.format(obj);
}
export function relative(from: string, to: string): string {
  return win32.relative(from, to);
}
export function toNamespacedPath(p: string): string {
  return win32.toNamespacedPath(p);
}

export default win32;
