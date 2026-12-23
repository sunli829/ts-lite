// `any[]` as `unknown[]` (the same values).
const calls: unknown[][] = [];
const f: (...args: any[]) => void = (...args) => {
  calls.push(args);
};
f(1, "a");
f();
console.log(calls.length, calls[0].length, calls[1].length);
