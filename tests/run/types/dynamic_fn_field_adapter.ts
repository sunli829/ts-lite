// Function-typed properties read by name from a dynamic object (built
// through `any`): adapted to the property's function type when read.
interface P {
  onLayout?: (e: { w: number }) => void;
  draw: (n: number, size: { width: number }) => string;
}
const out: any = {};
out.onLayout = (e: { w: number }) => console.log("layout", e.w);
out.draw = (n: number, size: { width: number }) => "draw " + n * size.width;
const p: P = out;
console.log(p.draw(2, { width: 3 }));
p.onLayout?.({ w: 4 });
const missing: P = { draw: out.draw };
console.log(missing.onLayout === undefined);

// Props merged from object literals and a spread, typed by the component.
function merge<Q extends object, R>(c: (props: Q) => R, ...parts: (Partial<Q> | (() => unknown))[]): R {
  const all: any = {};
  for (const part of parts) {
    const src: any = typeof part === "function" ? part() : part;
    for (const k in src) if (src[k] !== undefined) all[k] = src[k];
  }
  return c(all);
}
function Canvas(props: P): string {
  props.onLayout?.({ w: 5 });
  return props.draw(1, { width: 7 });
}
console.log(merge(Canvas, { onLayout: (e) => console.log("merged", e.w) }, () => ({ extra: 1 }), { draw: (n, s) => "d" + n * s.width }));

// `Partial<object>` is `{}`.
const none: Partial<object> = {};
console.log(Object.keys(none).length);
