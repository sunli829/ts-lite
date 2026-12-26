interface S { x: number; tag?: string }
class T { x = 0; get tag(): string { return "t"; } }
const a = { x: 1 };
const s: S = a;
console.log(s.tag);
s.tag = "set";
console.log(s.tag, JSON.stringify(a));
const t: S = new T();
console.log(t.tag);
