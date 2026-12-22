const f = (x) => x;
const g: (x: number) => number = (x: string) => 1;
const h = () => 1;
const s: string = h();
let n = 5;
n(1);
function rec(): void {
  const r = function self() {
    return self();
  };
}
function k(): void {
  const c = 1;
  const m = () => {
    c = 2;
  };
}
const wrong: (a: number) => void = (a: number, b: number) => {};
