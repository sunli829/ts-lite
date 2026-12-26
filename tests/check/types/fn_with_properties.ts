// Functions with properties: a call signature with other members, or a
// function type intersected with an object type (the hidden member `#call`).
interface Comp {
  (n: number): string;
  open(): number;
  readonly label: string;
}
declare const W: Comp;
declare const C: ((n: number) => string) & { x: number };
function use(): void {
  const s: string = W(1);
  const k: number = W.open();
  const f: (n: number) => string = W;
  const t: string = C(2) + C.x;
  const g: (n: number) => string = C;
  const bad: number = W(1);
  W("x");
}
console.log(typeof use);
