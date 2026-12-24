// Methods of strings and arrays called on `any` values (as from
// `JSON.parse`): the value's kind tested at run time, the method of strings
// or of `any[]` called; a callback's declared parameter types checked
// against the `any` elements.
const a: any = JSON.parse("[1,2,3]");
a.push(4);
console.log(a.length, a.map((x: number) => x * 2).join(","));
const s: any = "a,b,c";
console.log(s.toUpperCase(), s.split(",").length, s.includes("b"), s.replace("a", "z"));
const nums: number[] = [3, 1, 2];
const held: any = nums;
console.log(held.map((x: number) => x + 1).join("-"), held.indexOf(2));
const strs: any = ["b", "a"];
console.log(strs.sort().join(""));
const custom: any = { push: (x: number) => "custom " + x };
console.log(custom.push(5));
const objs: any = JSON.parse('[{"n":1},{"n":2}]');
console.log(objs.filter((o: any) => o.n > 1).length);
let total = 0;
objs.forEach((o: any) => {
  total += o.n;
});
console.log(total);
const out: any = [];
out.push("x");
out.unshift("w");
console.log(out.join(""));
const typed: any[] = JSON.parse("[5,6]");
console.log(typed.map((x: number) => x - 1).join(","));
