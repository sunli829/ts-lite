// nsh-core/nshs#59: an array's own properties are listed after its elements.
type Result<T> = T & { error?: string };
const list: Result<string[]> = ["a", "b"];
list.error = "late";
for (const key in list) console.log(key);
const plain: string[] = list;
for (const key in plain) console.log(key, key in plain);
console.log(Object.keys(plain).join(), Object.keys(list).length, plain.length);
const count = (xs: readonly unknown[]): number => {
  let n = 0;
  for (const _ in xs) n++;
  return n;
};
console.log(count(list), count(["x"]), count([]));
for (const key in [10, 20]) console.log(typeof key, key);
list.push("c");
let seen = "";
for (const key in list) {
  if (key === "1") continue;
  seen += key + ";";
}
console.log(seen, JSON.stringify(list));
export {};
