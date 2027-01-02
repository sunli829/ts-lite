// The names `for...in` and `Object.keys` list for the elements of an array, over each change of length.
const names = (n: number): string[] => {
  const xs: number[] = [];
  for (let i = 0; i < n; i++) xs.push(i);
  const out: string[] = [];
  for (const k in xs) out.push(k);
  return out;
};
for (const n of [0, 1, 9, 10, 11, 20]) console.log(names(n).join());
for (const n of [99, 100, 101, 1001]) {
  const all = names(n);
  let wrong = 0;
  all.forEach((k, i) => {
    if (k !== String(i) || k.length !== `${i}`.length) wrong++;
  });
  console.log(all.length, all[n - 1], all.slice(-3).join(), wrong);
}
const bytes: boolean[] = [true, false];
console.log(Object.keys(bytes).join(), Object.keys(["x"]).length, Object.keys([]).length);

// A first element of each kind of string.
type Row = [string, ...(string | number)[]];
const long = "a long enough text";
const rows: Row[] = [
  ["a", 1],
  ["", 2],
  ["\u4e2d\u6587", 3],
  [long + names(3).join("-"), 4],
  [long.slice(2), 5],
];
for (let turn = 0; turn < 3; turn++) {
  let n = 0;
  for (const row of rows) n += row[0].length + row[0].toUpperCase().length;
  console.log(n, rows.map((row) => row[0].charAt(0)).join("|"));
}
const missing = [undefined as unknown as string, 1] as Row;
console.log(missing[0] === undefined, missing[0] ?? "none");
export {};
