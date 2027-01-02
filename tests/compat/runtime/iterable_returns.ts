// What an iterator returns at its end does not matter to who takes any
// iterable, and properties of any type stand for ones of type `any`.
export {};
function* g(): Generator<string, number> {
  try {
    yield "a";
    yield "b";
    return 1;
  } finally {
    console.log("finally");
  }
}
function* sums(): Generator<number, string, number> {
  let n = 0;
  while (n < 10) n += yield n;
  return "total " + n;
}
const all = (xs: Iterable<any>): any[] => [...xs];
const unknowns = (xs: Iterable<unknown>): unknown[] => [...xs];
const texts = (xs: Iterable<string>): string[] => Array.from(xs);
function first<T>(xs: Iterable<T>): T | undefined {
  for (const x of xs) return x;
  return undefined;
}
console.log(all(g()), unknowns(g()), texts(g()));
console.log(first(g()), first<any>(g()), new Set<any>(g()).size);
console.log(all(new Set([1, 2])), all([3]), all("ab"), all(new Map([[1, "x"]])));

const it: Iterator<string> = g();
console.log(it.next(), it.next(), it.next(), it.next());
const any: Iterator<any, any> = g();
console.log(any.next().value.toUpperCase(), any.return?.(5));
const both: IterableIterator<string, number> = g();
console.log(...both);
const wide: Generator<string | number, number | undefined> = g();
console.log(wide.next(), wide.return(7));
const s = sums();
console.log(s.next(), s.next(4), s.next(7));

class Words {
  text: string;
  constructor(text: string) { this.text = text; }
  *[Symbol.iterator](): Generator<string, number> {
    yield* this.text.split(" ");
    return this.text.length;
  }
}
console.log(all(new Words("x y z")), first(new Words("p q")));

interface Result { value: any; note?: any }
const show = (r: Result): string => `${r.value} ${typeof r.value} ${r.note}`;
const typed: { value: number; note: string } = { value: 1, note: "n" };
console.log(show(typed), show({ value: [1, 2] }));
const loose: Result = typed;
loose.value = 2;
loose.value += 3;
console.log(typed.value, loose.value.toFixed(1));
class Cell { private n = 1; get value(): number { return this.n; } set value(v: number) { this.n = v * 2; } }
const cell = new Cell();
const seen: { value: any } = cell;
seen.value = 21;
console.log(cell.value, seen.value);
const end: IteratorReturnResult<any> = { value: 3, done: true } as IteratorReturnResult<number>;
console.log(end.value + 1, end.done);
