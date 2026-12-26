// `as` to an object type with optional properties the class does not
// declare: they are read and written by name, from the object's dynamic
// area, and checked against the declared type (design doc 11.17).
class FsError extends Error {
  code = "ENOENT";
}
class E42 extends Error {
  code = 42;
}

function fail(): never {
  throw new FsError("nope");
}

try {
  fail();
} catch (err) {
  console.log((err as { code?: string }).code);
  const c = err as { message: string; code?: string };
  console.log(c.message, c.code);
}
console.log((new Error("x") as { code?: string }).code);

// A value of the wrong type is a TypeError (TypeScript does not check).
try {
  throw new E42("m");
} catch (err) {
  try {
    console.log((err as { code?: string }).code);
  } catch (e) {
    console.log("TypeError:", (e as Error).message);
  }
}

// An interface opened by `as`: calls through it are not made direct to
// its only implementing class.
interface Named {
  name: string;
  tag?: string;
  describe(): string;
}
class A {
  name = "a";
  tag: string | undefined = "t";
  describe(): string {
    return "A:" + this.name;
  }
}
class B {
  name = "b";
  describe(): string {
    return "B:" + this.name;
  }
}
function show(n: Named): string {
  return n.describe() + " " + n.tag;
}
let out = "";
for (let i = 0; i < 2000; i++) {
  out = show(new A()) + " | " + show(new B() as Named);
}
console.log(out);
const b = new B() as Named;
b.tag = "late";
b.name = "bb";
console.log(show(b));
