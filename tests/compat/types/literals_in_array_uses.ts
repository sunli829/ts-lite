// nsh-core/nshs#61: the same array, also when the function keeps it.
type Step = { x: number } | { y: number };
const steps = (n: number) => [{ x: n }, { y: n }];
interface Style { transform?: string | Step[]; id: number }
const style = (n: number): Style => ({ transform: steps(n), id: n });
console.log(JSON.stringify(style(1)));
function use(...xs: Step[]) { return xs.length; }
console.log(use(...steps(1)));
const m = new Map<string, Step[]>(); m.set("a", steps(2)); console.log(JSON.stringify(m.get("a")));
const nested: Step[][] = [steps(1), steps(2)]; console.log(JSON.stringify(nested));
const p = async (): Promise<Step[]> => steps(4);
p().then((s) => console.log(JSON.stringify(s)));
const r = steps(1).map((s): Step => s); console.log(r.length);
const fn: (n: number) => Step[] = steps; console.log(JSON.stringify(fn(9)));
