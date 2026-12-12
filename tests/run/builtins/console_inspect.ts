class Point { constructor(public x: number, public y: number) {} }
class Stack<T> { items: T[] = []; }
class MyErr extends Error { constructor(m: string) { super(m); this.name = "MyErr"; } }
const s = new Stack<string>(); s.items.push("a", "b");
console.log({ a: 1, b: "x" }, [1, 2], [] as number[], {});
console.log(new Point(1, 2), s, -0, 0, 1.5, true, null);
console.log([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27]);
console.log(["apple", "banana", "cherry", "date", "elderberry", "fig", "grape", "honeydew"]);
console.log({ name: "a long name here", nested: { deep: { deeper: { deepest: 1 } } }, list: [[[1, 2]], [[3]]], matrix: [[[[1]]]] });
console.log({ "key-with-dash": 1, ok_key: "it's", q: 'say "hi"' });
console.log(new Map<string, number>([["a", 1], ["b", 2]]), new Set<number>([1, 2]));
const big: number[] = [];
for (let i = 0; i < 120; i++) big.push(i);
console.log(big);
const words: string[] = [];
for (let i = 0; i < 30; i++) words.push("w" + i);
console.log(words);
console.log({ alpha: "aaaaaaaaaaaaaaaa", beta: "bbbbbbbbbbbbbbbbbbb", gamma: "ccccccccccccccccccc", delta: 1 });
console.log([{ id: 1, tags: ["x", "y"] }, { id: 2, tags: [] as string[] }]);
const e = new MyErr("boom");
console.log("err:", e.message, typeof e);
console.log("mixed", 1, "two", [3]);
const o = { b: 1, a: 2 };
console.log(JSON.stringify(o), Object.keys(o).join());
for (const k in o) console.log(k);
