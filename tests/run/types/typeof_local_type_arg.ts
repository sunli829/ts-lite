function sig<T>(v: T) { let x = v; return { get: () => x, set: (y: T) => { x = y; } }; }
function f() {
  const ranges = { wide: 240, narrow: 96 } as const;
  const range = sig<keyof typeof ranges>("wide");
  range.set("narrow");
  console.log(ranges[range.get()]);
  const sizes = ["10", "25", "50"] as const;
  const size = sig<(typeof sizes)[number]>("25");
  console.log(size.get());
}
f();
