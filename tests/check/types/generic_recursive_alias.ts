// A generic recursive alias checks its members.
type Tree<T> = T | Tree<T>[];
const t: Tree<number> = [1, ["x"]];
