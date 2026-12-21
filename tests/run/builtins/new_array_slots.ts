// `new Array(n)` reserves n slots: filled with undefined where elements
// may be undefined; references not assigned yet throw when read.
const lines = ["a", "bb", "ccc"];
const out: string[] = new Array(lines.length);
for (let i = 0; i < lines.length; i++) out[i] = lines[i].toUpperCase();
console.log(out.join(","), out.length);
const scopes: ({ start: number } | undefined)[] = new Array(3);
scopes[1] = { start: 5 };
console.log(scopes[0] === undefined, scopes[1]?.start, scopes.length);
const nums = new Array<number>(2);
nums[1] = 7;
console.log(nums.join(","));
const tops: (number | undefined)[] = new Array(2).fill(undefined);
console.log(tops.length, tops[0]);
const holes: string[] = new Array(2);
holes[0] = "x";
try {
  console.log(holes[1].length);
} catch (e) {
  if (e instanceof TypeError) console.log("TypeError");
}
try {
  for (const h of holes) console.log(h);
} catch (e) {
  if (e instanceof TypeError) console.log("TypeError in for-of");
}
