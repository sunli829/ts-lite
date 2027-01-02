// nsh-core/nshs#61: the same array, also when the function keeps it.
type Step = { x: number } | { y: number };
const make = (n: number) => [{ x: n }, { y: n }];
const cache = make(1);
const get = () => cache;
const a: Step[] = get();
a.push({ x: 9 });
console.log(cache.length, a.length);
const b: Step[] = get();
console.log((b as unknown) === (cache as unknown), b.length);
