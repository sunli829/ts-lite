// Lists of names so long that garbage is collected while they are made.
const xs = new Array<string>(200000).fill("a");
let bad = 0;
for (let round = 0; round < 4; round++) {
  const keys = Object.keys(xs);
  for (let i = 0; i < keys.length; i += 7) if (Number(keys[i]) !== i) bad++;
  Object.keys(xs);
}
console.log(bad, Object.keys(xs)[199999]);
let n = 0;
let last = "";
for (const k in xs) {
  n += k.length;
  last = k;
}
console.log(n, last);
for (const len of [0, 1, 9, 10, 11, 100, 1000, 1024, 1025, 10001]) {
  const keys = Object.keys(new Array<number>(len).fill(0));
  console.log(len, keys.length, keys[len - 1], keys.slice(8, 12).join());
}
