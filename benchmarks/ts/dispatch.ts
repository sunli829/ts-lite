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

function total(shapes: Shape[], rounds: i32): number {
  let t = 0.0;
  for (let k: i32 = 0; k < rounds; k++) {
    for (const s of shapes) {
      t += s.area();
    }
  }
  return t;
}

function compose(f: (x: i32) => i32, g: (x: i32) => i32): (x: i32) => i32 {
  return (x: i32): i32 => g(f(x));
}

function closures(n: i32): i32 {
  const inc = (x: i32): i32 => x + 1;
  const mask = (x: i32): i32 => (x * 3) & 1023;
  const h = compose(inc, mask);
  let acc: i32 = 0;
  for (let i: i32 = 0; i < n; i++) {
    acc = h(acc + i);
  }
  return acc;
}

const shapes: Shape[] = [];
for (let i: i32 = 0; i < 100; i++) {
  if (i % 2 == 0) {
    shapes.push(new Rect(f64(i), 2.0));
  } else {
    shapes.push(new Circle(f64(i)));
  }
}
print("" + total(shapes, 100000));
print("" + closures(10000000));
