// Searches in strings and arrays, `any` values as iterables, URI escapes and
// ISO dates: what the runtime does in one go, and what it leaves.
const failure = (f: () => unknown): string => {
  try {
    return `no error: ${String(f())}`;
  } catch (e) {
    return e instanceof Error ? `${e.name}: ${e.message}` : "?";
  }
};

// Strings of UTF-16 units: a match at each place of a vector, overlaps and
// near misses.
const pad = (n: number): string => "中".repeat(n);
const places: number[] = [];
for (let n = 0; n < 70; n++) places.push((pad(n) + "文x" + pad(3)).indexOf("文x"));
console.log(places.every((p, i) => p === i), places.length);
const long = pad(40) + "文" + pad(40) + "文y" + "😀";
console.log(long.indexOf("文y"), long.indexOf("文", 41), long.indexOf("文z"), long.indexOf("😀"), long.indexOf("\ude00"));
console.log(long.includes("y😀"), long.includes("y", 83), long.indexOf("", 500), long.indexOf("中中"), long.indexOf(long));
const repeated = "中".repeat(50) + "文" + "中x".repeat(30) + "中文x";
console.log(repeated.indexOf("中文"), repeated.indexOf("中文", 50), repeated.indexOf("中文x"), repeated.indexOf("x中x"), repeated.indexOf("xx"));
const narrow = long.slice(0, 1) + "abcabd";
console.log("xabcabdx".indexOf(narrow.slice(1)), "abcab".indexOf(narrow.slice(1)), narrow.indexOf("abd"), "é中é".indexOf("é", 1));
console.log(long.split("文").map((s) => s.length).join(), long.replaceAll("中", "").length);

// Arrays, short and long.
for (const n of [3, 16, 17, 33, 48, 49, 60]) {
  const nums: number[] = [];
  const strs: string[] = [];
  for (let i = 0; i < n; i++) {
    nums.push(i * 0.5);
    strs.push("k" + i);
  }
  console.log(n, nums.indexOf((n - 1) * 0.5), nums.indexOf(1, 2), nums.indexOf(1, 3), nums.indexOf(-0), nums.indexOf(1, -2));
  console.log(n, strs.indexOf("k" + (n - 1)), strs.indexOf("k2", -n), strs.indexOf("no"), strs.includes("k" + (n - 2)), strs.includes("k0", 1));
  nums[n - 1] = NaN;
  console.log(n, nums.indexOf(NaN), nums.includes(NaN), nums.includes(NaN, n), nums.includes(0.5));
  const mixed: (string | number | boolean | null | undefined)[] = [...strs, 1, true, null, undefined, "last"];
  console.log(n, [1, true, null, undefined, "last", "1", 0, false].map((x) => `${mixed.indexOf(x)}/${mixed.includes(x)}`).join());
  const objects = strs.map((s) => ({ s }));
  console.log(n, objects.indexOf(objects[n - 1]), objects.indexOf({ s: "k0" }), objects.includes(objects[0]));
  const gaps: (number | undefined)[] = nums.slice();
  gaps[n - 1] = undefined;
  console.log(n, gaps.indexOf(undefined), gaps.includes(undefined), gaps.indexOf(0.5), gaps.includes(NaN));
  const big = nums.map((_, i) => BigInt(i));
  console.log(n, big.indexOf(BigInt(n - 1)), big.includes(2n), big.includes(99n));
}

