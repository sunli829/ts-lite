// A module variable a closure or a function of the module assigns is not
// narrowed by its initializer (as in TypeScript): it may have changed by
// any call.
interface Sink {
  go(): void;
}
let sink: Sink | null = null;
function install(f: (s: Sink) => void): void {
  f({ go: (): void => console.log("go") });
}
install((s: Sink): void => {
  sink = s;
});
const s = sink!;
s.go();
let n: number | null = null;
[1].forEach((x: number): void => {
  n = x;
});
console.log(n);
let label: string | undefined = undefined;
function setLabel(v: string): void {
  label = v;
}
setLabel("set");
console.log(label ?? "none");
