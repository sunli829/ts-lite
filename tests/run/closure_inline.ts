// Calls of known closures that may be inlined must keep their meaning.

function compose(f: (x: i32) => i32, g: (x: i32) => i32): (x: i32) => i32 {
  return (x: i32): i32 => g(f(x));
}
const inc = (x: i32): i32 => x + 1;
const dbl = (x: i32): i32 => x * 2;
const h = compose(inc, dbl);
let acc: i32 = 0;
for (let i: i32 = 0; i < 5; i++) {
  acc = h(acc + i);
}
print("compose: " + acc);

// A captured variable that changes after the closure is created (boxed).
let base: i32 = 10;
const addBase = (x: i32): i32 => x + base;
print("before: " + addBase(1));
base = 20;
print("after: " + addBase(1));

// A closure variable that is reassigned is not a known closure.
let op = (x: i32): i32 => x + 100;
let r1 = op(1);
op = (x: i32): i32 => x - 100;
print("reassigned: " + r1 + " " + op(1));

// A closure that may fail keeps its frame in the stack trace.
function divider(d: i32): (x: i32) => i32 {
  return (x: i32): i32 => x / d;
}
const byZero = divider(0);
try {
  print("" + byZero(5));
} catch (e) {
  print(e.name + ": " + e.message);
  print(e.stack);
}

// Closures that allocate, and nested captures.
class Pt {
  constructor(public x: number, public y: number) {}
}
function maker(dx: number): (p: Pt) => Pt {
  return (p: Pt): Pt => new Pt(p.x + dx, p.y);
}
const shift = maker(1.5);
let p = new Pt(0, 2);
for (let i: i32 = 0; i < 4; i++) {
  p = shift(p);
}
print("pt: " + p.x + "," + p.y);
function adder(a: i32): (b: i32) => (c: i32) => i32 {
  return (b: i32): ((c: i32) => i32) => (c: i32): i32 => a + b + c;
}
print("nested: " + adder(1)(20)(300));
