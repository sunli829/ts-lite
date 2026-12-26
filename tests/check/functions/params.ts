function f(a: number, b: number = 1, c: string): void {}
function g(a: number, b: number = 2): number {
  return a + b;
}
g();
g(1, 2, 3);
function h(...xs: number): void {}
function k(...xs: number[]): void {}
k("a", 1);
const arr: number[] = [1];
g(...arr);
const lam = (x: number = 1): number => x;
function m(x = y): void {}
