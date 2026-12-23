// Variables closures assign are narrowed; a conditional of literals keeps
// them for a literal union target. (A `null` read as a number counts as NaN,
// not 0 as in JavaScript: docs/ts-differences.md.)
function make(): (x: number) => number {
  let handle: 0 | 1 | null = null;
  return (x: number) => {
    handle = x > 1 ? 1 : 0;
    if (x > 5) handle = null;
    if (handle === null) return -1;
    return handle * 10;
  };
}
const f = make();
console.log(f(0), f(2), f(9));
let v: number | null = 3;
const reset = () => { v = null; };
if (v !== null) {
  const before = v + 1;
  reset();
  try {
    console.log(before, v + 1);
  } catch (e) {
    if (e instanceof TypeError) console.log(before, "TypeError");
  }
}
