enum E {
  A,
  A,
  B = "b",
}
enum S {
  X = "x",
  Y,
}
let n = 3;
enum V {
  P = n,
}
enum Ok {
  One = 1,
}
const e = Ok;
const m = Ok.Two;
interface I {
  f(): number;
  g(x: number): string;
}
const i: I = {
  f(): number {
    return 1;
  },
};
const j: I = {
  f(): string {
    return "";
  },
  g(x: number): string {
    return "" + x;
  },
};
