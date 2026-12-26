// C7a: type arguments inferred from the expected type, JSON.parse into
// the expected type, array methods on tuples, `typeof` of variables.

interface User {
  name: string;
  age: number;
}

// Type arguments from the expected type (as in TypeScript).
function make<T = string>(): T[] {
  return [];
}
const nums: number[] = make();
nums.push(1, 2);
const strs = make();
strs.push("s");
console.log(nums, strs);

function first<T>(xs: T[], fallback: T): T {
  return xs.length > 0 ? xs[0] : fallback;
}
const f1: number | null = first<number | null>([], null);
console.log(f1);

// JSON.parse: parsed into the expected type (the type must be known).
const u: User = JSON.parse('{"name":"ann","age":30}');
console.log(u.name, u.age + 1, JSON.stringify(u));
function load(text: string): User[] {
  return JSON.parse(text);
}
const us = load('[{"name":"a","age":1},{"name":"b","age":2}]');
console.log(us.map((x) => x.name).join(","), us[1].age);
const loose = JSON.parse<{ k: number[] }>('{"k":[1,2,3]}');
console.log(loose.k[2], JSON.stringify({ a: [1, 2] }, null, 2));

// Array methods on tuples (those that do not change them).
const t: [number, number, number] = [1, 2, 3];
const pair: [string, number] = ["a", 1];
console.log(t.map((x) => x * 2), t.filter((x) => x > 1), t.reduce((a, b) => a + b, 0));
console.log(pair.join("-"), t.includes(2), t.indexOf(3), t.slice(1), t.some((x) => x > 2));
const copy: number[] = [...t];
copy.push(4);
console.log(copy, t.length);

// `typeof` of module and local variables.
const config = { port: 8080, host: "localhost" };
type Config = typeof config;
function describe(c: Config): string {
  return c.host + ":" + c.port;
}
const other: typeof config = { port: 1, host: "h" };
console.log(describe(config), describe(other));
function locals(): void {
  const xs = [1, 2, 3];
  const ys: typeof xs = [4];
  let name = "n";
  const n2: typeof name = name + "2";
  console.log(ys, n2);
}
locals();
