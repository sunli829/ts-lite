// `typeof f` for a generic function: its instance for the constraints of
// its type parameters (`unknown` without one).
function first<T extends string | number>(xs: T[]): T { return xs[0]; }
function id<T>(x: T): T { return x; }
const f: typeof first = first;
const g: typeof id = id;
console.log(f(["a"]), g(3));
