const a: number[] = [1];
const b = [2, 3];
a.push(...b);
a.push(...b, 4);
a.unshift(...b);
console.log(a.join());
