// `Number`, `Boolean`, the global number functions and `performance.now`
// (standard library prelude `number.ts`).

print(`${Number("42")} ${Number(true)} ${Number(null)} ${Number("x")} ${Number(3n)}`);
print(`${Number.MAX_SAFE_INTEGER} ${Number.EPSILON} ${Number.NaN} ${Number.POSITIVE_INFINITY}`);
print(`${Number.isNaN(NaN)} ${Number.isNaN("a")} ${Number.isInteger(4)} ${Number.isInteger(4.5)}`);
print(`${Number.isSafeInteger(2 ** 53)} ${Number.isFinite("1")} ${Number.isFinite(1)}`);
print(`${isNaN(NaN)} ${isFinite(1 / 0)} ${parseInt("ff", 16)} ${parseInt("  12px")} ${parseFloat("3.5e2x")}`);
print(`${Number.parseInt("0x1f")} ${Number.parseFloat(".5")} ${parseInt("z", 36)} ${parseInt("12", 0)}`);
print(`${Boolean(0)} ${Boolean("a")} ${[0, 1, "", "b"].filter(Boolean).length}`);
print(`${typeof performance.now()} ${performance.now() >= 0}`);

// As values (generic functions adapted to the callback's parameters).
const conv = ["1", "2.5"].map(Number);
print(conv.join(","));
const u: unknown = "5";
let i = 7;
print(`${Number(u) + 1} ${Number(i) / 2}`);
