type Bezier = [number, number, number, number];
const b: Bezier = [0.1, 0.2, 0.3, 0.4];
const next: Bezier = [...b];
let handle: 0 | 1 | null = Math.random() > 2 ? 1 : 0;
if (handle !== null) { next[handle * 2] = 9; next[handle * 2 + 1] = 8; }
console.log(next.join(","));
const PAIRS: [number, number][] = [[0, 1], [1, 2]];
const sum = (end: 0 | 1) => PAIRS.reduce((s, pair, k) => (pair[end] === 1 ? s + k + 1 : s), 0);
console.log(sum(0), sum(1));
type Id = "h1" | "h2" | "h3";
function sz(id: Id) { const size = { h1: 12, h2: 10, h3: 8 }[id]; return size; }
console.log(sz("h2"));
const ranges = { narrow: 96, wide: 240 };
let k: keyof typeof ranges = "wide";
console.log(ranges[k]);
const tup = ["a", 1] as const;
const i: 0 | 1 = 1;
console.log(tup[i]);
