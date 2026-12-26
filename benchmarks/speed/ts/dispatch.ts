// Interface method calls and closure calls.
interface Shape {
  area(): number;
}

class Rect implements Shape {
  constructor(
    public w: number,
    public h: number,
  ) {}
  area(): number {
    return this.w * this.h;
  }
}

class Circle implements Shape {
  constructor(public r: number) {}
  area(): number {
    return 3.0 * this.r * this.r;
  }
}

function total(shapes: Shape[], rounds: number): number {
  let t = 0.0;
  for (let k: number = 0; k < rounds; k++) {
    for (const s of shapes) {
      t += s.area();
    }
  }
  return t;
}

function compose(f: (x: number) => number, g: (x: number) => number): (x: number) => number {
  return (x: number): number => g(f(x));
}

function closures(n: number): number {
  const inc = (x: number): number => x + 1;
  const mask = (x: number): number => (x * 3) & 1023;
  const h = compose(inc, mask);
  let acc: number = 0;
  for (let i: number = 0; i < n; i++) {
    acc = h(acc + i);
  }
  return acc;
}

const shapes: Shape[] = [];
for (let i: number = 0; i < 100; i++) {
  if (i % 2 == 0) {
    shapes.push(new Rect((i), 2.0));
  } else {
    shapes.push(new Circle((i)));
  }
}
print("" + total(shapes, 100000));
print("" + closures(10000000));
