// Objects (and getter objects) for object types whose properties are of a
// recursive union (`StyleProp`): read by name, the values checked against
// the recursive type when read.
type TS = { color?: string; backgroundColor?: string; size?: number };
type SP = TS | false | null | undefined | readonly SP[];
interface DVS {
  side?: SP | null;
  lineAdded?: SP | null;
  indicatorAdded?: SP | null;
}
function styles() {
  return {
    get lineAdded() {
      return { backgroundColor: "green" };
    },
    get indicatorAdded() {
      return { color: "up" };
    },
  };
}
function show(s?: DVS) {
  console.log(JSON.stringify(s?.lineAdded), JSON.stringify(s?.indicatorAdded), s?.side);
}
show(styles());
interface D { a?: SP; b?: SP }
const mk = () => ({ a: [{ color: "r" }, false, [{ size: 2 }]] as SP, b: { color: "b" } });
const flat = (s: SP): string =>
  Array.isArray(s) ? s.map(flat).join(",") : s ? `${(s as TS).color ?? (s as TS).size}` : String(s);
function showD(d?: D) {
  console.log(flat(d?.a), flat(d?.b));
}
showD(mk());
const j = JSON.parse('[{"color":"x"},[false,null]]');
const v = j as SP;
console.log(Array.isArray(v));
