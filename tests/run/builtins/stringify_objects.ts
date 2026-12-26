// `String(x)`, `"" + x` and templates call `toString()` of objects, also
// when the value's type is `unknown`; arrays join their elements' strings.
class P {
  toString() {
    return "P!";
  }
}
try {
  throw new TypeError("boom");
} catch (e) {
  console.log(String(e), "" + e, `${e}`);
}
const err: unknown = new RangeError("x");
console.log(String(err));
const u: unknown = new P();
console.log(String(u), "" + u);
const o: unknown = { a: 1 };
console.log(String(o));
console.log(String(new Error()), String(new Error("m")));
const e = new Error("m");
e.name = "";
console.log(String(e));
console.log(String([new P(), new P()]), `${[1, [2, 3]]}`);
const a: (number | null | undefined)[] = [null, undefined, 1];
console.log(String(a), a.join("-"));
console.log(String([new Error("a"), new TypeError("b")]));
