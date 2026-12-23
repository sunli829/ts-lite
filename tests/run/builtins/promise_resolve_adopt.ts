const p = Promise.resolve(1);
const q = Promise.resolve(p);
console.log(p === q);
q.then((v) => console.log(v + 1));
Promise.resolve().then(() => console.log("void"));
Promise.resolve("s").then((s) => console.log(s.length));
const u: unknown = 3;
Promise.resolve(u).then((x) => console.log(x));