// Each place of an array the runtime searches the end of.
const numbers = Array.from({ length: 50 }, (_, i) => i);
const letters = numbers.map((i) => "s" + i);
console.log(numbers.every((i) => numbers.indexOf(i) === i && letters.indexOf("s" + i) === i && letters.includes("s" + i)));
console.log(numbers.every((i) => numbers.indexOf(49, i) === 49 && numbers.indexOf(-1, i) === -1 && !letters.includes("s", i)));
console.log([NaN, Infinity, -Infinity, 1.9, -1.9, -0.5, -50, -51, 50, 2 ** 31, -(2 ** 31), 2 ** 32 + 1, -1e300].map((i) => `${numbers.indexOf(49, i)}/${numbers.indexOf(0, i)}/${letters.includes("s1", i)}`).join());
const bools = numbers.map((i) => i === 45);
const maybe: (boolean | null | undefined)[] = numbers.map((i) => (i === 40 ? null : i === 41 ? undefined : i === 42));
console.log(bools.indexOf(true), bools.includes(false, 45), maybe.indexOf(null), maybe.indexOf(undefined), maybe.indexOf(true));
const sparse: (number | null | undefined)[] = numbers.map((i) => (i === 40 ? null : i === 41 ? undefined : i === 47 ? NaN : i));
console.log(sparse.indexOf(null), sparse.indexOf(undefined), sparse.indexOf(NaN), sparse.indexOf(46));
const gaps = numbers.map((i) => (i === 47 ? NaN : i));
console.log(gaps.indexOf(NaN), gaps.includes(NaN), gaps.includes(NaN, 47), gaps.includes(NaN, 48), numbers.includes(NaN), [...gaps, ...gaps].includes(NaN, 48));
const missing: (number | undefined)[] = numbers.map((i) => (i > 20 ? undefined : i));
console.log(missing.includes(NaN), missing.includes(undefined), missing.indexOf(20), missing.indexOf(21));
const callbacks = numbers.map((i) => () => i);
console.log(callbacks.indexOf(callbacks[48]), callbacks.includes(() => 1));
function named(): void {}
class Listener {
  heard = (): void => {};
  hears(): void {}
}
const [one, two] = [new Listener(), new Listener()];
const bound = named.bind(null);
const listeners: unknown[] = [one.heard, named, one.hears, bound, Listener, console.log, one];
console.log([two.heard, one.heard, named, two.hears, bound, named.bind(null), Listener, console.log, two, one, failure].map((x) => listeners.indexOf(x)).join());
const few = [one.heard, named, one.hears];
console.log(few.indexOf(named), few.indexOf(two.hears), few.includes(two.heard), few.indexOf(one.heard, 1), few.indexOf(named, -2), [].indexOf(named as never));
const lists = numbers.map((i) => [i]);
console.log(lists.indexOf(lists[48]), lists.includes([48]));
const kinds: unknown[] = [...numbers, NaN, "49", true, null, undefined, 49n, lists, callbacks[3]];
console.log([49, "49", true, false, null, undefined, 49n, 50n, lists, callbacks[3], callbacks[4]].map((x) => `${kinds.indexOf(x)}/${kinds.includes(x)}`).join());

// `any` values.
const parsed: any = JSON.parse('[1, "two", null, [3], {"four": 4}, true]');
const seen: string[] = [];
for (const x of parsed) seen.push(JSON.stringify(x));
console.log(seen.join(" "), [...parsed].length, Math.max(...(JSON.parse("[1, 5, 3]") as any)));
const typed: any = [1.5, 2.5];
const flags: any = [true, false];
const words: any = ["a", "b"];
const pair: [number, string] = [1, "x"];
const tuple: any = pair;
const values: any[] = [typed, flags, words, tuple, "héy😀", new Set([1]), new Map([["k", 1]]), new Uint8Array([7, 8])];
for (const xs of values) {
  const out: unknown[] = [];
  for (const x of xs) out.push(x);
  console.log(JSON.stringify(out), JSON.stringify(Array.from(xs)));
}
const copied: any[] = [...words];
copied.push(3, { a: 1 });
console.log(JSON.stringify(copied), words.length);
for (const x of [5, null, undefined, {}]) {
  const value: any = x;
  console.log(failure(() => [...value]).split(":")[0]);
}

// An array that changes while it is visited.
const growing: any = [1, "b"];
let visited = "";
for (const x of growing) {
  visited += String(x);
  if (growing.length < 5) growing.push(x);
}
const shrinking: any = ["a", "b", "c", "d"];
for (const x of shrinking) {
  visited += x;
  shrinking.pop();
}
console.log(visited);

// Sorted by their strings.
const names = ["b", "a", "中", "é", "B", "", "ab", "a", "😀", "\uffff", "aa"];
console.log(JSON.stringify([...names].sort()), JSON.stringify(names.toSorted()));
console.log(["b"].sort().join(), ["b", "a"].sort().join(), ([3, "b", 20, "a", true] as unknown[]).sort().join());
console.log([10, 9, 1, -1, 100].sort().join(), [true, false].sort().join());
console.log(JSON.stringify(["b", undefined, "a", null, "nz"].sort()));
const ties = Array.from({ length: 50 }, (_, i) => "k" + (i % 7));
console.log(ties.sort().join(), [].sort().length);

