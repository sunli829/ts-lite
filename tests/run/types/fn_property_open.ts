// Objects lacking optional function-typed properties (`onSelect?: () => void`)
// used as such object types: read by name, the functions only from the
// classes whose fields hold them (otherwise `undefined`, or a TypeError).
type Item = { type: "sep" } | { label?: string; onSelect?: () => void };
function run(items: readonly (Item | false)[]): void {
  for (const it of items) {
    if (it && !("type" in it)) {
      console.log(it.label);
      it.onSelect?.();
    }
  }
}
const withFn: { label: string; onSelect: () => void } = { label: "a", onSelect: () => console.log("selected a") };
const without: { label: string } = { label: "b" };
run([withFn, without, false, { type: "sep" }]);
