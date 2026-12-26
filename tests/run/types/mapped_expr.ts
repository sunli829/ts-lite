// Value-level mapped expressions: `{ [P in keyof x as N]: e }`.
interface Pt {
  x: number;
  y: number;
  name: string;
}

function stringify<T>(o: T): { [P in keyof T]: string } {
  return { [P in keyof o]: String(o[P]) };
}

const p: Pt = { x: 1, y: 2, name: "a" };
const s = stringify(p);
console.log(s.x, s.y, s.name);
const r = stringify({ a: 1, b: true });
console.log(r.a, r.b);

// Tuples map to tuples.
const t: [number, string] = [3, "q"];
const u = { [P in keyof t]: [t[P]] };
const u0: number[] = u[0];
const u1: string[] = u[1];
console.log(u0[0], u1[0]);
const empty: [] = [];
console.log({ [P in keyof empty]: empty[P] }.length);

// Arrays map to arrays.
const arr = [1, 2, 3];
const doubled = { [i in keyof arr]: arr[i] * 2 };
console.log(doubled.join(","));

// `as` clauses filter and rename keys.
const q = { [K in keyof p as Exclude<K, "name">]: p[K] + 1 };
console.log(q.x, q.y);
const g = { [K in keyof p as `get${Capitalize<K>}`]: p[K] };
console.log(g.getX, g.getY, g.getName);
const up = { [K in keyof p as Uppercase<K>]: p[K] };
console.log(up.X, up.NAME);

// Tuple-precise async combinator.
async function all<T extends readonly unknown[]>(
  values: T,
): Promise<{ [P in keyof T]: Awaited<T[P]> }> {
  return { [P in keyof values]: await values[P] };
}

async function main() {
  const [a, b] = await all([Promise.resolve(1), Promise.resolve("x")] as const);
  console.log(a + 1, b.length);
}
main();
