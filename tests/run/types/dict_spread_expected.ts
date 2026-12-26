function bind(b: Record<string, (e: { keystroke: string }) => void>): number { let n = 0; for (const k in b) { b[k]({ keystroke: k }); n++; } return n; }
const tools = [{ key: "a", id: 1 }, { key: "b", id: 2 }];
let picked = 0;
const pick = (id: number) => { picked += id; };
const undo = () => { picked += 10; };
console.log(bind({ ...Object.fromEntries(tools.map((t) => [t.key, () => pick(t.id)])), "mod+z": undo }), picked);
