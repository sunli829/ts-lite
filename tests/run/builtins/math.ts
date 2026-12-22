// Math and Number (standard library S1).

print("" + Math.sqrt(2) + " " + Math.floor(-2.5) + " " + Math.ceil(-2.5) + " " + Math.trunc(-2.7));
print("" + Math.abs(-3) + " " + Math.round(2.5) + " " + Math.round(-2.5) + " " + Math.round(0.49999999999999994));
print("" + Math.min(3, 1, 2) + " " + Math.max(3, 1, 2) + " " + Math.max() + " " + Math.min());
print("" + Math.min(0, -0) + " " + (1 / Math.min(0, -0)) + " " + (1 / Math.max(-0, 0)) + " " + Math.max(1, NaN));
print("" + Math.pow(2, 10) + " " + Math.pow(1, NaN) + " " + Math.pow(1, Infinity) + " " + Math.sign(-5));
print("" + Math.hypot(3, 4) + " " + Math.hypot(1, 2, 2) + " " + Math.cbrt(27) + " " + Math.log2(8));
print("" + Math.atan2(1, 1) * 4 + " " + Math.exp(0) + " " + Math.log(Math.E) + " " + Math.log10(1000));
print("" + Math.PI + " " + Math.SQRT2 + " " + Math.fround(5.5) + " " + Math.fround(5.05));
const r = Math.random();
print("" + (r >= 0 && r < 1));
let inLoop = 0;
for (let i = 0; i < 1000; i++) inLoop += Math.sqrt(i) + Math.sin(i);
print("loop " + Math.floor(inLoop));
print("" + isNaN(NaN) + " " + isNaN(1) + " " + isFinite(Infinity) + " " + isFinite(1e308));
print("" + Number.isInteger(5) + " " + Number.isInteger(5.5) + " " + Number.isInteger(Infinity) + " " + Number.isSafeInteger(2 ** 53));
print("" + Number.MAX_SAFE_INTEGER + " " + Number.EPSILON + " " + Number.isNaN(0 / 0));
const n: number = 7;
print("" + Math.max(n, 3.5) + " " + Math.floor(n / 2));

// `Math` functions as values (the prelude's `namespace Math`).
const sqrt = Math.sqrt;
print("" + sqrt(81) + " " + [1, 4, 9].map(Math.sqrt).join(",") + " " + [2.5, -2.5].map(Math.round).join(","));
const big: (...xs: number[]) => number = Math.max;
print("" + big(1, 7, 3) + " " + big());
const xs = [4, 8, 1];
print("" + Math.max(...xs) + " " + Math.min(0, ...xs) + " " + Math.hypot(...[3, 4]));
