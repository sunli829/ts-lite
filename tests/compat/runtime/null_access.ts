// Using `null` / `undefined` as an object: JavaScript's TypeError messages,
// whatever the static type says.
class Point {
  x = 1;
  y = 2;
  sum(): number {
    return this.x + this.y;
  }
}

interface Named {
  name: string;
}

function attempt(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "ok");
  } catch (e) {
    console.log(label, e instanceof TypeError, (e as Error).message);
  }
}

const points: Point[] = [new Point()];
const words: string[] = ["hello"];
const lists: number[][] = [[1, 2]];
const named: Named[] = [{ name: "n" }];
const missing = 3;

attempt("field read", () => {
  const p = points[missing];
  console.log(p.x);
});
attempt("field write", () => {
  const p = points[missing];
  p.y = 5;
});
attempt("method call", () => {
  console.log(points[missing].sum());
});
attempt("string length", () => {
  console.log(words[missing].length);
});
attempt("string method", () => {
  console.log(words[missing].toUpperCase());
});
attempt("string index", () => {
  console.log(words[missing][0]);
});
attempt("array length", () => {
  console.log(lists[missing].length);
});
attempt("array element", () => {
  const i = 1;
  console.log(lists[missing][i]);
});
attempt("array element write", () => {
  lists[missing][0] = 1;
});
attempt("array push", () => {
  lists[missing].push(1);
});
attempt("array method", () => {
  console.log(lists[missing].indexOf(1));
});
attempt("interface field", () => {
  console.log(named[missing].name);
});
attempt("non-null assertion", () => {
  const p: Point | null = null;
  console.log(p!.x);
});
attempt("compound", () => {
  const p = points[missing];
  p.x += 1;
});
attempt("index key", () => {
  const i = 1;
  const xs = lists[missing];
  xs[i] = 2;
});
attempt("fractional key", () => {
  const k = 1.5;
  console.log(lists[missing][k]);
});
class Flags {
  on = true;
  count = 0;
  label = "f";
}
const flags: Flags[] = [new Flags()];
attempt("boolean field", () => {
  console.log(flags[missing].on);
});
attempt("number field", () => {
  console.log(flags[missing].count);
});
attempt("boolean field write", () => {
  flags[missing].on = false;
});
// A loop-invariant object read in a loop: hoisted, and fails only when the
// loop body runs.
function total(f: Flags, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    t += f.count + i;
  }
  return t;
}
attempt("loop, no iterations", () => {
  console.log(total(flags[missing], 0));
});
attempt("loop, iterations", () => {
  console.log(total(flags[missing], 3));
});
attempt("loop, present", () => {
  console.log(total(flags[0], 3));
});
// The object becomes `undefined` partway through a loop.
attempt("loop element", () => {
  const fs: Flags[] = [new Flags(), new Flags()];
  let n = 0;
  for (let i = 0; i < 3; i++) {
    n += fs[i].count + 1;
    console.log("step", i, n);
  }
});
// Two objects read together: the first one's error comes first.
function noFlags(): Flags | null {
  return null;
}
attempt("first of two", () => {
  const a = flags[missing];
  const b = noFlags()!;
  console.log(a.count + b.count);
});
attempt("second of two", () => {
  const a = flags[0];
  const b = noFlags()!;
  console.log(a.count + b.count);
});
attempt("method receiver", () => {
  const p = points[missing];
  const f = (q: Point) => q.sum();
  console.log(f(p));
});
attempt("present", () => {
  console.log(points[0].sum(), words[0].length, lists[0][1], named[0].name);
});

function nothing(): string | null {
  return null;
}
console.log("never printed " + nothing()!.length);
