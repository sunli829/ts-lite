function eq<T>(a: T, b: NoInfer<T>): boolean { return a === b; }
eq("a", 1);
function only<T>(x: NoInfer<T>): T { return x; }
only(1);
