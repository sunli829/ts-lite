// An `any` (JSON) object passed as an interface to parameters, unions,
// class fields, arrays and async results.
interface Row { id: number; name: string; meta?: Record<string, string> }
function show(r: Row): string { return r.name + r.id + (r.meta?.k ?? "-"); }
const raw: any = JSON.parse('{"id":1,"name":"a","meta":{"k":"v"}}');
console.log(show(raw));
let maybe: Row | undefined = raw;
console.log(maybe?.meta?.k);
class Box { row: Row; constructor(r: any) { this.row = r; } }
const b = new Box(raw);
console.log(b.row.meta?.k, b.row.meta === b.row.meta);
const list: Row[] = [raw, raw];
console.log(list.length, list[1].name);
async function load(): Promise<Row> { return JSON.parse('{"id":2,"name":"b"}'); }
load().then(r => console.log(r.id, r.name));
