// JSON and Object (standard library S5).
// @tsl-allow-file TSL-P2001
// @tsl-allow-file TSL-P2003

class Address {
  constructor(public city: string, public zip: number) {}
}
class User {
  #secret = 1;
  tags: string[] = ["a", "b"];
  constructor(public name: string, public age: number, public active: boolean, public address: Address | null) {}
}
const u = new User("Ann \"A\"\n", 30, true, new Address("Paris", 75001));
print(JSON.stringify(u));
print(JSON.stringify(new User("Bob", 2, false, null), null, 2));
print(JSON.stringify([1, 2.5, NaN, -0, Infinity]) + " " + JSON.stringify("x\ty") + " " + JSON.stringify(null) + " " + JSON.stringify(true));
const scores: Record<string, number> = { math: 90, art: 85 };
print(JSON.stringify(scores) + " " + JSON.stringify({ x: 1, y: [true, false] }));
print(JSON.stringify([[1], [] as number[]], null, "--"));

interface Parsed {
  a: number;
  b: unknown[];
  c: { d: number };
}
const parsed: Parsed = JSON.parse('{"a": 1, "b": [true, null, "s\u00e9"], "c": {"d": -2.5e1}, "a": 3}');
print("" + parsed.a + " " + parsed.b[0] + " " + parsed.b[1] + " " + parsed.b[2] + " " + parsed.c.d + " " + parsed.b.length);
print(JSON.stringify(parsed) + " " + JSON.stringify(JSON.parse<number[]>("[]")) + " " + JSON.stringify(JSON.parse<number>(" 42 ")));
for (const bad of ["{", "[1,]", "tru", "{\"a\" 1}", "1 2"]) {
  try {
    JSON.parse<unknown>(bad);
    print("parsed " + bad);
  } catch (e) {
    print(e.name + ": " + e.message);
  }
}
class Node {
  next: Node | null = null;
}
const n = new Node();
n.next = n;
try {
  JSON.stringify(n);
} catch (e) {
  print(e.name + ": " + e.message);
}

print(Object.keys(u).join(",") + " | " + Object.keys(scores).join(",") + " | " + Object.values(scores).join(",") + " | " + Object.keys(parsed).join(","));
for (const [k, v] of Object.entries(scores)) print(k + "=" + v);
