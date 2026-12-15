// `String`, `String.raw` / `fromCharCode` / `fromCodePoint` and `console`
// from the prelude; `typeof` and printing of bigints and symbols seen
// through `unknown` or a union.

console.log(String(4.5), String(null), String(undefined), String([1, 2]), String(10n), String(true));
console.log(String.fromCharCode(72, 105), String.fromCodePoint(0x1f600), String.fromCharCode() === "");
const codes = [97, 98];
console.log(String.fromCharCode(...codes));
const who = "w";
console.log(String.raw`a\n${who}b\t${1 + 1}`, String.raw`plain`);

console.log("x", 1, 5n, -12345678901234567890n, 10000000n, Symbol("q"), { a: [1n] }, undefined, null);
console.log();
console.info("info");
const log = console.log;
log("via value", 3);
[1, 2].forEach((x) => console.log(x));

const big: unknown = 7n;
const sym: unknown = Symbol("k");
const u: string | bigint = Math.random() > 2 ? "a" : -3n;
console.log(typeof big, typeof sym, typeof u, [big, sym, u]);
