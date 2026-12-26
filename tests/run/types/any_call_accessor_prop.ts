// A method call on an `any` value reads the property, then calls it: an
// accessor's function, a function field, a property added later.
const o: any = {};
Object.defineProperty(o, "ref", {
  get: (): any => (x: number): void => {
    console.log("ref", x);
  },
  enumerable: true,
});
o.ref(1);
const p: any = { cb: (x: number): void => console.log("cb", x) };
p.cb(2);
const q: any = {};
q.h = (x: number): void => console.log("h", x);
q.h(3);
try {
  o.missing(4);
} catch (e) {
  console.log("caught");
}
