class A {
  private n = 0;
  get onlyGet(): number {
    return this.n;
  }
  set onlySet(v: number) {
    this.n = v;
  }
  x = 1;
  get x(): number {
    return 2;
  }
  pick<T>(v: T): T {
    return v;
  }
}
const a = new A();
a.onlyGet = 3;
a.onlyGet++;
const v = a.onlySet;
const p = a.pick;
const s: string = a.onlyGet;
