// An intersection of interfaces with generic methods.
interface Picker {
  pick<T>(xs: T[]): T;
}
interface Named {
  name: string;
  greet(): string;
}
class Both implements Picker, Named {
  name = "b";
  pick<T>(xs: T[]): T {
    return xs[0];
  }
  greet(): string {
    return "hi " + this.name;
  }
}
const v: Picker & Named = new Both();
console.log(v.pick([3, 4]), v.pick(["x"]), v.greet(), v.name);
