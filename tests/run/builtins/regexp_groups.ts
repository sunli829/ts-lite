// Groups of a regular expression match read as `string`; a group that
// did not take part throws, unless `undefined` is expected there.
const m = /(\w+)(?:=(\d+))?/.exec("width")!;
const word: string = m[1];
const value: string = m[2] ?? "none";
console.log(m[0], word, value, m[2] === undefined, m[2] ? "set" : "unset");
const [, key, num] = /(\w+)=(\d+)/.exec("a=5")!;
console.log(key, num);
try {
  const v: string = m[2];
  console.log("read", v);
} catch (e) {
  if (e instanceof TypeError) console.log("TypeError");
}
