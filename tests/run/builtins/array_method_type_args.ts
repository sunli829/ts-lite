const xs = [1, 2, 3];
console.log(xs.reduce<number>((a, b) => a + b, 0));
console.log(xs.reduce<string>((a, b) => a + b, ""));
console.log(xs.map<string>((x) => "v" + x).join());
console.log(xs.reduce<{ n: number }>((a, b) => ({ n: a.n + b }), { n: 0 }).n);
