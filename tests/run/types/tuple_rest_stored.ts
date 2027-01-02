// Writes through an array used as one with fixed elements or properties are
// checked against its own type, and a function among the fixed elements is
// read as the others are.
const attempt = (name: string, f: () => unknown) => {
  try {
    console.log(name, f());
  } catch (e) {
    console.log(name, (e as Error).name);
  }
};
const pair: [string, string] = ["a", "b"];
const open: [string, ...unknown[]] = pair;
attempt("rest", () => (open[1] = { n: 1 }));
const names: string[] = ["a"];
const tagged: unknown[] & { tag?: string } = names;
attempt("tagged", () => (tagged[0] = {}));
console.log(pair[1].length, names[0].length);
