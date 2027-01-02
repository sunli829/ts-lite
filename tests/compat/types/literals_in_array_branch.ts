type Step = { x: number } | { y: number };
const steps = (n: number) => [{ x: n }, { y: n }];
const on = true as boolean;
const t: string | Step[] = on ? steps(1) : "none";
console.log(JSON.stringify(t));
export {};
