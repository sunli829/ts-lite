// `Object.prototype.hasOwnProperty.call` / `apply`: own enumerable properties.
const ARROWS = { ArrowLeft: { x: -1 }, ArrowUp: { x: 0 } } as const;
const arrow = (key: string) =>
  Object.prototype.hasOwnProperty.call(ARROWS, key) ? ARROWS[key as keyof typeof ARROWS] : undefined;
console.log(arrow("ArrowUp")?.x, arrow("Enter"), arrow("toString"));
class P { a = 1; }
const p = new P();
console.log(Object.prototype.hasOwnProperty.call(p, "a"), Object.prototype.hasOwnProperty.call(p, "b"));
console.log(Object.prototype.hasOwnProperty.apply({ k: 1 }, ["k"]));
