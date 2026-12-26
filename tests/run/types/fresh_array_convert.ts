// A new array of object literals converted, element by element, to an
// array of an interface (nothing else refers to it).
interface Touchdown { x: number; y: number }
function sig<T>(v: T): T { return v; }
const tds = sig<Touchdown[]>(Array.from({ length: 2 }, (_, i) => ({ x: i, y: 1 })).concat([{ x: 9, y: 9 }]));
const total = tds.reduce((a, p) => a + p.x * p.y, 0);
console.log(tds.length, total);
