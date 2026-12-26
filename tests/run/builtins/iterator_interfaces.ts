class Countdown implements Iterator<number> {
  constructor(private n: number) {}
  next(): IteratorResult<number, void> {
    return this.n > 0 ? { value: this.n--, done: false } : { value: undefined, done: true };
  }
}
const it: Iterator<number> = new Countdown(2);
console.log(it.next().value, it.next().value, it.next().done);
function drain(i: Iterator<number>): number[] {
  const out: number[] = [];
  for (let r = i.next(); !r.done; r = i.next()) out.push(r.value);
  return out;
}
console.log(drain(new Countdown(3)).join());
function* gen(): Generator<number> { yield 7; yield 8; }
console.log(drain(gen()).join());
const ii: IterableIterator<number> = gen();
for (const x of ii) console.log("ii", x);
console.log([...["a", "b"].entries()].map(([i, v]) => i + v).join(), [...[5, 6].keys()].join(), [...[5, 6].values()].join());
for (const [i, v] of ["p", "q"].entries()) console.log(i, v);
async function* ag(): AsyncGenerator<number> { yield 1; yield 2; }
async function sumAll<S extends AsyncIterable<number>>(src: S): Promise<number> {
  let s = 0;
  for await (const x of src) s += x;
  return s;
}
async function main(): Promise<void> {
  console.log(await sumAll(ag()));
  const ai: AsyncIterator<number> = ag();
  console.log((await ai.next()).value);
  const aii: AsyncIterableIterator<number> = ag();
  for await (const x of aii) console.log("aii", x);
}
main();
const big: number[] = [];
for (let i = 0; i < 1000; i++) big.push(i);
let tot = 0;
for (const v of big.values()) tot += v;
const g2 = [1, 2, 3].values();
g2.next();
console.log(tot, [...g2].join());
class Ticks {
  constructor(private n: number) {}
  async *[Symbol.asyncIterator](): AsyncGenerator<number> {
    for (let i = 0; i < this.n; i++) yield i;
  }
}
class Pairs {
  *[Symbol.iterator](): Generator<number> { yield 1; yield 2; }
}
async function sumAll2<S extends AsyncIterable<number>>(src: S): Promise<number> {
  let s = 0;
  for await (const x of src) s += x;
  return s;
}
function sumSync<S extends Iterable<number>>(src: S): number {
  let s = 0;
  for (const x of src) s += x;
  return s;
}
type El<S> = S extends AsyncIterable<infer T> ? T : never;
const e: El<Ticks> = 5;
sumAll2(new Ticks(4)).then((v) => console.log(v, sumSync(new Pairs()), e));
