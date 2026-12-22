// `as` only changes the static type (design doc 11.14): upcasts, literals
// to their base, references into unions, objects to interfaces. Downcasts
// are written as narrowing.

class Animal {
  constructor(public name: string) {}
}
class Dog extends Animal {
  bark(): string {
    return this.name + " barks";
  }
}
class Cat extends Animal {}

interface Named {
  name: string;
}

function pick(i: number): Animal {
  if (i == 0) {
    return new Dog("rex");
  }
  return new Cat("tom");
}

// Upcasts and widenings.
const d = new Dog("rex");
const a = d as Animal;
const maybe = "x" as string | null;
const lit = "up" as string;
const named = d as Named;
print(a.name + " " + maybe + " " + lit + " " + named.name);

// Downcasts: narrowing instead of `as`.
for (let i: number = 0; i < 2; i++) {
  const p = pick(i);
  if (p instanceof Dog) {
    print(p.bark());
  } else {
    print(p.name + " is not a dog");
  }
}
function text(): string | number {
  return "text";
}
const u = text();
print(typeof u === "string" ? u + "!" : "" + (u + 1));
const unk: unknown = new Dog("fido");
if (unk instanceof Dog) {
  print(unk.bark() + " " + unk.name);
}

// `satisfies` checks without changing the type.
const conf = { port: 8080, host: "local" } satisfies { port: number; host: string };
print(conf.host + ":" + conf.port);
