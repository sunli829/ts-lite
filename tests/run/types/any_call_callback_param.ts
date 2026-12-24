// A function passed to a method of an `any` value: a closure called as
// the parameter's function type is (the same representation), else an error.
class Abort {
  fs: (() => void)[] = [];
  addEventListener(type: string, listener: () => void): void {
    this.fs.push(listener);
  }
  map(f: (x: number) => number): number {
    return f(20);
  }
  fire(): void {
    for (const f of this.fs) f();
  }
}
const a: any = new Abort();
let n = 0;
a.addEventListener("abort", () => {
  n++;
});
a.addEventListener("abort", () => n++);
a.fire();
console.log(n, a.map((x: number) => x + 1));
try {
  a.map((s: string) => s.length);
} catch (e) {
  console.log("err", (e as Error).message);
}
// (Fewer parameters, as in JavaScript.)
console.log(a.map(() => 7));
