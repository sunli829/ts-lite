// `any` / `unknown` cannot become an interface or object type (a dynamic
// object has no fixed layout); classes and primitives are checked at run time.
interface U {
  name: string;
}
class C {
  x = 1;
}
const a: any = JSON.parse('{"name":"a"}');
const u: U = a;
const us: U[] = a;
const un: U | null = a;
const v = a as U;
const t: [number, string] = a;
const k: unknown = new C();
const w = k as U;
function take(x: U): string {
  return x.name;
}
take(a);
// Allowed:
const c: C = a;
const n: number = a;
const p: U = JSON.parse('{"name":"b"}');
