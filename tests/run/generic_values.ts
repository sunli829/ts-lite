// Generic functions as values: inferred from the expected function type,
// explicit (`f<T>`), and passed to other generic functions.

function identity<T>(x: T): T { return x; }
function apply(f: (x: i32) => i32, v: i32): i32 { return f(v); }
const f: (s: string) => string = identity;
const g = identity<number>;
print(f("a") + " " + g(2.5) + " " + apply(identity, 7));
function mapAll<T, U>(xs: T[], fn: (x: T) => U): U[] {
  const out: U[] = [];
  for (const x of xs) { out.push(fn(x)); }
  return out;
}
function show<T>(x: T): string { return "<" + x + ">"; }
const shown = mapAll<i32, string>([1, 2], show);
print(shown[0] + shown[1]);
const shown2 = mapAll([true], show);
print(shown2[0]);
