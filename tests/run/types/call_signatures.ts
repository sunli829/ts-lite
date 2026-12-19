// Interfaces and object types of a single call signature are function types.
interface BinOp { (a: number, b: number): number }
type Pred<T> = { (x: T): boolean };
interface Mapper<T, U> { (x: T, i: number): U }
interface Ident { <T>(x: T): T }
const add: BinOp = (a, b) => a + b;
const isEven: Pred<number> = (x) => x % 2 === 0;
const show: Mapper<number, string> = (x, i) => `${i}:${x}`;
const id: Ident = (x) => x;
function apply(op: BinOp, xs: number[]): number { return xs.reduce((a, b) => op(a, b)); }
console.log(add(2, 3), isEven(4), [5, 6].map(show).join(), id("s"), id(3), apply((a, b) => a * b, [1, 2, 3, 4]));
const g: { (s: string): number } = (s) => s.length;
console.log(g("abcd"));
