// A plain object for an object type whose property is of a recursive union
// (`StyleProp`): read by name, the value checked when read.
type TS = { color?: string; backgroundColor?: string };
type SP = TS | false | null | undefined | readonly SP[];
interface D2 { lineAdded?: SP }
const p = () => ({ lineAdded: { backgroundColor: "blue" } });
function s2(s?: D2) {
  return JSON.stringify(s?.lineAdded);
}
console.log(s2(p()));
