function f(a: i32, b: i32 = 1, c: string): void {}
function g(a: i32, b: i32 = 2): i32 {
  return a + b;
}
g();
g(1, 2, 3);
function h(...xs: i32): void {}
function k(...xs: i32[]): void {}
k("a", 1);
const arr: i32[] = [1];
g(...arr);
const lam = (x: i32 = 1): i32 => x;
function m(x = y): void {}
