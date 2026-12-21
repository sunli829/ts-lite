// Spreading a value of an interface copies the properties read through
// accessors too (`name` here, as a class elsewhere has a `name` getter), and
// `let x: T | undefined;` starts as `undefined`.
class Named {
  get name(): string {
    return "class";
  }
}
interface Phase {
  id: number;
  name: string;
  at: number;
}
const all: Phase[] = [{ id: 1, name: "a", at: 0 }];
const q = { ...all[0], at: 1 };
console.log(q.name, q.at, new Named().name);
let shown: string | undefined;
console.log(shown ?? "unset");
