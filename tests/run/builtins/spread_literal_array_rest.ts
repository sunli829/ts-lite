const D = { cloud: { margin: [18.0, 19.5, -2.1] } } as const;
const rows = () => D.cloud.margin.map((m, i) => ({ i, margin: m }));
console.log(Math.max(...rows().map((d) => d.margin)));
const xs = rows().map((d) => d.margin);
const ys: readonly number[] = xs;
console.log(ys.length);
function f(...n: number[]) { return n.length; }
console.log(f(...xs));
const day = new Date(Date.UTC(2026, 9, 30));
const days: Date[] = [];
days.unshift(new Date(day));
console.log(days[0].getTime() === day.getTime());
