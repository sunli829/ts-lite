// An `any` array (as from `JSON.parse`) converts to a tuple whose elements
// have different representations (stored as an object): a new tuple of
// its elements, each converted.
const spec: any = JSON.parse('[["bold", true], ["size", false]]');
const flags: [string, boolean][] = spec;
for (const [name, on] of flags) {
  console.log(name, on);
}
const pair = JSON.parse('["n", 3]') as [string, number];
console.log(pair[0], pair[1] + 1);
// A tuple already: kept.
const t: [string, number] = ["k", 7];
const back: any = t;
const again: [string, number] = back;
console.log(again === t, again[1]);
// A missing element reads as `undefined`, a wrong one is an error.
const short: [string, number] = JSON.parse('["s"]');
console.log(short[0], short[1]);
try {
  const bad: [string, number] = JSON.parse('[1, 2]');
  console.log(bad[0]);
} catch (e) {
  console.log((e as Error).message);
}
