// Array methods (standard library S3).

const xs = [5, 3, 8, 1, 9, 2];
print(xs.map((x) => x * 10).join(",") + " | " + xs.filter((x) => x % 2 === 1).join(" "));
print("" + xs.reduce((a, x) => a + x, 0) + " " + xs.reduce((a, x) => (x > a ? x : a)) + " " + xs.reduceRight((acc, x) => acc + x, ""));
let seen = "";
xs.forEach((x, i) => {
  seen += i + ":" + x + " ";
});
print(seen);
print("" + xs.find((x) => x > 4) + " " + xs.find((x) => x > 100) + " " + xs.findIndex((x) => x === 8) + " " + xs.findLast((x) => x < 5) + " " + xs.findLastIndex((x) => x > 100));
print("" + xs.some((x) => x > 8) + " " + xs.every((x) => x > 0) + " " + xs.indexOf(8) + " " + xs.lastIndexOf(5) + " " + xs.includes(9) + " " + [NaN].includes(NaN) + " " + [NaN].indexOf(NaN));
print(xs.slice(1, 3).join() + " " + xs.slice(-2).join() + " " + xs.concat([7, 7], [0]).join("") + " " + xs.at(-1) + " " + xs.at(10));
const sorted = xs.slice().sort((a, b) => a - b);
print(sorted.join(" ") + " | " + xs.join(" ") + " | " + [10, 9, 1, 100].sort().join(" "));
const words = ["pear", "fig", "apple", "kiwi"];
print(words.sort((a, b) => a.length - b.length).join(" ") + " | " + ["b", "a", "c"].reverse().join(""));
const ys = [1, 2, 3, 4, 5];
const removed = ys.splice(1, 2, 20, 30, 40);
print(ys.join() + " / " + removed.join() + " / " + ys.splice(-1).join() + " / " + ys.join());
print("" + ys.shift() + " " + ys.unshift(-1, 0) + " " + ys.join() + " " + ([] as number[]).shift());
print(([] as number[]).concat([1, 2]).fill(0).join() + " " + [1, 2, 3, 4].fill(9, 1, 3).join());
print([[1, 2], [3], [] as number[]].flat().join() + " " + ["a b", "c"].flatMap((s) => s.split(" ")).join("|"));
print([1, 2, 3].toString() + " " + ["x", "y"].join("") + " " + [1.5, 2.25].map((x) => x.toFixed(1)).join(";"));
class P {
  constructor(public name: string, public age: number) {}
}
const people = [new P("ann", 30), new P("bob", 25), new P("cy", 30)];
print(people.filter((p) => p.age === 30).map((p) => p.name).join(",") + " " + people.sort((a, b) => a.age - b.age)[0].name);
try {
  ([] as number[]).reduce((a, b) => a + b);
} catch (e) {
  print(e.name + ": " + e.message);
}
