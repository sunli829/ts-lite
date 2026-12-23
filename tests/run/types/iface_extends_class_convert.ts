// A value of an interface extending a class (`interface Buffer extends
// Uint8Array`) used as that class or one of its bases.
class Base {
  constructor(public n: number) {}
}
class Impl extends Base {
  tag = "impl";
}
interface View extends Base {
  tag: string;
}
function make(): View {
  return new Impl(3);
}
function take(b: Base | string): number {
  return typeof b === "string" ? 0 : b.n;
}
console.log(take(make()));
const b: Base = make();
console.log(b.n, make().tag);
interface Bytes extends Uint8Array {
  label: string;
}
class Labeled extends Uint8Array {
  label = "x";
}
const bytes: Bytes = new Labeled(4);
const u: Uint8Array = bytes;
console.log(u.length, bytes.label);
