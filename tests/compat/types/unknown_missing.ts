// A missing optional property of type `unknown` (nsh-core/nshs#50)
interface W {
  value: number;
  label?: unknown;
}
const o = { value: 2 };
const w: W = o;
console.log(w.value, w.label === undefined);
w.value = 3;
console.log(o.value);
const show = (x: W): string => typeof x.label + ":" + String(x.label);
console.log(show(o), show({ value: 4 }), show({ value: 4, label: null }));
export {};
