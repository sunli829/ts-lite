// nsh-core/nshs#59: what was known of a property of an array ends when it is assigned.
const list: string[] & { meta?: { n: number }; error?: string } = ["a"];
if (list.error === undefined) {
  list.error = "late";
  console.log(list.error.toUpperCase());
}
if (!list.meta) {
  list.meta = { n: 1 };
  console.log(list.meta.n + 1);
}
list.meta = { n: 5 };
console.log(list.meta.n, Object.keys(list).join(), list.length);
list.error = undefined;
console.log(list.error === undefined, list.error ?? "none");
export {};
