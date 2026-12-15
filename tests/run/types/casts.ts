// `as` and `satisfies`.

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

function pick(i: i32): Animal {
  if (i == 0) {
    return new Dog("rex");
  }
  return new Cat("tom");
}

// Downcasts are checked at run time; upcasts and widenings are static.
const d = pick(0) as Dog;
print(d.bark());
try {
  const c = pick(1) as Dog;
  print(c.bark());
} catch (e) {
  print(e.name + ": " + e.message);
}
const a = d as Animal;
const n = i32(3) as number;
const maybe = "x" as string | null;
print(a.name + " " + (n + 0.5) + " " + maybe);

// From unions and `unknown`.
function text(): string | i32 {
  return "text";
}
const u = text();
print((u as string) + "!");
try {
  print("" + ((u as i32) + 1));
} catch (e) {
  print(e.name + ": " + e.message);
}
const unk: unknown = new Dog("fido");
print((unk as Dog).bark() + " " + (unk as Animal).name);
const twice = (new Cat("kit") as unknown) as Animal;
print(twice.name);

// To interfaces (structural): from a class instance, checked at run time
// (`unknown` to an interface is a compile-time error).
const named = (unk as Dog) as Named;
print(named.name);

// `satisfies` checks without changing the type.
const conf = { port: 8080, host: "local" } satisfies { port: number; host: string };
print(conf.host + ":" + conf.port);
