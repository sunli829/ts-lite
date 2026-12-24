// A callable interface (a function with properties) passed where a union of
// a value and a function is expected: its source type inferred from the call.
interface Signal<T> {
  (): T;
  set(v: T): void;
}

function signal<T>(init: T): Signal<T> {
  let v = init;
  const read = (): T => v;
  read.set = (n: T): void => {
    v = n;
  };
  return read;
}

function derive<S, R>(source: S | false | (() => S | false | null | undefined) | null | undefined, f: (s: S) => R): () => R | undefined {
  return () => {
    const s = typeof source === "function" ? (source as () => S | false | null | undefined)() : source;
    return s === false || s === null || s === undefined ? undefined : f(s);
  };
}

const planet = signal("earth");
const upper = derive(planet, (p) => p.toUpperCase());
console.log(upper());
planet.set("mars");
console.log(upper());
console.log(derive("x", (p) => p.length)());
