console.log("" + [1, 2], `${[3, 4]}`);
const nested: (number | null)[][] = [[1, null], [2]];
console.log(`${nested}`, "x" + [true, false], String([1.5, 2]));
class P { constructor(public x: number) {} toString() { return `P(${this.x})`; } }
console.log(`${new P(3)}`, "" + new P(4), `${{ a: 1 }}`);
const empty: string[] = [];
console.log(`[${empty}]`, `${["a", "b"]}`);
console.log(typeof globalThis);
globalThis.console.log(globalThis.Math.max(1, 2), globalThis.JSON.stringify([1]));
let counter = 5;
function bump() { return globalThis.String(counter); }
console.log(bump(), globalThis.parseInt("42"));
