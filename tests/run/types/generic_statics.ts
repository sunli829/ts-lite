// Static members of generic classes are shared by all instances.

class Registry<T> {
  static count: number = 0;
  private static log: string = "";
  items: T[] = [];
  add(x: T): void {
    this.items.push(x);
    Registry.count++;
    Registry.log += "+";
  }
  static summary(): string {
    return Registry.count + Registry.log;
  }
  static of<U>(x: U): Registry<U> {
    const r = new Registry<U>();
    r.add(x);
    return r;
  }
}
const a = new Registry<number>();
a.add(1);
a.add(2);
const b = Registry.of("s");
print(Registry.summary() + " " + a.items.length + " " + b.items[0]);
