// A function put on an object through `any`, read through an object type
// it was not proven to fit: wrapped in the property's function type (its
// arguments converted to `any`, its result checked), so the call goes
// through as in JS.
type T = { label?: string; onSelect?: () => void };
const src: { label: string } = { label: "b" };
const t: T = src;
console.log(t.label, t.onSelect);
const raw: any = { label: "c" };
raw.onSelect = (x: number) => x * 2;
const u = raw as T;
try {
  u.onSelect?.();
  console.log("called");
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
