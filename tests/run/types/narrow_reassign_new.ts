// `else if ((m = ...))` narrows the newly assigned value; `new` takes its
// type arguments from the expected type.
function kinds(s: string): string {
  let m: RegExpExecArray | null;
  if ((m = /^a(b)/.exec(s))) return "ab" + m.index;
  else if ((m = /^c(d)/.exec(s))) return "cd" + m.index;
  return "none";
}
console.log(kinds("ab"), kinds("cd"), kinds("x"));
interface Model2 { types: Map<string, number> }
const a: Map<string, number> = new Map();
type T = Model2["types"];
const b: T = new Map();
const c: Model2["types"] = new Map();
console.log(a.size, b.size, c.size);
