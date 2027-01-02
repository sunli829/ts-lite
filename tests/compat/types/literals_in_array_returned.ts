// nsh-core/nshs#61
type Step = { x: number } | { y: number } | { scale: number };
const steps = (n: number) => [{ x: n }, { y: n }, { scale: 2 }];
const transform: string | Step[] = steps(1);
console.log(JSON.stringify(transform));
