// Calling a function through `any` with more arguments than it takes drops
// the rest, as in JavaScript.
const handlers: any[] = [(): string => "none", (x: string): string => "one " + x];
for (const h of handlers) console.log(h("a", "b"));
