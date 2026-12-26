function keep<T extends object>(x: T): T { return x; }
keep(1);
keep("s");
let o: object = 5;
let p: object = null;
let u: unknown = {};
let q: object = u;
let r: object = { a: 1 };
r.a;
