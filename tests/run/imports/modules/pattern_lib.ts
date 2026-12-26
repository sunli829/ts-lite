const tank = [3, 9] as [number, number];
export const [low, high] = tank;
const { a, b: renamed } = { a: 1, b: "x" };
export function info(): string { return `${low}-${high} ${a}${renamed}`; }
