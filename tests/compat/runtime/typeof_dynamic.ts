// `typeof` on values of unknown type, and the narrowing it gives.
function tags(v: unknown): string {
  const out: string[] = [];
  if (typeof v === "number") out.push("number:" + (v + 1));
  if (typeof v === "string") out.push("string:" + v.length);
  if (typeof v === "boolean") out.push("boolean:" + !v);
  if (typeof v === "undefined") out.push("undefined");
  if (typeof v === "object") out.push(v === null ? "null" : "object");
  if (typeof v === "function") out.push("function");
  if (typeof v !== "number" && typeof v !== "string") out.push("other");
  return typeof v + " " + out.join(",");
}
const values: unknown[] = [1.5, -0, NaN, "abc", "", true, false, undefined, null, {}, [1], () => 1, class {}];
for (const v of values) {
  console.log(tags(v));
}

// In a loop (the value stays a number).
function sum(n: number): number {
  let acc: unknown = 0;
  for (let i = 0; i < n; i++) {
    if (typeof acc === "number") {
      acc = acc + 1.5;
    }
  }
  return typeof acc === "number" ? acc : -1;
}
console.log(sum(10));
let mixed: number | string | boolean = 1;
for (let i = 0; i < 4; i++) {
  if (typeof mixed === "number") {
    mixed = mixed > 2 ? "big" : mixed + 1;
  } else if (typeof mixed === "string") {
    mixed = mixed.length > 2;
  }
  console.log(typeof mixed, mixed);
}

// Values of declared types that hold `undefined` at run time.
class Late {
  n!: number;
  b!: boolean;
  s!: string;
}
const late = new Late();
const parts: unknown[] = [late.n, late.b, late.s];
console.log(typeof late.n, typeof late.b, typeof late.s, parts.map((p) => typeof p).join(","));
