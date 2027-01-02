// Variables a loop assigns after a function in it is made (also a `for...in`), or that live longer than one time around.
const fs: (() => number)[] = [];
let a: string | undefined = "a";
for (let i = 0; i < 2; i++) {
  if (a !== undefined) fs.push(() => a.length);
  a = undefined;
}
for (const s of ["x"]) {
  let b: string | undefined = s;
  for (let j = 0; j < 2; j++) {
    if (b !== undefined) fs.push(() => b.length);
    b = undefined;
  }
}
for (const s of ["x"]) {
  let d: string | undefined = s;
  fs.push(() => d.length);
  d = undefined;
}
for (const s of ["x"]) {
  var e: string | undefined = s;
  fs.push(() => e.length);
  e = undefined;
}
const o = { a: 1, b: 2 };
for (let i = 0; i < 1; i++) {
  let g: string | undefined;
  for (const k in o) {
    g = k === "a" ? k : undefined;
    if (g !== undefined) fs.push(() => g.length);
  }
}
let h: string | undefined;
for (const k in o) {
  h = k === "a" ? k : undefined;
  if (h !== undefined) fs.push(() => h.length);
}
let m: string | undefined;
for (const s of ["a", undefined]) {
  switch ((m = s)) {
    case "z":
      break;
    default:
      let m = 1;
  }
  if (m !== undefined) fs.push(() => m.length);
}
export {};
