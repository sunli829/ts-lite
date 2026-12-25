// Arrays and strings used through interfaces, by the value-flow analysis.
interface Row { id: number }
interface Rows<T> { readonly length: number; at(i: number): T | undefined }
class A implements Row { constructor(public id: number) {} say() { return "A" + this.id; } }
class B implements Row { constructor(public id: number) {} say() { return "B" + this.id; } }
interface Says { say(): string }
const as1: Says[] = [new A(1), new A(2)];
const second = as1.at(1);
console.log(second?.say());
function viaIface(r: Rows<Says>): string { const x = r.at(0); return (x?.say() ?? "none") + r.length; }
const as2: Says[] = [new B(3)];
console.log(viaIface(as1), viaIface(as2));
class Deck implements Rows<Says> { length = 7; at(_i: number): Says | undefined { return new B(9); } }
console.log(viaIface(new Deck()));
const hold: Record<string, unknown> = {};
hold["r"] = [new B(4)] as Says[];
const back = hold["r"] as Says[];
console.log(back.at(0)?.say(), viaIface(back));
const split: Rows<string> = "x,y,z".split(",");
console.log(split.at(1), split.length);
interface Texty { charAt(i: number): string; readonly length: number }
const t: Texty = "hello"; const u: Texty = { charAt: (i) => "#" + i, length: 2 };
for (const v of [t, u]) console.log(v.charAt(1), v.length);
function each<T>(x: Iterable<T>): T[] { const o: T[] = []; for (const v of x) o.push(v); return o; }
console.log(each(as1).map((x) => x.say()).join(), each(as2).map((x) => x.say()).join(), each(new Set([1, 2])).join(), each("ab").join("-"));
