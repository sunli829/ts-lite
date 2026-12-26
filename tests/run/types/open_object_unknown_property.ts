// An object without an optional property of type `unknown` used as the
// type that has it (the property read by name: `undefined`).
interface Props {
  label?: string;
  value?: unknown;
}
const extra = { label: "chart" };
const p: Props = extra;
console.log(p.label, p.value === undefined);
function merge<P extends object>(...parts: (Partial<P> | (() => unknown))[]): number {
  return parts.length;
}
console.log(merge<Props>(extra, () => 1));
