interface TextStyle { color?: string; backgroundColor?: string }
interface D1 { lineAdded?: TextStyle | null; side?: TextStyle | null }
let tone = "green";
const o = { get lineAdded() { return { backgroundColor: tone }; } };
const d: D1 = o;
console.log(d.lineAdded?.backgroundColor);
const o2 = { lineAdded: { backgroundColor: tone } };
const d2: D1 = o2;
console.log(d2.lineAdded?.backgroundColor);
