// Branches on `===` and `!==` of strings, with literals on either side, strings
// made at run time, and values that are missing.
type K = "x" | "yy" | "ž";

function kind(s: string | null | undefined): string {
  if (s === "x") return "one";
  if ("yy" === s) return "two";
  if (s !== "ž") return s === undefined ? "missing" : s === null ? "null" : "other";
  return "wide";
}

function same(a: string | undefined, b: string | undefined): boolean {
  if (a === b) return true;
  return false;
}

function differ(a: string | undefined, b: string | undefined): number {
  let n = 0;
  for (let i = 0; i < 3; i++) if (a !== b) n++;
  return n;
}

const list: string[] = ["x", "y" + "y", String.fromCharCode(0x17e), "", "yx"];
for (let i = 0; i <= list.length; i++) console.log(i, kind(list[i]));
console.log(kind(null), kind(undefined), kind("y".repeat(2)));
console.log(same(list[9], undefined), same(list[9], "x"), same("x", list[9]), same(list[9], list[8]));
console.log(same("ab" + list[3], "a" + "b"), same("ž" + "a", "ž" + "b"), same("", undefined));
console.log(differ("x", list[0]), differ("x", list[9]), differ(list[9], list[9]), differ("yx", "yy"));

// The same key read and written, which may name nothing.
const o = { x: 1, yy: 2, ž: 3 };
const keys: K[] = ["x", "yy", "ž"];
for (let i = 0; i < 6; i++) {
  const k = keys[i % 3];
  o[k] = o[k] + i;
}
console.log(o.x, o.yy, o.ž, o[keys[7]]);

// Both ends of a loop on a string.
let s = "";
while (s !== "aaa") s += "a";
do s = s.slice(1);
while (s === "aa");
console.log(s);

// Variables that only code that did not run assigns.
function unset(c: boolean, n: number): string {
  if (c) {
    var s = "a" + n;
  }
  return s === "yy" ? "yy" : s !== "a1" ? "no" : "a1";
}
console.log(unset(false, 1), unset(true, 1), unset(true, 2));

function unsetLiteral(c: boolean, t: string): string {
  if (c) {
    var s = "x";
  }
  return s === t ? "same" : "not";
}
console.log(unsetLiteral(false, "x"), unsetLiteral(true, "x"), unsetLiteral(false, list[9]));

function unsetInLoop(n: number): number {
  let m = 0;
  for (let i = 0; i < n; i++) {
    if (i > 2500) {
      var s = "a" + (i % 2);
    }
    if (s === "a1") m++;
    if (s !== "a0") m += 2;
  }
  return m;
}
console.log(unsetInLoop(0), unsetInLoop(10), unsetInLoop(5000));

// Neither side can be missing; a loop long enough to be compiled while it runs.
function made(n: number): number {
  let m = 0;
  for (let i = 0; i < n; i++) {
    const t = "k" + (i % 3);
    if (t === "k1") m++;
    else if (t !== "k2") m += 3;
    if (t === "k" + 2) m += 5;
  }
  return m;
}
console.log(made(6), made(20000));
