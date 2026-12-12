// Dynamic objects: object literals in an `any` context.

const o: any = { name: "box", size: 3 };
print(o.name + " " + o.size + " " + o.missing + " " + typeof o);
o.size = o.size + 1;
o.color = "red";
o.tags = ["a", "b"];
print(o.size + " " + o.color + " " + o.tags.length + " " + o.tags[1]);
print("" + delete o.color + " " + o.color + " " + o.name + " " + delete o.nothing);
o.color = "blue";
print(o.color + " " + o.size);

// Objects built the same way share a shape; the inline caches see both.
function area(r: any): number {
  return r.w * r.h;
}
let total = 0;
for (let i: i32 = 0; i < 10; i++) {
  const r: any = { w: i, h: 2 };
  total += area(r);
}
const other: any = { h: 5, w: 5 };
print("" + total + " " + area(other));

// Function-valued properties are methods.
let calls: i32 = 0;
const counter: any = {
  step: 2,
  next: (by: i32): i32 => {
    calls += by;
    return calls;
  },
};
print("" + counter.next(1) + " " + counter.next(counter.step) + " " + calls);

// Passed to `any` parameters and nested.
function describe(x: any): string {
  return x.kind + ":" + x.inner.value;
}
print(describe({ kind: "k", inner: { value: 42 } }));

// Many properties, added and deleted in a loop (with garbage).
const bag: any = {};
for (let i: i32 = 0; i < 50; i++) {
  bag.last = "v" + i;
  bag.count = i;
  if (i % 10 == 0) {
    delete bag.last;
  }
}
print(bag.last + " " + bag.count);

// Errors.
const cls: any = new Error("e");
for (const bad of ["delete class field", "call missing", "call non-function", "null prop"]) {
  try {
    if (bad == "delete class field") {
      delete cls.message;
    } else if (bad == "call missing") {
      o.fly();
    } else if (bad == "call non-function") {
      o.size();
    } else {
      const n: any = null;
      print(n.x);
    }
    print(bad + ": no error");
  } catch (e) {
    print(bad + ": " + e.name + ": " + e.message);
  }
}

// One cache site seeing class instances, dynamic objects of different
// shapes (with `x` in different slots), and writes that hit or miss.
class HasX {
  constructor(public x: number) {}
}
function readX(o: any): number {
  const x: number = o.x;
  return x;
}
function bumpX(o: any): void {
  o.x = readX(o) + 1;
}
const mixed: any[] = [new HasX(1), { x: 2 }, { y: 0, x: 3 }, new HasX(4), { x: 5 }];
let xs = 0;
for (let round: i32 = 0; round < 3; round++) {
  for (const m of mixed) {
    bumpX(m);
    xs += readX(m);
  }
}
print("mixed sites: " + xs);
const late: any = { x: 1 };
late.y = 2;
print("after a transition: " + readX(late) + " " + late.y);
try {
  readX(null);
} catch (e) {
  print(e.name + ": " + e.message);
}