// URIs.
const text = "a b&c=d/é?中文😀~*'()!-_.;,:@+$#\u0000\u007f%";
console.log(encodeURIComponent(text));
console.log(encodeURI(text));
console.log(decodeURIComponent(encodeURIComponent(text)) === text, decodeURI(encodeURI(text)) === text);
console.log(decodeURI("%23%24%26%2B%2c%2F%3A%3b%3D%3F%40%41%c3%a9%E4%b8%ad"), decodeURIComponent("%23%2c%41+é中"));
console.log(encodeURIComponent(""), decodeURIComponent(""), encodeURIComponent(1.5), encodeURIComponent(true));
for (const bad of ["%", "%1", "%zz", "%80", "%c3", "%c3%28", "%c0%80", "%ed%a0%80", "%f4%90%80%80", "%f8%80%80%80%80", "a%é1", "%E4%b8"]) {
  console.log("decoding", bad, failure(() => decodeURIComponent(bad)));
}
for (const bad of ["\ud800", "x\udc00", "\ud800x", "\ud83d\ud83d\ude00"]) console.log(failure(() => encodeURIComponent(bad)));

// Dates.
for (const s of [
  "2027-01-02", "2027-01-02T10:20Z", "2027-01-02T10:20:30Z", "2027-01-02T10:20:30.5Z", "2027-01-02T10:20:30.123456Z",
  "2027-01-02T10:20:30.1239999999Z", "2027-01-02T00:10:00+08:00", "2027-12-31T23:59:59.999-11:30", "2024-02-29", "1970-01-01",
  "1969-12-31T23:59:59.999Z", "0000-01-01", "0099-03-01T00:00Z", "9999-12-31T24:00:00Z", "2027-13-01",
  "2027-00-10", "2027-01-00", "2027-01-32", "2027-01-02T25:00Z", "2027-01-02T10:60Z", "2027-01-02T10:20:60Z", "2027-01-02T10:20:30.Z",
  "2027-01-02T10:20:30Zx", "2027-01", "2027", "+002027-01-02T00:00:00Z", "", "中", "2027-01-02T10:2aZ",
]) console.log(s, Date.parse(s));
console.log(new Date("2027-01-02T10:20:30+08:00").toISOString(), new Date("2027-01-02T10:20:30.789Z").getUTCMilliseconds());
// (Local times: the same as of the parts, whatever the zone.)
for (const [s, ms] of [["2027-01-02T03:04", 0], ["2027-07-02T03:04:05", 5000], ["2027-07-02 03:04:05.25", 5250], ["2027-07-02T03:04:05.1239", 5123]] as [string, number][]) {
  const month = s.startsWith("2027-01") ? 0 : 6;
  console.log(s, Date.parse(s) === new Date(2027, month, 2, 3, 4, 0, ms).getTime(), new Date(s).getHours());
}
for (const s of ["nope", "-", "+", "20", "20270102", "Jan 2, 2027 UTC", "2 Jan 2027 UTC", "2027-01-02 10:20Z", "2027T10:20Z", "2027-02T10:20Z", "2027-01-02T10:20+0800", "-000001-01-01T00:00Z", "+275760-09-13", "+275760-09-14", "2027-01-02T24:00Z"]) console.log(s, Date.parse(s));
// (Dates cut out of text with wider characters.)
const log = "时间：2027-01-02T10:20:30.123Z，更新于2027-01-02T10:20:30+08:00。";
for (const s of [log.slice(3, 27), log.slice(31, 56), log.slice(3, 28), log.slice(2, 27)]) console.log(s, Date.parse(s), new Date(s).getTime());
for (const s of ["+002027-01-02T00:00:00Z", "-000001-01-01T00:00Z", "2027-01-02T10:20:30.123456789012345678901234567890Z", "2027-01-02T24:00Z", "2027-01-02T10:20é"]) console.log(s, Date.parse(("中" + s).slice(1)));
