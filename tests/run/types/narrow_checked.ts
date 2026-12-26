// A narrowed field or module variable may be changed by a call; reading it
// afterwards sees the new value, as in JavaScript (`undefined` gives the
// usual TypeError), except where the slot cannot hold it (a number in a
// `string` slot is a TypeError at the narrowing).
interface Box {
  v: string | undefined;
  w: string | number;
  f: ((x: number) => number) | undefined;
}
const box: Box = { v: "abc", w: "str", f: (x: number) => x + 1 };
function clear(): void {
  box.v = undefined;
  box.w = 5;
  box.f = undefined;
}
function restore(): void {
  box.v = "abc";
  box.w = "str";
  box.f = (x: number) => x + 1;
}
function viaParam(b: Box): void {
  if (b.v !== undefined) {
    console.log(b.v.length);
    clear();
    try {
      console.log(b.v.length);
    } catch (e) {
      console.log("v: " + e.message);
    }
  }
  restore();
  if (typeof b.w === "string") {
    clear();
    try {
      console.log(b.w.length);
    } catch (e) {
      console.log("w: " + e.message);
    }
  }
  restore();
  if (b.f) {
    clear();
    try {
      console.log(b.f(1));
    } catch (e) {
      console.log("f: " + e.message);
    }
  }
}
viaParam(box);
restore();
if (box.f) {
  console.log(box.f(2));
  clear();
  try {
    console.log(box.f(3));
  } catch (e) {
    console.log("global f: " + e.message);
  }
}
