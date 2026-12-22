// An array of string literals may be used as an array of a wider string
// type; writes through the wider view are checked at run time (tsc accepts
// them silently).
type FV = "tabular-nums" | "small-caps";

function put(xs: string[], i: number, v: string): string {
  try {
    xs[i] = v;
    return "ok";
  } catch (e) {
    return String(e);
  }
}

function add(xs: FV[], v: FV): string {
  try {
    xs.push(v);
    return "ok";
  } catch (e) {
    return String(e);
  }
}

const nums: "tabular-nums"[] = ["tabular-nums"];
const view: FV[] = nums;
const s: string[] = nums;
console.log(view === nums, s.join());
console.log(add(view, "small-caps"));
console.log(put(s, 0, "x"));
console.log(add(view, "tabular-nums"));
console.log(put(s, 1, "tabular-nums"));

// Plain string arrays never fail, also in a hot loop.
const plain: string[] = ["a"];
let n = 0;
for (let i = 0; i < 1000; i++) {
  if (put(plain, i % 4, "v" + (i % 3)) === "ok") n++;
}
console.log(n, plain.length, nums);

// Spreading an object with a literal array into a wider style type.
const cell = { fontSize: 13, fontVariant: ["tabular-nums" as const] };
const style: { fontVariant?: FV[] | (string & {}); fontSize?: number } = {
  ...cell,
};
console.log(style.fontVariant);
