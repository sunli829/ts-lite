// An object literal with accessors omits an optional property of type `any`
// (and `unknown`): it reads as `undefined`.
interface A {
  scrollbar?: boolean | any;
  extra?: unknown;
  r?: boolean;
}
interface L<T> extends A {
  each: readonly T[];
}
function mk(): number[] {
  return [1, 2];
}
const l: L<number> = { get each() { return mk(); }, r: true };
console.log(l.each.length, l.scrollbar === undefined, l.extra === undefined, l.r);
