// `for...in` and `Object.keys` over `any` values: their own keys at run
// time (fields, dynamic properties, array indices).
function show(v: any): string {
  const out: string[] = [];
  for (const k in v) out.push(k + "=" + String(v[k]));
  return out.join(",") + " | " + Object.keys(v).join(",");
}
console.log(show({ padding: 12, color: "red" }));
const r: Record<string, number> = { x: 1, y: 2 };
console.log(show(r));
console.log(show([5, 6]));
const j: any = JSON.parse('{"a":1,"b":"t"}');
console.log(show(j));
