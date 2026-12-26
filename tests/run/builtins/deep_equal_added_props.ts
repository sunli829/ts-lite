// `isDeepStrictEqual` compares added properties too.
import { isDeepStrictEqual } from "util";
class P { x = 1; }
const a: any = new P(), b: any = new P(); a.extra = 1;
console.log(isDeepStrictEqual(a, b)); b.extra = 1; console.log(isDeepStrictEqual(a, b)); b.extra = 2; console.log(isDeepStrictEqual(a, b));
const c: any = { v: 1 }, d: any = { v: 1 };
Object.defineProperty(c, "h", { value: 1, enumerable: false }); console.log(isDeepStrictEqual(c, d));
Object.defineProperty(d, "g", { get() { return 3; }, enumerable: true }); console.log(isDeepStrictEqual(c, d));
class MyMap<K, V> { constructor(public k: K, public v: V) {} }
console.log(isDeepStrictEqual(new Map([[1, 2]]), new Map([[1, 2]])), isDeepStrictEqual(new Map([[1, 2]]), new Map([[1, 3]])), isDeepStrictEqual(new MyMap(1, 2), new MyMap(1, 3)));
